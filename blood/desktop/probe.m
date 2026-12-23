// Bench probe (bench/CONTRACT.md): frame timestamps taken by swizzling Metal, and a window that
// shows without activating. Nothing is touched until sup_probe_install() is called.
#import <AppKit/AppKit.h>
#import <Metal/Metal.h>
#import <QuartzCore/QuartzCore.h>
#import <objc/runtime.h>
#include <stdatomic.h>
#include <time.h>
#include <unistd.h>

static _Atomic uint64_t g_frames, g_first_submit, g_last_submit, g_first_wait, g_total_wait, g_gpu, g_ever_submit, g_ever_gpu;
static uint64_t g_pending_wait;
// Time blocked waiting for events: pending until a frame is committed, like the drawable wait.
static uint64_t g_pending_idle;
static _Atomic uint64_t g_total_idle;
static char g_present_key;
// bench/CONTRACT.md v1.6 and v1.8: when the step's first frame reached the screen, and the main
// thread's CPU clock at the commit of the first and the last frame.
static _Atomic uint64_t g_present, g_cpu_first, g_cpu_last, g_step;
// v1.10: main-thread instructions retired, sampled where the CPU clock is.
static _Atomic uint64_t g_ins_first, g_ins_last;
int thread_selfcounts(uint32_t kind, void *buf, size_t len);
static uint64_t thread_ins(void) {
    uint64_t counts[2] = {0, 0};
    return thread_selfcounts(1, counts, sizeof(counts)) == 0 ? counts[0] : 0;
}

static uint64_t now_ns(void) { return clock_gettime_nsec_np(CLOCK_UPTIME_RAW); }
static uint64_t thread_ns(void) { return clock_gettime_nsec_np(CLOCK_THREAD_CPUTIME_ID); }

static IMP swap(Class c, SEL sel, id block) {
    Method m = class_getInstanceMethod(c, sel);
    if (!m) return NULL;
    IMP old = method_getImplementation(m);
    IMP imp = imp_implementationWithBlock(block);
    if (!class_addMethod(c, sel, imp, method_getTypeEncoding(m))) method_setImplementation(class_getInstanceMethod(c, sel), imp);
    return old;
}

