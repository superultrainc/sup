// Drives a real Sup window for checks. Injected into a throwaway copy, never linked into the app:
//   clang -fobjc-arc -dynamiclib -framework AppKit -framework QuartzCore tools/drive.m -o drive.dylib
//   DYLD_INSERT_LIBRARIES=drive.dylib SUP_DRIVE='wait:2000;key:cmd-k;state:palette' Sup
// Steps: wait:ms key:[cmd-|shift-]name type:text click:x,y menu:Title dock:Title resize:WxH
// fullscreen url:sup://... state:label tree:path icon:path quit. SUP_DRIVE_EARLY_URL=sup://...
// sends that link before the app has finished launching, as a cold open would. SUP_DRIVE_LOG takes the report.
// No screen capture: it raises macOS permission prompts.
// The window is shown without activating unless SUP_DRIVE_ACTIVATE=1.
#import <AppKit/AppKit.h>
#import <QuartzCore/QuartzCore.h>
#import <objc/runtime.h>

static NSArray<NSString *> *g_steps;
static NSUInteger g_at;
static NSString *g_front;

static void note(NSString *line) {
    const char *path = getenv("SUP_DRIVE_LOG");
    FILE *f = path ? fopen(path, "a") : stderr;
    if (!f) return;
    fprintf(f, "%s\n", line.UTF8String);
    if (f != stderr) fclose(f); else fflush(f);
}

static NSWindow *main_window(void) {
    for (NSWindow *w in NSApp.windows)
        for (NSView *v in w.contentView.subviews)
            if ([NSStringFromClass(v.class) containsString:@"UiMetalView"] || [NSStringFromClass(v.class) containsString:@"GPUIView"]) return w;
    return NSApp.windows.firstObject;
}

static void post_key(NSString *spec) {
    NSEventModifierFlags mods = 0;
    NSArray *p = [spec componentsSeparatedByString:@"-"];
    NSString *name = spec;
    if (spec.length > 1 && p.count == 2) {
        mods = [p[0] isEqual:@"cmd"] ? NSEventModifierFlagCommand : [p[0] isEqual:@"shift"] ? NSEventModifierFlagShift
             : [p[0] isEqual:@"ctrl"] ? NSEventModifierFlagControl : NSEventModifierFlagOption;
        name = p[1];
    }
    NSDictionary *named = @{ @"enter": @[@36, @"\r"], @"escape": @[@53, @"\x1b"], @"tab": @[@48, @"\t"],
        @"backspace": @[@51, @"\x7f"], @"space": @[@49, @" "], @"up": @[@126, @"\uF700"], @"down": @[@125, @"\uF701"],
        @"left": @[@123, @"\uF702"], @"right": @[@124, @"\uF703"] };
    // ANSI key codes of a..z.
    static const unsigned short letters[26] = { 0, 11, 8, 2, 14, 3, 5, 4, 34, 38, 40, 37, 46, 45, 31, 35, 12, 15, 1, 17, 32, 9, 13, 7, 16, 6 };
    unsigned short code = 0;
    NSString *chars = name;
    if (named[name]) { code = [named[name][0] unsignedShortValue]; chars = named[name][1]; }
    else if (name.length == 1) {
        unichar c = [name.lowercaseString characterAtIndex:0];
        if (c >= 'a' && c <= 'z') code = letters[c - 'a'];
        else if (c == ',') code = 43;
        else if (c == '/') code = 44;
        else code = 50;
    }
    NSWindow *w = main_window();
    for (int down = 1; down >= 0; down--) {
        NSEvent *e = [NSEvent keyEventWithType:down ? NSEventTypeKeyDown : NSEventTypeKeyUp location:NSZeroPoint
            modifierFlags:mods timestamp:NSProcessInfo.processInfo.systemUptime windowNumber:w.windowNumber context:nil
            characters:chars charactersIgnoringModifiers:chars isARepeat:NO keyCode:code];
        [NSApp postEvent:e atStart:NO];
    }
}

static void post_click(double x, double y) {
    NSWindow *w = main_window();
    NSPoint p = NSMakePoint(x, w.contentView.bounds.size.height - y);
    for (NSNumber *type in @[@(NSEventTypeMouseMoved), @(NSEventTypeLeftMouseDown), @(NSEventTypeLeftMouseUp)]) {
        NSEvent *e = [NSEvent mouseEventWithType:type.unsignedIntegerValue location:p modifierFlags:0
            timestamp:NSProcessInfo.processInfo.systemUptime windowNumber:w.windowNumber context:nil
            eventNumber:0 clickCount:1 pressure:type.unsignedIntegerValue == NSEventTypeLeftMouseDown ? 1 : 0];
        [NSApp postEvent:e atStart:NO];
    }
}

