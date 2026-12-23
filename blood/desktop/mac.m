// Menus, dock menu, sup:// Apple events, app activation and the Dock icon. Events queue here and
// Blood drains them between frames.
#import <AppKit/AppKit.h>
#import <QuartzCore/QuartzCore.h>
#import <objc/runtime.h>
#include <stdio.h>

static const unsigned char kIconPng[] = {
#embed "assets/machined-titanium.png"
};

void sup_ui_dump_to(const char *path);

// The bench driver's `dump`: the next frames' text goes to `path`, or back to the usual place.
uint64_t sup_mac_dump_to(const uint8_t *path, size_t len) {
    char c[1024];
    if (len >= sizeof(c)) return 0;
    memcpy(c, path, len);
    c[len] = 0;
    sup_ui_dump_to(c);
    return 1;
}

// The bench driver's `pages`: when this page's .txt and .png equal the last one's, the list did not
// move, so this pair goes and the walk ends.
uint64_t sup_mac_same_page(const uint8_t *last, size_t last_len, const uint8_t *now, size_t now_len) {
    @autoreleasepool {
        NSString *a = [[NSString alloc] initWithBytes:last length:last_len encoding:NSUTF8StringEncoding];
        NSString *b = [[NSString alloc] initWithBytes:now length:now_len encoding:NSUTF8StringEncoding];
        for (NSString *ext in @[ @".txt", @".png" ]) {
            NSData *x = [NSData dataWithContentsOfFile:[a stringByAppendingString:ext]];
            NSData *y = [NSData dataWithContentsOfFile:[b stringByAppendingString:ext]];
            if (!x || !y || ![x isEqualToData:y]) return 0;
        }
        for (NSString *ext in @[ @".txt", @".png" ]) unlink([b stringByAppendingString:ext].fileSystemRepresentation);
        return 1;
    }
}

// The baseline's logo mask, 139 x 66 coverage bytes.
static const unsigned char kLogoMask[] = {
#embed "assets/sup-logo-mask.gray"
};

uint64_t sup_mac_logo_mask(uint8_t *out, size_t cap) {
    if (cap < sizeof(kLogoMask)) return 0;
    memcpy(out, kLogoMask, sizeof(kLogoMask));
    return sizeof(kLogoMask);
}

static NSMutableArray<NSString *> *g_events;

static void push_event(NSString *event) {
    if (!g_events) g_events = [NSMutableArray array];
    [g_events addObject:event];
    if (!NSApp) return;
    // Ends the event wait so the command runs now rather than at the next timeout.
    NSEvent *wake = [NSEvent otherEventWithType:NSEventTypeApplicationDefined location:NSZeroPoint modifierFlags:0
                                      timestamp:0 windowNumber:0 context:nil subtype:0 data1:0 data2:0];
    if (wake) [NSApp postEvent:wake atStart:NO];
}

@interface SupMenuTarget : NSObject
- (void)run:(NSMenuItem *)item;
@end
@implementation SupMenuTarget
- (void)run:(NSMenuItem *)item {
    push_event([@"menu:" stringByAppendingString:item.representedObject]);
}
@end
static SupMenuTarget *g_target;

static void open_urls(id self, SEL cmd, NSApplication *app, NSArray<NSURL *> *urls) {
    for (NSURL *url in urls) push_event([@"url:" stringByAppendingString:url.absoluteString]);
}

static NSMenuItem *item(NSString *title, NSString *command, NSString *key, NSEventModifierFlags mods) {
    NSMenuItem *it = [[NSMenuItem alloc] initWithTitle:title action:@selector(run:) keyEquivalent:key];
    it.representedObject = command;
    if (key.length) it.keyEquivalentModifierMask = mods;
    if (!g_target) g_target = [[SupMenuTarget alloc] init];
    it.target = g_target;
    return it;
}

