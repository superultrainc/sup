// Installed font families for the font picker, newline separated.
#import <CoreText/CoreText.h>
#import <Foundation/Foundation.h>
#import <dlfcn.h>

uint64_t sup_fonts_families(uint8_t *out, size_t cap) {
    @autoreleasepool {
        CFArrayRef names = CTFontManagerCopyAvailableFontFamilyNames();
        if (!names) return 0;
        uint64_t n = 0;
        for (NSString *name in (__bridge NSArray *)names) {
            if ([name hasPrefix:@"."]) continue;
            const char *u = name.UTF8String;
            size_t len = strlen(u);
            if (n + len + 1 > cap) break;
            memcpy(out + n, u, len);
            out[n + len] = '\n';
            n += len + 1;
        }
        CFRelease(names);
        return n;
    }
}

// The interface font. pkg/ui draws its built-in faces from CTFontCreateUIFontForLanguage and lets
// an app rebind only its own slots, so the app's definition of that call stands in for the system
// one and hands back the chosen family. Weights are applied by the renderer on top.
static CTFontDescriptorRef sup_ui_desc;
static BOOL sup_ui_mono;

typedef CTFontRef (*SupUIFont)(CTFontUIFontType, CGFloat, CFStringRef);

CTFontRef CTFontCreateUIFontForLanguage(CTFontUIFontType type, CGFloat size, CFStringRef language) {
    static SupUIFont real;
    if (!real) real = (SupUIFont)dlsym(RTLD_NEXT, "CTFontCreateUIFontForLanguage");
    if (type == kCTFontUIFontSystem) {
        if (sup_ui_mono) return real(kCTFontUIFontUserFixedPitch, size, language);
        if (sup_ui_desc) return CTFontCreateWithFontDescriptor(sup_ui_desc, size, NULL);
    }
    return real(type, size, language);
}

// The baseline's "medium" text is set in the Regular face (gpui finds no Medium in the system
// family), so pkg/ui's request for the medium weight trait, 0.23, asks for regular instead.
typedef CTFontDescriptorRef (*SupDescribe)(CFDictionaryRef);

CTFontDescriptorRef CTFontDescriptorCreateWithAttributes(CFDictionaryRef attributes) {
    static SupDescribe real;
    if (!real) real = (SupDescribe)dlsym(RTLD_NEXT, "CTFontDescriptorCreateWithAttributes");
    if (attributes && CFDictionaryGetCount(attributes) == 1) {
        CFDictionaryRef traits = CFDictionaryGetValue(attributes, kCTFontTraitsAttribute);
        CFNumberRef weight = traits && CFDictionaryGetCount(traits) == 1 ? CFDictionaryGetValue(traits, kCTFontWeightTrait) : NULL;
        double w = 0;
        if (weight && CFNumberGetValue(weight, kCFNumberDoubleType, &w) && w > 0.22 && w < 0.24)
            return real((__bridge CFDictionaryRef)@{ (__bridge id)kCTFontTraitsAttribute: @{ (__bridge id)kCTFontWeightTrait: @0.0 } });
    }
    return real(attributes);
}

/// Takes a family name in any case; empty or unknown goes back to the system font.
uint64_t sup_fonts_set_ui(const uint8_t *name, size_t len) {
    @autoreleasepool {
        NSString *want = [[NSString alloc] initWithBytes:name length:len encoding:NSUTF8StringEncoding];
        CTFontDescriptorRef desc = NULL;
        sup_ui_mono = want && [want caseInsensitiveCompare:@"SF Mono"] == NSOrderedSame;
        // Matching by name reads one family; listing them all costs ~17 ms at launch.
        if (want.length && !sup_ui_mono) {
            CTFontDescriptorRef asked = CTFontDescriptorCreateWithAttributes((__bridge CFDictionaryRef)@{ (__bridge id)kCTFontFamilyNameAttribute: want });
            NSSet *must = [NSSet setWithObject:(__bridge id)kCTFontFamilyNameAttribute];
            desc = CTFontDescriptorCreateMatchingFontDescriptor(asked, (__bridge CFSetRef)must);
            CFRelease(asked);
        }
        // The old descriptor is left alone: a frame may still be reading it.
        sup_ui_desc = desc;
        return desc != NULL || sup_ui_mono || !want.length;
    }
}

// CoreGraphics thickens light text when font smoothing is on and leaves dark text alone. The
// baseline does the same per colour; pkg/ui caches one mask per glyph, so here the theme decides.
static BOOL sup_smooth = YES;
typedef void (*SupSmooth)(CGContextRef, bool);
void CGContextSetAllowsFontSmoothing(CGContextRef c, bool allows) {
    static SupSmooth real;
    if (!real) real = (SupSmooth)dlsym(RTLD_NEXT, "CGContextSetAllowsFontSmoothing");
    real(c, sup_smooth || allows);
    if (sup_smooth) CGContextSetShouldSmoothFonts(c, true);
}

uint64_t sup_fonts_set_smoothing(uint64_t dark) {
    sup_smooth = dark != 0;
    return 1;
}
