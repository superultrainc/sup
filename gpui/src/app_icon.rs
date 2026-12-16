//! Dynamic theme-matched Machined Titanium app icon:
//! color-grades the neutral Machined Titanium icon live to the active Rex theme (all 34 Dark & Light
//! themes) and applies it via `NSApplication.setApplicationIconImage` without mutating the signed
//! `.app` bundle on disk. Persists the user's toggle in `~/.cache/sup/match-icon-theme` (default: on).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{OnceLock, RwLock};

use gpui::Rgba;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ColorType, ImageEncoder, RgbaImage};

use crate::github::cache_dir;
use crate::theme::{Theme, current_theme};

pub const APP_ICON_PNG: &[u8] = include_bytes!("../assets/icons/machined-titanium.png");

fn base_icon_rgba() -> &'static RgbaImage {
    static BASE: OnceLock<RgbaImage> = OnceLock::new();
    BASE.get_or_init(|| {
        image::load_from_memory(APP_ICON_PNG)
            .expect("embedded machined-titanium.png must decode")
            .into_rgba8()
    })
}

fn match_theme_pref_path() -> PathBuf {
    cache_dir().join("match-icon-theme")
}

fn load_saved_match_theme() -> bool {
    if let Ok(env_val) = std::env::var("SUP_MATCH_ICON_THEME") {
        let v = env_val.trim().to_ascii_lowercase();
        return !matches!(v.as_str(), "0" | "false" | "off" | "no");
    }
    if let Ok(saved) = fs::read_to_string(match_theme_pref_path()) {
        let v = saved.trim().to_ascii_lowercase();
        if matches!(v.as_str(), "0" | "false" | "off" | "no") {
            return false;
        }
    }
    true
}

fn match_theme_flag() -> &'static AtomicBool {
    static FLAG: OnceLock<AtomicBool> = OnceLock::new();
    FLAG.get_or_init(|| AtomicBool::new(load_saved_match_theme()))
}

fn last_applied_key() -> &'static RwLock<String> {
    static LAST: OnceLock<RwLock<String>> = OnceLock::new();
    LAST.get_or_init(|| RwLock::new(String::new()))
}

pub fn match_theme_enabled() -> bool {
    match_theme_flag().load(Ordering::Relaxed)
}

pub fn set_match_theme(enabled: bool) {
    match_theme_flag().store(enabled, Ordering::Relaxed);
    if std::env::var_os("SUP_MATCH_ICON_THEME").is_none() {
        let path = match_theme_pref_path();
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(path, if enabled { "1" } else { "0" });
    }
    // Force reapply even if theme ID didn't change
    if let Ok(mut last) = last_applied_key().write() {
        last.clear();
    }
    sync_app_icon_to_theme(true);
}

/// Called once at app launch to apply the themed (or neutral Machined Titanium) Dock + bundle icon.
pub fn init_app_icon() {
    sync_app_icon_to_theme(true);
}

/// Updates the live macOS Dock icon to match the active Rex theme (or restores neutral Machined
/// Titanium when theme matching is turned off). When `sync_bundle` is `true` (on launch, theme
/// commit, or toggle — skipped during rapid Theme Picker arrow previews), also syncs the `.app`
/// bundle's Finder/Spotlight/Cmd+Tab icon via `NSWorkspace.setIcon` so third-party switchers
/// like Ultra stay 100% in sync with the Dock icon.
pub fn sync_app_icon_to_theme(sync_bundle: bool) {
    let enabled = match_theme_enabled();
    let theme = current_theme();
    let desired_key = if enabled {
        format!("theme:{}:{sync_bundle}", theme.id)
    } else {
        format!("neutral:{sync_bundle}")
    };

    if let Ok(last) = last_applied_key().read()
        && *last == desired_key
    {
        return;
    }

    if enabled {
        let png = render_themed_icon_png(&theme);
        apply_platform_icon_png(&png, true, sync_bundle);
    } else {
        apply_platform_icon_png(APP_ICON_PNG, false, sync_bundle);
    }

    if let Ok(mut last) = last_applied_key().write() {
        *last = desired_key;
    }
}

#[inline]
fn rgb_of(c: Rgba) -> [f32; 3] {
    [c.r, c.g, c.b]
}

#[inline]
fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