static NSMenu *dock_menu(id self, SEL cmd, NSApplication *app) {
    NSMenu *menu = [[NSMenu alloc] init];
    [menu addItem:item(@"Refresh Pull Requests", @"refresh", @"", 0)];
    return menu;
}

// The delegate is the toolkit's. Adding the methods before main covers a cold launch by link.
__attribute__((constructor)) static void extend_delegate(void) {
    Class c = objc_getClass("UiAppDelegate");
    if (!c) return;
    class_addMethod(c, @selector(application:openURLs:), (IMP)open_urls, "v@:@@");
    class_addMethod(c, @selector(applicationDockMenu:), (IMP)dock_menu, "@@:@");
}

static NSMenu *top_menu(NSString *title, NSInteger at) {
    NSMenu *bar = NSApp.mainMenu;
    NSMenuItem *found = [bar itemWithTitle:title];
    for (NSMenuItem *top in bar.itemArray)
        if (!found && [top.submenu.title isEqualToString:title]) found = top;
    if (found) return found.submenu;
    NSMenuItem *top = [[NSMenuItem alloc] init];
    top.submenu = [[NSMenu alloc] initWithTitle:title];
    [bar insertItem:top atIndex:(at < 0 || at > bar.numberOfItems) ? bar.numberOfItems : at];
    return top.submenu;
}

static NSInteger fill(NSMenu *menu, NSInteger at, NSArray<NSMenuItem *> *items) {
    for (NSMenuItem *it in items) [menu insertItem:it atIndex:at++];
    return at;
}

uint64_t sup_mac_install(void) {
    static BOOL done;
    if (done) return 1;
    done = YES;
    @autoreleasepool {
        [NSApplication sharedApplication];
        if (!NSApp.mainMenu) NSApp.mainMenu = [[NSMenu alloc] init];
        const NSEventModifierFlags cmd = NSEventModifierFlagCommand;
        NSMenuItem *sep;
#define SEP (sep = [NSMenuItem separatorItem])
        NSMenu *app = NSApp.mainMenu.numberOfItems ? [NSApp.mainMenu itemAtIndex:0].submenu : top_menu(@"Sup", 0);
        NSMenuItem *about = [[NSMenuItem alloc] initWithTitle:@"About Sup" action:@selector(orderFrontStandardAboutPanel:) keyEquivalent:@""];
        about.target = NSApp;
        NSMenuItem *services = [[NSMenuItem alloc] initWithTitle:@"Services" action:nil keyEquivalent:@""];
        services.submenu = [[NSMenu alloc] initWithTitle:@"Services"];
        NSApp.servicesMenu = services.submenu;
        fill(app, 0, @[ about, item(@"Check for Updates…", @"update", @"", 0), SEP,
                        item(@"Switch Theme…", @"theme", @",", cmd), item(@"Change Font…", @"font", @"", 0),
                        item(@"Browser Extension (GitHub PR Links)…", @"extension", @"", 0),
                        item(@"Command Palette…", @"palette", @"k", cmd), SEP, services, SEP ]);

        NSMenu *file = top_menu(@"File", 1);
        fill(file, 0, @[ item(@"Refresh Pull Requests", @"refresh", @"r", cmd) ]);

        NSMenu *edit = top_menu(@"Edit", 2);
        [edit addItem:SEP];
        [edit addItem:item(@"Find…", @"find", @"f", cmd)];

        NSMenu *view = top_menu(@"View", 3);
        fill(view, 0, @[ item(@"Command Palette…", @"palette", @"", 0), item(@"Toggle Preview Pane", @"preview", @"", 0),
                         item(@"Switch Theme…", @"theme", @"", 0), item(@"Change Font…", @"font", @"", 0), SEP,
                         item(@"All Pull Requests", @"all", @"", 0), item(@"My Pull Requests", @"mine", @"", 0),
                         item(@"Review Requests", @"reviews", @"", 0), SEP ]);

        NSMenu *window = top_menu(@"Window", 4);
        // Moved, not remade: the toolkit keeps a pointer to this item.
        NSInteger close = [window indexOfItemWithTarget:nil andAction:@selector(performClose:)];
        if (close >= 0) {
            NSMenuItem *it = [window itemAtIndex:close];
            [window removeItemAtIndex:close];
            it.title = @"Close Window";
            [file addItem:SEP];
            [file addItem:it];
        }
        [window addItem:SEP];
        NSMenuItem *front = [[NSMenuItem alloc] initWithTitle:@"Bring All to Front" action:@selector(arrangeInFront:) keyEquivalent:@""];
        front.target = NSApp;
        [window addItem:front];
        NSApp.windowsMenu = window;

        NSMenu *help = top_menu(@"Help", -1);
        fill(help, 0, @[ item(@"Send Feedback…", @"feedback", @"", 0), item(@"Star Sup on GitHub", @"star", @"", 0), SEP,
                         item(@"Keyboard Shortcuts", @"shortcuts", @"", 0) ]);
        NSApp.helpMenu = help;
#undef SEP
        [NSNotificationCenter.defaultCenter addObserverForName:NSApplicationDidBecomeActiveNotification object:nil queue:nil
                                                    usingBlock:^(NSNotification *note) { push_event(@"active"); }];
    }
    return 1;
}

