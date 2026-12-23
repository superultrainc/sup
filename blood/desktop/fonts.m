// Installed font families for the font picker, newline separated.
#import <CoreText/CoreText.h>
#import <Foundation/Foundation.h>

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