static BOOL perform(NSMenu *menu, NSString *title) {
    [menu update];
    for (NSInteger i = 0; i < menu.numberOfItems; i++) {
        NSMenuItem *it = [menu itemAtIndex:i];
        if (it.submenu && perform(it.submenu, title)) return YES;
        if (!it.submenu && [it.title isEqualToString:title]) {
            note([NSString stringWithFormat:@"menu '%@' enabled=%d action=%@", title, it.enabled, NSStringFromSelector(it.action)]);
            [menu performActionForItemAtIndex:i];
            return YES;
        }
    }
    return NO;
}

static void report(NSString *label) {
    NSWindow *w = main_window();
    NSString *front = NSWorkspace.sharedWorkspace.frontmostApplication.localizedName;
    NSMutableString *views = [NSMutableString string];
    for (NSView *v in w.contentView.subviews)
        [views appendFormat:@" %@%@%@=%.0f,%.0f,%.0fx%.0f", NSStringFromClass(v.class), v.identifier.length ? [@"#" stringByAppendingString:v.identifier] : @"", v.hidden ? @"(hidden)" : @"",
            v.frame.origin.x, v.frame.origin.y, v.frame.size.width, v.frame.size.height];
    note([NSString stringWithFormat:@"state %@: windows=%lu size=%.0fx%.0f visible=%d key=%d active=%d fullscreen=%d opaque=%d front_before=%@ front_now=%@ responder=%@ views=[%@ ] safe_top=%.0f",
        label, NSApp.windows.count, w.contentView.bounds.size.width, w.contentView.bounds.size.height, w.visible, w.keyWindow, NSApp.active,
        (w.styleMask & NSWindowStyleMaskFullScreen) != 0, w.opaque, g_front, front, NSStringFromClass(w.firstResponder.class), views, w.contentView.safeAreaInsets.top]);
}

// The window and its view and layer tree as text, so two builds can be diffed.
static NSString *color(CGColorRef c) {
    if (!c) return @"nil";
    NSColor *n = [[NSColor colorWithCGColor:c] colorUsingColorSpace:NSColorSpace.sRGBColorSpace];
    return n ? [NSString stringWithFormat:@"%.3f,%.3f,%.3f,%.3f", n.redComponent, n.greenComponent, n.blueComponent, n.alphaComponent] : @"pattern";
}

static NSString *rect(NSRect r) {
    return [NSString stringWithFormat:@"%.0f,%.0f,%.0fx%.0f", r.origin.x, r.origin.y, r.size.width, r.size.height];
}

static NSString *value(id o, NSString *key) {
    return [o respondsToSelector:NSSelectorFromString(key)] ? [NSString stringWithFormat:@"%@", [o valueForKey:key]] : @"-";
}

static void dump_layer(CALayer *l, int depth, NSMutableString *out) {
    [out appendFormat:@"%*slayer %@ %@ opaque=%d opacity=%.2f hidden=%d radius=%.1f curve=%@ bg=%@ masks=%d shadow=%.2f filters=%lu",
        depth * 2, "", NSStringFromClass(l.class), rect(l.frame), l.opaque, l.opacity, l.hidden, l.cornerRadius, l.cornerCurve,
        color(l.backgroundColor), l.masksToBounds, l.shadowOpacity, l.filters.count];
    if ([l isKindOfClass:CAMetalLayer.class]) {
        CAMetalLayer *m = (CAMetalLayer *)l;
        NSString *space = m.colorspace ? CFBridgingRelease(CGColorSpaceCopyName(m.colorspace)) : @"nil";
        [out appendFormat:@" metal format=%lu drawables=%lu colorspace=%@ scale=%.0f", (unsigned long)m.pixelFormat, (unsigned long)m.maximumDrawableCount, space, m.contentsScale];
    }
    [out appendString:@"\n"];
}