#[inline]
fn scale3(c: [f32; 3], k: f32) -> [f32; 3] {
    [
        (c[0] * k).clamp(0.0, 1.0),
        (c[1] * k).clamp(0.0, 1.0),
        (c[2] * k).clamp(0.0, 1.0),
    ]
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Color-grades the neutral Machined Titanium icon (`512x512`) into an anodized hardware icon
/// tuned for `theme` (deep anodized theme titanium for Dark themes; bead-blasted light theme
/// aluminum with sculpted dark ink hand for Light themes).
pub fn render_themed_icon_rgba(theme: &Theme) -> RgbaImage {
    let base = base_icon_rgba();
    let (w, h) = base.dimensions();
    let mut out = RgbaImage::new(w, h);

    let bg = rgb_of(theme.bg);
    let surface = rgb_of(theme.surface);
    let border = rgb_of(theme.border_strong);
    let accent = rgb_of(theme.accent);
    let text_sec = rgb_of(theme.text_secondary);
    let text_bright = rgb_of(theme.text_bright);
    let white = [1.0_f32, 1.0, 1.0];

    if theme.is_dark {
        // Native macOS 26/27 Liquid Glass anodized dark palette calibrated to Apple's Icon Composer
        // base render:
        //   0.00..0.08: soft diffused shadow cast by floating hand onto the glass plate
        //   0.08..0.16: calm dark anodized plate matching the app window's quiet `bg` → `surface`
        //   0.16..0.65: Apple's Liquid Glass top/bottom curved specular edge catchlight rim
        //   0.65..1.00: floating brushed-glass shaka hand with subtle theme warmth/coolness
        let shadow = scale3(bg, 0.42);
        let plate_dark = scale3(bg, 0.88);
        let plate_mid = lerp3(lerp3(bg, surface, 0.36), accent, 0.04);
        let rim_catchlight = lerp3(lerp3(text_sec, text_bright, 0.24), accent, 0.16);
        let hand_shadow = lerp3(lerp3(text_sec, text_bright, 0.18), accent, 0.06);
        let hand_mid = lerp3(lerp3(text_sec, text_bright, 0.56), accent, 0.05);
        let hand_spec = lerp3(text_bright, white, 0.22);

        for (src, dst) in base.pixels().zip(out.pixels_mut()) {
            let [r, g, b, a] = src.0;
            if a == 0 {
                *dst = image::Rgba([0, 0, 0, 0]);
                continue;
            }
            // Preserve macOS's soft native outer drop shadow around the Tahoe squircle untouched
            if a < 185 {
                *dst = *src;
                continue;
            }
            let lum = (0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32) / 255.0;

            let graded = if lum < 0.08 {
                lerp3(shadow, plate_dark, lum / 0.08)
            } else if lum < 0.16 {
                lerp3(plate_dark, plate_mid, (lum - 0.08) / 0.08)
            } else if lum < 0.64 {
                lerp3(plate_mid, rim_catchlight, (lum - 0.16) / 0.48)
            } else if lum < 0.82 {
                lerp3(rim_catchlight, hand_shadow, smoothstep(0.64, 0.82, lum))
            } else if lum < 0.94 {
                lerp3(hand_shadow, hand_mid, (lum - 0.82) / 0.12)
            } else {
                lerp3(hand_mid, hand_spec, (lum - 0.94) / 0.06)
            };

            let edge_mix = if a < 245 {
                (a as f32 - 185.0) / 60.0
            } else {
                1.0
            };
            let orig = [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0];
            let final_rgb = lerp3(orig, graded, edge_mix);
            *dst = image::Rgba([
                to_u8(final_rgb[0]),
                to_u8(final_rgb[1]),
                to_u8(final_rgb[2]),
                a,
            ]);
        }
    } else {
        // Native macOS 26/27 Liquid Glass light palette calibrated to Apple's Icon Composer base:
        //   0.00..0.08: soft diffused shadow under the sculpted dark hand
        //   0.08..0.16: calm light anodized plate matching the app's light `bg` → `surface`
        //   0.16..0.65: crisp luminous Liquid Glass edge catchlight rim
        //   0.65..1.00: sculpted dark theme-ink shaka hand with subtle specular top edge
        let plate_shadow = lerp3(bg, border, 0.36);
        let plate_base = lerp3(bg, border, 0.14);
        let plate_light = lerp3(bg, surface, 0.62);
        let rim_catchlight = lerp3(white, accent, 0.06);
        let hand_deep = lerp3(text_bright, accent, 0.10);
        let hand_mid = lerp3(text_sec, accent, 0.15);
        let hand_spec = lerp3(text_sec, border, 0.30);

        for (src, dst) in base.pixels().zip(out.pixels_mut()) {
            let [r, g, b, a] = src.0;
            if a == 0 {
                *dst = image::Rgba([0, 0, 0, 0]);
                continue;
            }
            if a < 185 {
                *dst = *src;
                continue;
            }
            let lum = (0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32) / 255.0;

            let graded = if lum < 0.08 {
                lerp3(plate_shadow, plate_base, lum / 0.08)
            } else if lum < 0.16 {
                lerp3(plate_base, plate_light, (lum - 0.08) / 0.08)
            } else if lum < 0.64 {
                lerp3(plate_light, rim_catchlight, (lum - 0.16) / 0.48)
            } else if lum < 0.82 {
                lerp3(rim_catchlight, hand_deep, smoothstep(0.64, 0.82, lum))
            } else if lum < 0.94 {
                lerp3(hand_deep, hand_mid, (lum - 0.82) / 0.12)
            } else {
                lerp3(hand_mid, hand_spec, (lum - 0.94) / 0.06)
            };

            let edge_mix = if a < 245 {
                (a as f32 - 185.0) / 60.0
            } else {
                1.0
            };
            let orig = [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0];
            let final_rgb = lerp3(orig, graded, edge_mix);
            *dst = image::Rgba([
                to_u8(final_rgb[0]),
                to_u8(final_rgb[1]),
                to_u8(final_rgb[2]),
                a,
            ]);
        }
    }

    out
}

pub fn render_themed_icon_png(theme: &Theme) -> Vec<u8> {
    let img = render_themed_icon_rgba(theme);
    let (w, h) = img.dimensions();
    let mut buf = Vec::with_capacity((w * h) as usize);
    let encoder = PngEncoder::new_with_quality(&mut buf, CompressionType::Fast, FilterType::NoFilter);
    if encoder
        .write_image(img.as_raw(), w, h, ColorType::Rgba8.into())
        .is_ok()
    {
        buf
    } else {
        APP_ICON_PNG.to_vec()
    }
}

#[cfg(target_os = "macos")]
fn apply_platform_icon_png(png_bytes: &[u8], themed: bool, sync_bundle: bool) {
    use objc2::AnyThread;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSImage, NSWorkspace, NSWorkspaceIconCreationOptions};
    use objc2_foundation::{NSBundle, NSData};

    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    let bundle_path = NSBundle::mainBundle().bundlePath();
    let in_bundle = bundle_path.to_string().ends_with(".app");

    // When theme matching is disabled inside an `.app` bundle, clear both the runtime Dock
    // override and any custom bundle `Icon\r` so macOS renders neutral Machined Titanium.
    if !themed && in_bundle {
        unsafe {
            app.setApplicationIconImage(None);
        }
        app.dockTile().display();
        if sync_bundle {
            let ws = NSWorkspace::sharedWorkspace();
            ws.setIcon_forFile_options(
                None,
                &bundle_path,
                NSWorkspaceIconCreationOptions::empty(),
            );
            ws.noteFileSystemChanged_(&bundle_path);
        }
        return;
    }

    let data = NSData::with_bytes(png_bytes);
    if let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) {
        unsafe {
            app.setApplicationIconImage(Some(&image));
        }
        app.dockTile().display();

        // Sync the `.app` bundle's Finder/Spotlight icon on launch & theme commit so Cmd+Tab
        // switchers like Ultra (which read `NSWorkspace.iconForFile:` / watch `Icon\r`) show
        // the exact same themed icon as the Dock.
        if sync_bundle && in_bundle {
            let ws = NSWorkspace::sharedWorkspace();
            ws.setIcon_forFile_options(
                Some(&image),
                &bundle_path,
                NSWorkspaceIconCreationOptions::empty(),
            );
            ws.noteFileSystemChanged_(&bundle_path);
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn apply_platform_icon_png(_png_bytes: &[u8], _themed: bool, _sync_bundle: bool) {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::REX_THEMES;

    #[test]
    fn machined_titanium_icon_png_is_valid() {
        assert!(APP_ICON_PNG.starts_with(b"\x89PNG\r\n\x1a\n"));
    }

    #[test]
    fn themed_icon_renders_for_dark_and_light_rex_themes() {
        let moss = REX_THEMES.iter().find(|s| s.id == "moss-cathedral").unwrap();
        let light = REX_THEMES.iter().find(|s| s.id == "merino-light").unwrap();

        let dark_png = render_themed_icon_png(&Theme::from_spec(moss));
        let light_png = render_themed_icon_png(&Theme::from_spec(light));
        assert!(dark_png.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert!(light_png.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert_ne!(dark_png, light_png);

        // Optional visual inspection contact sheet when SUP_RENDER_ICON_GRID is set
        if let Ok(out_path) = std::env::var("SUP_RENDER_ICON_GRID") {
            let sample_ids = [
                "moss-cathedral",
                "cobalt-foundry",
                "oxblood-library",
                "petrol-lagoon",
                "velvet-dusk",
                "saffron-nightfall",
                "merino-light",
                "glacier-mint",
            ];
            let cell = 256u32;
            let pad = 24u32;
            let cols = 4u32;
            let rows = 2u32;
            let mut sheet = RgbaImage::from_pixel(
                cols * cell + (cols + 1) * pad,
                rows * cell + (rows + 1) * pad,
                image::Rgba([24, 24, 28, 255]),
            );
            for (idx, id) in sample_ids.iter().enumerate() {
                let spec = REX_THEMES.iter().find(|s| s.id == *id).unwrap();
                let rendered = render_themed_icon_rgba(&Theme::from_spec(spec));
                let resized = image::imageops::resize(
                    &rendered,
                    cell,
                    cell,
                    image::imageops::FilterType::Lanczos3,
                );
                let cx = (idx as u32 % cols) * (cell + pad) + pad;
                let cy = (idx as u32 / cols) * (cell + pad) + pad;
                image::imageops::overlay(&mut sheet, &resized, cx as i64, cy as i64);
            }
            sheet.save(&out_path).unwrap();
        }
    }
}