// Copies the oldest queued event and returns its length, 0 when there is none.
uint64_t sup_mac_poll(uint8_t *out, size_t cap) {
    if (!g_events.count) return 0;
    @autoreleasepool {
        const char *s = g_events.firstObject.UTF8String;
        size_t len = strlen(s);
        if (len > cap) len = cap;
        memcpy(out, s, len);
        [g_events removeObjectAtIndex:0];
        return len;
    }
}

uint64_t sup_mac_icon_png(uint8_t *out, size_t cap) {
    if (out && cap >= sizeof kIconPng) memcpy(out, kIconPng, sizeof kIconPng);
    return sizeof kIconPng;
}

// Straight (unpremultiplied) RGBA.
uint64_t sup_mac_set_icon(const uint8_t *rgba, size_t len, uint64_t w, uint64_t h) {
    if (!w || !h || len < w * h * 4) return 0;
    @autoreleasepool {
        NSBitmapImageRep *rep = [[NSBitmapImageRep alloc]
            initWithBitmapDataPlanes:NULL pixelsWide:w pixelsHigh:h bitsPerSample:8 samplesPerPixel:4 hasAlpha:YES
                            isPlanar:NO colorSpaceName:NSDeviceRGBColorSpace bitmapFormat:NSBitmapFormatAlphaNonpremultiplied
                         bytesPerRow:w * 4 bitsPerPixel:32];
        if (!rep) return 0;
        memcpy(rep.bitmapData, rgba, w * h * 4);
        NSImage *image = [[NSImage alloc] initWithSize:NSMakeSize(w, h)];
        [image addRepresentation:rep];
        [NSApplication sharedApplication].applicationIconImage = image;
    }
    return 1;
}

// The running .app's path, empty for a bare binary.
uint64_t sup_mac_bundle(uint8_t *out, size_t cap) {
    @autoreleasepool {
        NSString *path = NSBundle.mainBundle.bundlePath;
        if (![path hasSuffix:@".app"]) return 0;
        const char *u = path.UTF8String;
        size_t len = strlen(u);
        if (len > cap) return 0;
        memcpy(out, u, len);
        return len;
    }
}

// Atomically exchanges two app bundles.
uint64_t sup_mac_swap(const uint8_t *a, size_t an, const uint8_t *b, size_t bn) {
    char x[4096], y[4096];
    if (an >= sizeof x || bn >= sizeof y) return 0;
    memcpy(x, a, an); x[an] = 0;
    memcpy(y, b, bn); y[bn] = 0;
    return renamex_np(x, y, RENAME_SWAP) == 0;
}