static void dump_view(NSView *v, int depth, NSMutableString *out) {
    [out appendFormat:@"%*s%@ id=%@ %@ hidden=%d alpha=%.2f", depth * 2, "", NSStringFromClass(v.class), v.identifier ?: @"-", rect(v.frame), v.hidden, v.alphaValue];
    if ([v isKindOfClass:NSVisualEffectView.class]) {
        NSVisualEffectView *e = (NSVisualEffectView *)v;
        [out appendFormat:@" material=%ld blending=%ld state=%ld emphasized=%d appearance=%@ mask=%d", (long)e.material, (long)e.blendingMode, (long)e.state, e.emphasized, e.effectiveAppearance.name, e.maskImage != nil];
    }
    if ([NSStringFromClass(v.class) containsString:@"Glass"])
        [out appendFormat:@" style=%@ tint=%@ corner=%@", value(v, @"style"), value(v, @"tintColor"), value(v, @"cornerRadius")];
    [out appendString:@"\n"];
    if (v.layer) dump_layer(v.layer, depth + 1, out);
    // An effect view's insides are AppKit's own and follow from its settings.
    if ([v isKindOfClass:NSVisualEffectView.class]) return;
    for (NSView *sub in v.subviews) dump_view(sub, depth + 1, out);
}

static void dump_tree(NSString *path) {
    NSWindow *w = main_window();
    NSMutableString *out = [NSMutableString string];
    [out appendFormat:@"window %@ frame=%@ content=%@ screen=%@ safe_top=%.0f\n", NSStringFromClass(w.class), rect(w.frame), rect(w.contentView.frame),
        rect(w.screen.frame), w.contentView.safeAreaInsets.top];
    [out appendFormat:@"window opaque=%d bg=%@ shadow=%d appearance=%@ app_appearance=%@ level=%ld behavior=%lu colorspace=%@\n", w.opaque, color(w.backgroundColor.CGColor),
        w.hasShadow, w.effectiveAppearance.name, NSApp.appearance.name, (long)w.level, (unsigned long)w.collectionBehavior, w.colorSpace.localizedName];
    [out appendFormat:@"window mask=%lu titlebarTransparent=%d titleVisibility=%ld separator=%ld toolbar=%d movable=%d movableByBg=%d min=%.0fx%.0f\n",
        (unsigned long)w.styleMask, w.titlebarAppearsTransparent, (long)w.titleVisibility, (long)w.titlebarSeparatorStyle, w.toolbar != nil, w.movable,
        w.movableByWindowBackground, w.contentMinSize.width, w.contentMinSize.height];
    for (NSNumber *b in @[@(NSWindowCloseButton), @(NSWindowMiniaturizeButton), @(NSWindowZoomButton)]) {
        NSButton *button = [w standardWindowButton:b.unsignedIntegerValue];
        [out appendFormat:@"button%@ %@ in_window=%@\n", b, rect(button.frame), rect([button convertRect:button.bounds toView:nil])];
    }
    dump_view(w.contentView, 0, out);
    for (NSWindow *other in NSApp.windows)
        if (other != w) [out appendFormat:@"other window %@ %@ visible=%d\n", NSStringFromClass(other.class), rect(other.frame), other.visible];
    [out writeToFile:path atomically:YES encoding:NSUTF8StringEncoding error:nil];
}

static void next_step(void);

static void after(double ms) {
    NSTimer *t = [NSTimer timerWithTimeInterval:ms / 1000 repeats:NO block:^(NSTimer *unused) { next_step(); }];
    [NSRunLoop.mainRunLoop addTimer:t forMode:NSRunLoopCommonModes];
}

// A real GetURL Apple event addressed to this process only; nothing is registered with the system.
static void send_url(NSString *url) {
    NSAppleEventDescriptor *e = [NSAppleEventDescriptor appleEventWithEventClass:kInternetEventClass eventID:kAEGetURL
        targetDescriptor:[NSAppleEventDescriptor descriptorWithProcessIdentifier:getpid()]
        returnID:kAutoGenerateReturnID transactionID:kAnyTransactionID];
    [e setParamDescriptor:[NSAppleEventDescriptor descriptorWithString:url] forKeyword:keyDirectObject];
    NSError *err = nil;
    [e sendEventWithOptions:NSAppleEventSendNoReply timeout:2 error:&err];
    note([NSString stringWithFormat:@"url sent %@ %@ window_yet=%d", url, err ? err.localizedDescription : @"ok", NSApp.windows.count > 0]);
}

