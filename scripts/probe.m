// Injected into any of the three apps by compare_desktop.py: sends real key and wheel events and
// writes the main-thread CPU each one cost. Nothing here depends on how an app draws: GPU commits are
// only counted to prove that it did.
#import <AppKit/AppKit.h>
#import <Metal/Metal.h>
#import <mach/mach.h>
#import <objc/runtime.h>
#include <stdatomic.h>
#include <sys/syscall.h>
#include <time.h>
#include <unistd.h>

static _Atomic int frames;
static _Atomic double drawnAt, seenAt;
static double start;
static thread_t mainThread;
static NSMutableDictionary *out;
static NSWindow *win;

static double now(void) { return clock_gettime_nsec_np(CLOCK_UPTIME_RAW) / 1e6; }

static double mainCPU(void) {
    thread_basic_info_data_t i;
    mach_msg_type_number_t n = THREAD_BASIC_INFO_COUNT;
    if (thread_info(mainThread, THREAD_BASIC_INFO, (thread_info_t)&i, &n)) return 0;
    return (i.user_time.seconds + i.system_time.seconds) * 1e3 + (i.user_time.microseconds + i.system_time.microseconds) / 1e3;
}

/// Million instructions the main thread ran, from itself. Unlike its time, the same on any core at any clock speed.
static double mainWork(void) {
    uint64_t c[2] = {0}; // instructions, cycles
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
    syscall(SYS_thread_selfcounts, 1, c, sizeof c);
#pragma clang diagnostic pop
    return c[0] / 1e6;
}

static void after(double ms, dispatch_block_t f) {
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(ms * 1e6)), dispatch_get_main_queue(), f);
}

static void key(NSString *s, unsigned short code) {
    for (int up = 0; up < 2; up++) {
        NSEvent *e = [NSEvent keyEventWithType:up ? NSEventTypeKeyUp : NSEventTypeKeyDown location:NSZeroPoint modifierFlags:0
                                     timestamp:NSProcessInfo.processInfo.systemUptime windowNumber:win.windowNumber context:nil
                                    characters:s charactersIgnoringModifiers:s isARepeat:NO keyCode:code];
        [NSApp postEvent:e atStart:NO];
    }
}

static void wheel(double dy) {
    CGEventRef c = CGEventCreateScrollWheelEvent(NULL, kCGScrollEventUnitPixel, 1, (int32_t)-dy);
    CGEventSetIntegerValueField(c, kCGScrollWheelEventIsContinuous, 1);
    double top = NSMaxY(NSScreen.screens[0].frame);
    // The window sits at the screen's origin, so screen points are window points.
    CGEventSetLocation(c, CGPointMake(700, top - 430));
    NSEvent *e = [NSEvent eventWithCGEvent:c];
    // Blood reads the queue itself instead of running NSApp; the others would look the window up by number.
    NSApp.running ? [win sendEvent:e] : [NSApp postEvent:e atStart:NO];
    CFRelease(c);
}

/// `n` inputs, one every `every` ms, and the main-thread CPU between each and the next.
static void burst(NSString *name, int n, double every, void (^send)(int), dispatch_block_t then) {
    int first = frames;
    __block int i = 0;
    __block double before = 0, workBefore = 0;
    NSMutableArray *per = [NSMutableArray array], *works = [NSMutableArray array], *drew = [NSMutableArray array];
    __block int seen = frames;
    dispatch_source_t t = dispatch_source_create(DISPATCH_SOURCE_TYPE_TIMER, 0, 0, dispatch_get_main_queue());
    dispatch_source_set_timer(t, dispatch_time(DISPATCH_TIME_NOW, 0), (uint64_t)(every * 1e6), 0);
    dispatch_source_set_event_handler(t, ^{
        double cpu = mainCPU(), work = mainWork();
        if (i > 0) [per addObject:@(cpu - before)], [works addObject:@(work - workBefore)], [drew addObject:@(frames - seen)];
        seen = frames;
        before = cpu;
        workBefore = work;
        if (i < n) return send(i++);
        dispatch_source_cancel(t);
        out[name] = @{@"frames": @(frames - first), @"per_input": per, @"minstr": works, @"per_frames": drew};
        after(500, then);
    });
    dispatch_resume(t);
}

/// One input that changes the page: CPU until 1.5 s later.
static void step(NSString *name, dispatch_block_t send, dispatch_block_t then) {
    double cpu = mainCPU(), work = mainWork();
    int first = frames;
    send();
    after(1500, ^{
        out[name] = @{@"cpu": @(mainCPU() - cpu), @"minstr": @(mainWork() - work), @"frames": @(frames - first)};
        then();
    });
}

static void snap(NSString *name) {
    NSString *dir = NSProcessInfo.processInfo.environment[@"SUP_PROBE_SHOTS"];
    if (!dir) return;
    NSString *cmd = [NSString stringWithFormat:@"/usr/sbin/screencapture -x -o -l%ld '%@/%@.png'", (long)win.windowNumber, dir, name];
    NSTask *t = [NSTask launchedTaskWithLaunchPath:@"/bin/sh" arguments:@[@"-c", cmd]];
    [t waitUntilExit];
}

