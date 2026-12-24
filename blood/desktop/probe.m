// Bench probe (bench/CONTRACT.md): frame timestamps taken by swizzling Metal, and a window that
// shows without activating. Nothing is touched until sup_probe_install() is called.
#import <AppKit/AppKit.h>
#import <Metal/Metal.h>
#import <QuartzCore/QuartzCore.h>
#import <objc/runtime.h>
#include <stdatomic.h>
#include <stdlib.h>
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

// Cycles beside instructions: cycles over CPU time is the clock the thread ran at.
static uint64_t thread_cyc(void) {
    uint64_t counts[2] = {0, 0};
    return thread_selfcounts(1, counts, sizeof(counts)) == 0 ? counts[1] : 0;
}

// v1.15: every frame of a paced burst: how many, when each reached the screen, the longest drawable wait.
#define BURST_CAP 4096
static _Atomic uint64_t g_burst, g_burst_frames, g_burst_wait, g_burst_n;
static _Atomic uint64_t g_burst_shown[BURST_CAP];

static int by_time(const void *a, const void *b) {
    uint64_t x = *(const uint64_t *)a, y = *(const uint64_t *)b;
    return x < y ? -1 : x > y;
}
// Distinct presented times, and the longest step between consecutive ones.
static uint64_t burst_shown(uint64_t *max_gap) {
    static uint64_t t[BURST_CAP];
    uint64_t n = atomic_load(&g_burst_n), shown = 0, gap = 0;
    if (n > BURST_CAP) n = BURST_CAP;
    for (uint64_t i = 0; i < n; i++) t[i] = atomic_load(&g_burst_shown[i]);
    qsort(t, n, sizeof(t[0]), by_time);
    for (uint64_t i = 0; i < n; i++) {
        if (!t[i] || (shown && t[i] == t[shown - 1])) continue;
        if (shown && t[i] - t[shown - 1] > gap) gap = t[i] - t[shown - 1];
        t[shown++] = t[i];
    }
    if (max_gap) *max_gap = gap;
    return shown;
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

// CONTRACT v1.19/v1.20 `resize`: sizes set from a timer, and what each one cost.
#define RZ_CAP 1024
typedef struct { uint64_t t, cpu, ins, wait, drawables, built, gpu; double w, h; uint64_t cyc; } RzMark;
static RzMark g_rz[RZ_CAP];
static _Atomic uint64_t g_drawables, g_rz_wait, g_rz_at, g_rz_gpu[RZ_CAP];
static uint64_t g_rz_n, g_rz_i, g_rz_ins_last;
static bool g_rz_drew;
static dispatch_source_t g_rz_timer;
uint64_t sup_mac_built(void);

static NSWindow *rz_window(void) { return NSApp.windows.firstObject; }
static void rz_mark(uint64_t i) {
    NSSize s = rz_window().contentView.frame.size;
    g_rz[i] = (RzMark){ now_ns(), thread_ns(), thread_ins(), atomic_load(&g_rz_wait), atomic_load(&g_drawables), sup_mac_built(), 0, s.width, s.height, thread_cyc() };
}

uint64_t sup_probe_resize_set(uint64_t w, uint64_t h) {
    [rz_window() setContentSize:NSMakeSize((CGFloat)w, (CGFloat)h)];
    return 1;
}

// STEPS sizes from (w0,h0) towards (w1,h1) and STEPS back, size i due at t0 + i*ms.
uint64_t sup_probe_resize_start(uint64_t from, uint64_t to, uint64_t steps, uint64_t ms) {
    double w0 = from >> 32, h0 = from & 0xffffffffu, w1 = to >> 32, h1 = to & 0xffffffffu;
    if (!steps || 2 * steps + 1 > RZ_CAP) return 0;
    g_rz_n = 2 * steps;
    g_rz_i = 0;
    for (uint64_t i = 0; i < RZ_CAP; i++) atomic_store(&g_rz_gpu[i], 0);
    atomic_store(&g_rz_at, 0);
    g_rz_timer = dispatch_source_create(DISPATCH_SOURCE_TYPE_TIMER, 0, 0, dispatch_get_main_queue());
    dispatch_source_set_timer(g_rz_timer, DISPATCH_TIME_NOW, ms * NSEC_PER_MSEC, 0);
    dispatch_source_set_event_handler(g_rz_timer, ^{
        uint64_t i = g_rz_i;
        if (i > g_rz_n) return;
        rz_mark(i);
        g_rz_i = i + 1;
        if (i == g_rz_n) { dispatch_source_cancel(g_rz_timer); return; }
        atomic_store(&g_rz_at, i);
        uint64_t k = i < steps ? i + 1 : 2 * steps - 1 - i;
        double f = (double)k / (double)steps;
        sup_probe_resize_set((uint64_t)llround(w0 + (w1 - w0) * f), (uint64_t)llround(h0 + (h1 - h0) * f));
    });
    dispatch_resume(g_rz_timer);
    return 1;
}

uint64_t sup_probe_resize_done(void) { return g_rz_i > g_rz_n; }

// The record for the report, after the app went idle. Returns the length written.
uint64_t sup_probe_resize_json(const uint8_t *cmd, size_t cmd_len, uint8_t *out, size_t cap) {
    @autoreleasepool {
        NSMutableArray *sizes = [NSMutableArray new];
        uint64_t drawn = 0;
        for (uint64_t i = 0; i < g_rz_n; i++) {
            RzMark a = g_rz[i], b = g_rz[i + 1];
            drawn += b.built - a.built;
            [sizes addObject:@{ @"w": @(b.w), @"h": @(b.h), @"t_set": @(a.t), @"thread_cpu": @(b.cpu - a.cpu),
                @"thread_ins": @(b.ins - a.ins), @"thread_cyc": @(b.cyc - a.cyc), @"layout": NSNull.null, @"draw": NSNull.null,
                @"gpu": @(atomic_load(&g_rz_gpu[i])), @"drawable_wait": @(b.wait - a.wait), @"frames": @(b.built - a.built) }];
        }
        // Frames after the last interval belong to the sweep too.
        drawn += sup_mac_built() - g_rz[g_rz_n].built;
        uint64_t ins_end = g_rz_ins_last > g_rz[g_rz_n].ins ? g_rz_ins_last : g_rz[g_rz_n].ins;
        NSDictionary *r = @{ @"cmd": [[NSString alloc] initWithBytes:cmd length:cmd_len encoding:NSUTF8StringEncoding],
            @"t_first": @(g_rz[0].t), @"t_last": @(g_rz[g_rz_n].t),
            @"frames_committed": @(atomic_load(&g_drawables) - g_rz[0].drawables), @"frames_drawn": @(drawn),
            @"instructions": @(ins_end - g_rz[0].ins), @"sizes": sizes };
        NSData *d = [NSJSONSerialization dataWithJSONObject:r options:0 error:nil];
        if (!d || d.length > cap) return 0;
        memcpy(out, d.bytes, d.length);
        return d.length;
    }
}

uint64_t sup_probe_install(void) {
    static bool done;
    if (done) return 1;
    done = true;
    @autoreleasepool {
        static IMP next, present, commit;
        // Bench build only: 2 or 3 drawables, to settle on a 120 Hz display which the app should use.
        const char *want = getenv("SUP_GATE_DRAWABLES");
        if (want && (*want == '2' || *want == '3') && !want[1]) {
            static IMP set;
            static NSUInteger count;
            count = (NSUInteger)(*want - '0');
            set = swap([CAMetalLayer class], @selector(setMaximumDrawableCount:), ^void(id self_, NSUInteger asked) {
                (void)asked;
                ((void (*)(id, SEL, NSUInteger))set)(self_, @selector(setMaximumDrawableCount:), count);
            });
        }
        next = swap([CAMetalLayer class], @selector(nextDrawable), ^id(id self_) {
            uint64_t t = now_ns();
            id d = ((id (*)(id, SEL))next)(self_, @selector(nextDrawable));
            uint64_t waited = now_ns() - t;
            g_pending_wait += waited;
            atomic_fetch_add(&g_rz_wait, waited);
            if (d) { atomic_fetch_add(&g_drawables, 1); g_rz_drew = true; }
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
            if (atomic_load(&g_burst)) {
                [(id<MTLDrawable>)drawable addPresentedHandler:^(id<MTLDrawable> shown) {
                    uint64_t i = atomic_fetch_add(&g_burst_n, 1);
                    if (i < BURST_CAP) atomic_store(&g_burst_shown[i], (uint64_t)(shown.presentedTime * 1e9));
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
            // A frame in step with a resize is presented after scheduling, not by presentDrawable.
            if (g_rz_drew && g_rz_timer) {
                g_rz_drew = false;
                uint64_t at = atomic_load(&g_rz_at);
                g_rz_ins_last = thread_ins();
                [(id<MTLCommandBuffer>)self_ addCompletedHandler:^(id<MTLCommandBuffer> done_cb) {
                    atomic_fetch_add(&g_rz_gpu[at], (uint64_t)((done_cb.GPUEndTime - done_cb.GPUStartTime) * 1e9));
                }];
            }
            ((void (*)(id, SEL))commit)(self_, @selector(commit));
            if (!frame) return;
            if (atomic_load(&g_burst)) {
                atomic_fetch_add(&g_burst_frames, 1);
                if (g_pending_wait > atomic_load(&g_burst_wait)) atomic_store(&g_burst_wait, g_pending_wait);
            }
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

// Starts (on = 1) or ends a burst's recording; the figures stay readable until the next start.
// The display's backing scale times ten, for the report.
uint64_t sup_probe_scale(void) { return (uint64_t)([NSScreen mainScreen].backingScaleFactor * 10.0); }

uint64_t sup_probe_burst(uint64_t on) {
    if (on) {
        atomic_store(&g_burst_frames, 0);
        atomic_store(&g_burst_wait, 0);
        atomic_store(&g_burst_n, 0);
    }
    atomic_store(&g_burst, on);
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
        case 16: return atomic_load(&g_burst_frames);
        case 17: return burst_shown(NULL);
        case 18: { uint64_t gap; burst_shown(&gap); return gap; }
        case 19: return atomic_load(&g_burst_wait);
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