// The menu tree as text, so a headless run can check it.
static void describe(NSMenu *menu, NSMutableString *out, int depth) {
    for (NSMenuItem *it in menu.itemArray) {
        NSString *title = it.isSeparatorItem ? @"---" : (it.submenu && !depth ? it.submenu.title : it.title);
        [out appendFormat:@"%*s%@", depth * 2, "", title];
        if (it.keyEquivalent.length) {
            NSEventModifierFlags m = it.keyEquivalentModifierMask;
            [out appendFormat:@"  [%s%s%s%s%@]", m & NSEventModifierFlagControl ? "ctrl-" : "", m & NSEventModifierFlagOption ? "alt-" : "",
                              m & NSEventModifierFlagShift ? "shift-" : "", m & NSEventModifierFlagCommand ? "cmd-" : "", it.keyEquivalent];
        }
        [out appendString:@"\n"];
        if (it.submenu) describe(it.submenu, out, depth + 1);
    }
}

uint64_t sup_mac_describe(uint8_t *out, size_t cap) {
    @autoreleasepool {
        NSMutableString *s = [NSMutableString string];
        describe(NSApp.mainMenu, s, 0);
        const char *u = s.UTF8String;
        size_t len = strlen(u);
        if (len > cap) len = cap;
        memcpy(out, u, len);
        return len;
    }
}

// Test hook: delivers `url` through the delegate method a real Apple event reaches.
uint64_t sup_mac_test_url(const uint8_t *url, size_t len) {
    @autoreleasepool {
        NSString *s = [[NSString alloc] initWithBytes:url length:len encoding:NSUTF8StringEncoding];
        NSURL *u = s ? [NSURL URLWithString:s] : nil;
        id delegate = [[objc_getClass("UiAppDelegate") alloc] init];
        if (!u || ![delegate respondsToSelector:@selector(application:openURLs:)]) return 0;
        [delegate application:NSApp openURLs:@[ u ]];
        return 1;
    }
}

// The toolkit's window: the one holding its Metal view.
static NSWindow *main_window(void) {
    for (NSWindow *w in NSApp.windows) {
        for (NSView *v in w.contentView.subviews) {
            if ([NSStringFromClass(v.class) containsString:@"UiMetalView"]) return w;
        }
    }
    return nil;
}

// The baseline's traffic lights sit at x 16, y 18 from the top; AppKit puts them back on every
// layout, so they are moved again after a resize or leaving full screen.
static void place_lights(NSWindow *w) {
    NSButton *close = [w standardWindowButton:NSWindowCloseButton];
    NSView *bar = close.superview.superview;
    if (!bar || (w.styleMask & NSWindowStyleMaskFullScreen)) return;
    CGFloat size = close.frame.size.height, gap = [w standardWindowButton:NSWindowMiniaturizeButton].frame.origin.x - close.frame.origin.x;
    if (gap <= 0) return;
    NSRect frame = bar.frame;
    frame.size.height = size + 36;
    frame.origin.y = w.frame.size.height - frame.size.height;
    bar.frame = frame;
    int i = 0;
    for (NSNumber *b in @[ @(NSWindowCloseButton), @(NSWindowMiniaturizeButton), @(NSWindowZoomButton) ]) {
        [[w standardWindowButton:b.unsignedIntegerValue] setFrameOrigin:NSMakePoint(16 + gap * i++, 18)];
    }
}

static void keep_lights(NSWindow *w) {
    static BOOL watching;
    place_lights(w);
    if (watching) return;
    watching = YES;
    // Centred where the baseline opens: half the screen's spare height, plus the menu bar.
    NSRect screen = w.screen.frame, frame = w.frame;
    CGFloat bar = NSMaxY(screen) - NSMaxY(w.screen.visibleFrame);
    [w setFrameOrigin:NSMakePoint(NSMidX(screen) - frame.size.width / 2, NSMinY(screen) + (screen.size.height - frame.size.height) / 2 + bar)];
    for (NSNotificationName name in @[ NSWindowDidResizeNotification, NSWindowDidExitFullScreenNotification,
                                       NSWindowDidBecomeKeyNotification, NSWindowDidResignKeyNotification ]) {
        [NSNotificationCenter.defaultCenter addObserverForName:name object:w queue:nil
                                                    usingBlock:^(NSNotification *note) { place_lights(note.object); }];
    }
}