static void next_step(void) {
    if (g_at >= g_steps.count) return;
    NSString *step = g_steps[g_at++];
    NSRange colon = [step rangeOfString:@":"];
    NSString *verb = colon.length ? [step substringToIndex:colon.location] : step;
    NSString *arg = colon.length ? [step substringFromIndex:colon.location + 1] : @"";
    double pause = 350;
    if ([verb isEqual:@"wait"]) pause = arg.doubleValue;
    else if ([verb isEqual:@"key"]) post_key(arg);
    else if ([verb isEqual:@"type"]) for (NSUInteger i = 0; i < arg.length; i++) post_key([arg substringWithRange:NSMakeRange(i, 1)]);
    else if ([verb isEqual:@"click"]) {
        NSArray *p = [arg componentsSeparatedByString:@","];
        post_click([p[0] doubleValue], [p[1] doubleValue]);
    } else if ([verb isEqual:@"menu"]) {
        if (!perform(NSApp.mainMenu, arg)) note([@"menu missing: " stringByAppendingString:arg]);
    } else if ([verb isEqual:@"dock"]) {
        id d = NSApp.delegate;
        NSMenu *m = [d respondsToSelector:@selector(applicationDockMenu:)] ? [d applicationDockMenu:NSApp] : nil;
        note([NSString stringWithFormat:@"dock menu: %@", [[m.itemArray valueForKey:@"title"] componentsJoinedByString:@", "]]);
        if (arg.length && !perform(m, arg)) note([@"dock item missing: " stringByAppendingString:arg]);
    } else if ([verb isEqual:@"resize"]) {
        NSArray *p = [arg componentsSeparatedByString:@"x"];
        [main_window() setContentSize:NSMakeSize([p[0] doubleValue], [p[1] doubleValue])];
    } else if ([verb isEqual:@"fullscreen"]) {
        [main_window() toggleFullScreen:nil];
    } else if ([verb isEqual:@"url"]) {
        send_url(arg);
    } else if ([verb isEqual:@"state"]) report(arg);
    else if ([verb isEqual:@"tree"]) dump_tree(arg);
    else if ([verb isEqual:@"icon"]) {
        NSBitmapImageRep *rep = [NSBitmapImageRep imageRepWithData:NSApp.applicationIconImage.TIFFRepresentation];
        [[rep representationUsingType:NSBitmapImageFileTypePNG properties:@{}] writeToFile:arg atomically:YES];
    } else if ([verb isEqual:@"quit"]) {
        note(@"quit");
        if (!perform(NSApp.mainMenu, @"Quit Sup")) [NSApp terminate:nil];
    }
    after(pause);
}

__attribute__((constructor)) static void drive(void) {
    const char *script = getenv("SUP_DRIVE");
    if (!script) return;
    // Only the app under test: helpers it spawns must not replay the script.
    unsetenv("DYLD_INSERT_LIBRARIES");
    g_steps = [@(script) componentsSeparatedByString:@";"];
    g_front = NSWorkspace.sharedWorkspace.frontmostApplication.localizedName;
    if (!getenv("SUP_DRIVE_ACTIVATE")) {
        Method m = class_getInstanceMethod(NSWindow.class, @selector(makeKeyAndOrderFront:));
        method_setImplementation(m, imp_implementationWithBlock(^(NSWindow *w, id sender) { [w orderFrontRegardless]; }));
        for (NSString *sel in @[@"activateIgnoringOtherApps:", @"activate"]) {
            Method a = class_getInstanceMethod(NSApplication.class, NSSelectorFromString(sel));
            if (a) method_setImplementation(a, imp_implementationWithBlock(^(id app) {}));
        }
        Method r = class_getInstanceMethod(NSRunningApplication.class, @selector(activateWithOptions:));
        method_setImplementation(r, imp_implementationWithBlock(^BOOL(id app, NSUInteger options) { return NO; }));
    }
    // A cold open: the link is on its way while the app is still launching, before any window.
    // Sent as finishLaunching returns, the first moment this process can be addressed.
    if (getenv("SUP_DRIVE_EARLY_URL")) {
        Method f = class_getInstanceMethod(NSApplication.class, @selector(finishLaunching));
        void (*original)(id, SEL) = (void *)method_getImplementation(f);
        method_setImplementation(f, imp_implementationWithBlock(^(id app) {
            original(app, @selector(finishLaunching));
            send_url(@(getenv("SUP_DRIVE_EARLY_URL")));
        }));
    }
    after(1500);
}