static void finish(void) {
    if (win && !getenv("SUP_PROBE_LAUNCH")) snap(@"files");
    NSData *d = [NSJSONSerialization dataWithJSONObject:out options:0 error:nil];
    [d writeToFile:NSProcessInfo.processInfo.environment[@"SUP_PROBE_OUT"] atomically:YES];
    _exit(0);
}

static double footprint(void) {
    task_vm_info_data_t i;
    mach_msg_type_number_t n = TASK_VM_INFO_COUNT;
    return task_info(mach_task_self(), TASK_VM_INFO, (task_info_t)&i, &n) ? 0 : i.phys_footprint / 1048576.0;
}

/// The list holds one long PR: open it and its diff, then scroll straight down.
/// 20 events a second, so on a 30 Hz display no two share a frame.
static void driveBig(void) {
    after(2500, ^{
        out[@"key"] = @(win.isKeyWindow);
        step(@"open", ^{ key(@"\r", 36); }, ^{
          step(@"files", ^{ key(@"2", 19); }, ^{
            if (getenv("SUP_PROBE_OPEN")) return finish();
            burst(@"diff", 160, 1000.0 / 20, ^(int i) { wheel(120); }, ^{
                out[@"mb"] = @(footprint());
                finish();
            });
          });
        });
    });
}

static void drive(void) {
    [NSApp activateIgnoringOtherApps:YES];
    [win makeKeyAndOrderFront:nil];
    win.level = NSFloatingWindowLevel;
    [win setFrame:NSMakeRect(0, 0, 1360, 860) display:YES];
    if (getenv("SUP_PROBE_BIG")) return driveBig();
    // Ten down, ten up: a page that hit its end would stop drawing.
    void (^scroll)(int) = ^(int i) { wheel(i % 20 < 10 ? 60 : -60); };
    after(1000, ^{
        out[@"key"] = @(win.isKeyWindow);
        snap(@"list");
        burst(@"list", 60, 1000.0 / 15, ^(int i) { i < 30 ? key(@"j", 38) : key(@"k", 40); }, ^{
            step(@"open", ^{ key(@"\r", 36); }, ^{
                snap(@"conv");
                if (getenv("SUP_PROBE_OPEN")) {
                    out[@"cpu"] = @(mainCPU());
                    out[@"mb"] = @(footprint());
                    return finish();
                }
                burst(@"conv", 120, 1000.0 / 20, scroll, ^{
                    step(@"files", ^{ key(@"2", 19); }, ^{
                        burst(@"diff", 120, 1000.0 / 20, scroll, ^{ finish(); });
                    });
                });
            });
        });
    });
}

/// A posted wheel event has no window, and AppKit and Blood both drop those.
static void giveWheelsAWindow(void) {
    Method m = class_getInstanceMethod(NSEvent.class, @selector(window));
    NSWindow *(*original)(id, SEL) = (void *)method_getImplementation(m);
    method_setImplementation(m, imp_implementationWithBlock(^NSWindow *(NSEvent *e) {
        return original(e, @selector(window)) ?: (e.type == NSEventTypeScrollWheel ? win : nil);
    }));
}

static void ready(void) {
    static BOOL once;
    if (once || !drawnAt || !seenAt) return;
    once = YES;
    out[@"launch"] = @(fmax(drawnAt, seenAt) - start);
    out[@"drawn"] = @(drawnAt - start), out[@"seen"] = @(seenAt - start);
    getenv("SUP_PROBE_LAUNCH") ? finish() : drive();
}

static void watchCommits(void) {
    id<MTLCommandQueue> queue = [MTLCreateSystemDefaultDevice() newCommandQueue];
    Class cls = object_getClass([queue commandBuffer]);
    Method m = class_getInstanceMethod(cls, @selector(commit));
    void (*original)(id, SEL) = (void *)method_getImplementation(m);
    IMP ours = imp_implementationWithBlock(^(id<MTLCommandBuffer> b) {
        frames++;
        if (frames == 1) out[@"launch_cpu"] = @(mainCPU()), out[@"first_commit"] = @(now() - start), out[@"launch_minstr"] = @(mainWork());
        if (!drawnAt) [b addCompletedHandler:^(id<MTLCommandBuffer> done) {
            if (!drawnAt) drawnAt = now();
            dispatch_async(dispatch_get_main_queue(), ^{ ready(); });
        }];
        original(b, @selector(commit));
    });
    if (!class_addMethod(cls, @selector(commit), ours, method_getTypeEncoding(m))) method_setImplementation(m, ours);
}

__attribute__((constructor)) static void install(void) {
    if (!getenv("SUP_PROBE_OUT")) return;
    start = atof(getenv("SUP_PROBE_START") ?: "0");
    mainThread = mach_thread_self();
    out = [NSMutableDictionary new];
    watchCommits();
    giveWheelsAWindow();
    [NSNotificationCenter.defaultCenter addObserverForName:NSWindowDidChangeOcclusionStateNotification object:nil queue:nil usingBlock:^(NSNotification *n) {
        NSWindow *w = n.object;
        if (seenAt || NSWidth(w.frame) < 600 || !(w.occlusionState & NSWindowOcclusionStateVisible)) return;
        win = w;
        seenAt = now();
        dispatch_async(dispatch_get_main_queue(), ^{ ready(); });
    }];
}