// Glass puts a behind-window blur under the app's translucent frame, in place of the toolkit's
// opaque backing (which the toolkit leaves alone while we never ask it for its own glass).
uint64_t sup_mac_material(uint64_t glass, uint64_t dark) {
    NSWindow *w = main_window();
    if (!w) return 0;
    NSView *root = w.contentView;
    NSVisualEffectView *blur = nil;
    for (NSView *v in root.subviews) {
        if ([v.identifier isEqualToString:@"sup-blur"]) blur = (NSVisualEffectView *)v;
        else if (![v isKindOfClass:NSVisualEffectView.class] && v.layer.opaque
                 && ![NSStringFromClass(v.class) containsString:@"UiMetalView"]) {
            v.identifier = @"sup-backing";
        }
    }
    for (NSView *v in root.subviews) {
        if ([v.identifier isEqualToString:@"sup-backing"]) v.hidden = YES;
    }
    // As the baseline: the app's appearance follows the theme, not the system.
    NSApp.appearance = [NSAppearance appearanceNamed:dark ? NSAppearanceNameDarkAqua : NSAppearanceNameAqua];
    w.appearance = nil;
    w.opaque = glass == 0;
    // Not quite clear, which would lose the window shadow.
    w.backgroundColor = [NSColor colorWithSRGBRed:0 green:0 blue:0 alpha:glass ? 0.0001 : 1];
    w.collectionBehavior = NSWindowCollectionBehaviorDefault;
    for (NSView *v in root.subviews) {
        // Two drawables, as the baseline tunes it.
        if ([v.layer isKindOfClass:CAMetalLayer.class]) {
            ((CAMetalLayer *)v.layer).maximumDrawableCount = 2;
            v.layer.opaque = glass == 0;
        }
    }
    keep_lights(w);
    if (!glass) {
        [blur removeFromSuperview];
        return 1;
    }
    if (!blur) {
        blur = [[NSVisualEffectView alloc] initWithFrame:root.bounds];
        blur.identifier = @"sup-blur";
        blur.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
        blur.material = NSVisualEffectMaterialSidebar;
        blur.blendingMode = NSVisualEffectBlendingModeBehindWindow;
        blur.state = NSVisualEffectStateFollowsWindowActiveState;
        [root addSubview:blur positioned:NSWindowBelow relativeTo:nil];
    }
    [w invalidateShadow];
    return 1;
}

// pkg/ui draws animation frames from a display link it only has on macOS 14.
uint64_t sup_mac_old_os(void) {
    if (@available(macOS 14.0, *)) return 0;
    return 1;
}

// A press on the empty title bar, which the baseline's own top bar handles the same way.
uint64_t sup_mac_window_drag(uint32_t clicks) {
    // A press in a window that is not key yet still has to land on it.
    NSWindow *w = NSApp.keyWindow ?: NSApp.mainWindow ?: NSApp.windows.firstObject;
    if (!w) return 0;
    if (clicks >= 2) {
        NSString *what = [NSUserDefaults.standardUserDefaults stringForKey:@"AppleActionOnDoubleClick"];
        if ([what isEqualToString:@"Minimize"]) [w performMiniaturize:nil];
        else if (![what isEqualToString:@"None"]) [w performZoom:nil];
        return 2;
    }
    NSEvent *e = NSApp.currentEvent;
    if (e.type != NSEventTypeLeftMouseDown && e.type != NSEventTypeLeftMouseDragged) return 0;
    [w performWindowDragWithEvent:e];
    return 1;
}