uint64_t sup_probe_install(void) {
    static bool done;
    if (done) return 1;
    done = true;
    @autoreleasepool {
        static IMP next, present, commit;
        next = swap([CAMetalLayer class], @selector(nextDrawable), ^id(id self_) {
            uint64_t t = now_ns();
            id d = ((id (*)(id, SEL))next)(self_, @selector(nextDrawable));
            g_pending_wait += now_ns() - t;
            return d;
        });
        id<MTLDevice> dev = MTLCreateSystemDefaultDevice();
        id<MTLCommandQueue> q = [dev newCommandQueue];
        Class cb = object_getClass([q commandBuffer]);
        present = swap(cb, @selector(presentDrawable:), ^void(id self_, id drawable) {
            objc_setAssociatedObject(self_, &g_present_key, @YES, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
            // The first frame of the step to reach the screen: an animation can replace one
            // before it is shown, which then reports 0.
            if (atomic_load(&g_present) == 0) {
                uint64_t step = atomic_load(&g_step);
                [(id<MTLDrawable>)drawable addPresentedHandler:^(id<MTLDrawable> shown) {
                    uint64_t at = (uint64_t)(shown.presentedTime * 1e9), seen = atomic_load(&g_present);
                    while (at && atomic_load(&g_step) == step && (!seen || at < seen)
                           && !atomic_compare_exchange_weak(&g_present, &seen, at)) {}
                }];
            }
            ((void (*)(id, SEL, id))present)(self_, @selector(presentDrawable:), drawable);
        });
        commit = swap(cb, @selector(commit), ^void(id self_) {
            bool frame = objc_getAssociatedObject(self_, &g_present_key) != nil;
            bool first = frame && atomic_load(&g_frames) == 0;
            bool ever = frame && atomic_load(&g_ever_submit) == 0;
            if (first || ever) {
                [(id<MTLCommandBuffer>)self_ addCompletedHandler:^(id<MTLCommandBuffer> done_cb) {
                    uint64_t end = (uint64_t)(done_cb.GPUEndTime * 1e9);
                    if (first) atomic_store(&g_gpu, end);
                    if (ever) atomic_store(&g_ever_gpu, end);
                }];
            }
            ((void (*)(id, SEL))commit)(self_, @selector(commit));
            if (!frame) return;
            uint64_t spent = thread_ns(), ran = thread_ins();
            if (atomic_load(&g_frames) == 0) atomic_store(&g_ins_first, ran);
            atomic_store(&g_ins_last, ran);
            if (atomic_load(&g_frames) == 0) atomic_store(&g_cpu_first, spent);
            atomic_store(&g_cpu_last, spent);
            uint64_t t = now_ns();
            if (first) { atomic_store(&g_first_submit, t); atomic_store(&g_first_wait, g_pending_wait); }
            if (ever) atomic_store(&g_ever_submit, t);
            atomic_store(&g_last_submit, t);
            atomic_fetch_add(&g_total_wait, g_pending_wait);
            g_pending_wait = 0;
            atomic_fetch_add(&g_total_idle, g_pending_idle);
            g_pending_idle = 0;
            atomic_fetch_add(&g_frames, 1);
        });
        static IMP wait_event;
        wait_event = swap([NSApplication class], @selector(nextEventMatchingMask:untilDate:inMode:dequeue:),
            ^id(id app, NSEventMask mask, NSDate *until, NSRunLoopMode mode, BOOL dequeue) {
                bool blocks = until.timeIntervalSinceNow > 0;
                uint64_t t = blocks ? now_ns() : 0;
                id e = ((id (*)(id, SEL, NSEventMask, NSDate *, NSRunLoopMode, BOOL))wait_event)(
                    app, @selector(nextEventMatchingMask:untilDate:inMode:dequeue:), mask, until, mode, dequeue);
                if (blocks) g_pending_idle += now_ns() - t;
                return e;
            });
        swap([NSWindow class], @selector(makeKeyAndOrderFront:), ^void(NSWindow *w, id sender) {
            w.level = NSFloatingWindowLevel;
            w.ignoresMouseEvents = YES; // the real pointer must not hover rows in a measured run
            [w orderFrontRegardless];
        });
        swap([NSApplication class], @selector(activateIgnoringOtherApps:), ^void(id app, BOOL flag) {});
        swap([NSApplication class], @selector(activate), ^void(id app) {});
    }
    return 1;
}

uint64_t sup_probe_now(void) { return now_ns(); }

// The k-th step's offset within a 30 Hz refresh, so inputs land evenly across it.
uint64_t sup_probe_spread(uint64_t k) {
    double f = (double)k * 0.618034;
    usleep((useconds_t)((f - (uint64_t)f) * 33333.0));
    return 1;
}

// Starts a new step: the next presented frame counts as its first.
uint64_t sup_probe_arm(void) {
    atomic_fetch_add(&g_step, 1);
    atomic_store(&g_present, 0);
    atomic_store(&g_cpu_first, 0);
    atomic_store(&g_cpu_last, 0);
    atomic_store(&g_ins_first, 0);
    atomic_store(&g_ins_last, 0);
    atomic_store(&g_frames, 0);
    atomic_store(&g_first_submit, 0);
    atomic_store(&g_last_submit, 0);
    atomic_store(&g_first_wait, 0);
    atomic_store(&g_total_wait, 0);
    atomic_store(&g_gpu, 0);
    g_pending_wait = 0;
    atomic_store(&g_total_idle, 0);
    g_pending_idle = 0;
    return 1;
}

uint64_t sup_probe_read(uint64_t field) {
    switch (field) {
        case 0: return atomic_load(&g_frames);
        case 1: return atomic_load(&g_first_submit);
        case 2: return atomic_load(&g_last_submit);
        case 3: return atomic_load(&g_first_wait);
        case 4: return atomic_load(&g_total_wait);
        case 5: return atomic_load(&g_gpu);
        case 6: return atomic_load(&g_ever_submit);
        case 7: return atomic_load(&g_ever_gpu);
        case 8: return atomic_load(&g_total_idle);
        case 9: return atomic_load(&g_present);
        case 10: return atomic_load(&g_cpu_first);
        case 11: return atomic_load(&g_cpu_last);
        case 12: return thread_ns();
        case 13: return atomic_load(&g_ins_first);
        case 14: return atomic_load(&g_ins_last);
        case 15: return thread_ins();
        default: return 0;
    }
}

// Real mouse events for driving tests: NSEvents posted to the app's own queue, so the toolkit
// reads them exactly as it reads the mouse, without moving the pointer or taking focus.
// kind: 0 move, 1 down, 2 up, 3 drag. Wheel is not covered: the app drops a windowless wheel event.
// x/y in points from the content's top-left.
uint64_t sup_probe_mouse(uint64_t kind, uint64_t x, uint64_t y, uint64_t arg) {
    NSWindow *w = NSApp.windows.firstObject;
    if (!w) return 0;
    NSView *content = w.contentView;
    NSPoint p = NSMakePoint((CGFloat)x, content.bounds.size.height - (CGFloat)y);
    NSEventType type = kind == 1 ? NSEventTypeLeftMouseDown : kind == 2 ? NSEventTypeLeftMouseUp
        : kind == 3 ? NSEventTypeLeftMouseDragged : NSEventTypeMouseMoved;
    NSEvent *e = [NSEvent mouseEventWithType:type location:p modifierFlags:0
        timestamp:NSProcessInfo.processInfo.systemUptime windowNumber:w.windowNumber context:nil
        eventNumber:0 clickCount:(NSInteger)arg pressure:kind == 1 || kind == 3 ? 1.0 : 0.0];
    [NSApp postEvent:e atStart:NO];
    return 1;
}
