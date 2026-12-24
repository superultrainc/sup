//! Native macOS application menu bar, Dock menu, standard About panel,
//! Hide / Hide Others / Show All, Window management, and Dock reopen lifecycle.

use std::cell::RefCell;

use gpui::{
    App, AsyncApp, Bounds, KeyBinding, Menu, MenuItem, OsAction, SystemMenuType, TitlebarOptions,
    WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowOptions, actions, point,
    prelude::*, px, size,
};

use crate::theme::{MaterialKind, current_material, current_theme};
use crate::ui::{LaunchConfig, SupApp};
use crate::url_handler::GithubLink;

actions!(
    sup,
    [
        About,
        CheckForUpdates,
        Hide,
        HideOthers,
        ShowAll,
        Quit,
        NewWindow,
        CloseWindow,
        MinimizeWindow,
        ZoomWindow,
        ToggleFullScreen,
        BringAllToFront,
        RefreshPrs,
        OpenCommandPalette,
        OpenThemePicker,
        OpenFontPicker,
        OpenBrowserExtension,
        SendFeedback,
        StarSupRepo,
        FocusSearch,
        TogglePreview,
        FilterAll,
        FilterMine,
        FilterReviews,
        ToggleShortcuts,
        Undo,
        Redo,
        Cut,
        Copy,
        Paste,
        SelectAll,
    ]
);

pub fn window_background_for_current_material(interactive: bool) -> WindowBackgroundAppearance {
    if (interactive || std::env::var_os("SUP_MATERIAL").is_some()) && current_material().is_glass()
    {
        // Use Transparent so GPUI configures a transparent Metal layer & non-opaque NSWindow
        // WITHOUT installing GPUI's BlurredView (which strips macOS colorSaturate & CAChameleonLayer).
        // We install a genuine macOS NSGlassEffectView / NSVisualEffectView directly below GPUIView.
        WindowBackgroundAppearance::Transparent
    } else {
        WindowBackgroundAppearance::Opaque
    }
}

pub fn main_window_options(interactive: bool, cx: &mut App) -> WindowOptions {
    let (w, h) = if !interactive {
        let w = std::env::var("SUP_WINDOW_W")
            .ok()
            .and_then(|s| s.parse::<f32>().ok())
            .unwrap_or(1360.0);
        let h = std::env::var("SUP_WINDOW_H")
            .ok()
            .and_then(|s| s.parse::<f32>().ok())
            .unwrap_or(860.0);
        (w, h)
    } else {
        (1360.0, 860.0)
    };
    let bounds = Bounds::centered(None, size(px(w), px(h)), cx);
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        focus: interactive,
        // Claim titlebar hit-testing so AppKit never hijacks clicks/drags on top-bar controls
        // (segmented picker, search pill, merge/back/GitHub buttons) or adds macOS 27 click delay.
        // Empty titlebar regions drive native dragging via `Window::start_window_move()`.
        app_owns_titlebar_drag: true,
        window_background: window_background_for_current_material(interactive),
        titlebar: Some(TitlebarOptions {
            title: None,
            appears_transparent: true,
            // macOS 26/27 traffic lights are 14pt tall: y=18.0 centers them dead-on at y=25.0pt (50pt titlebar midline)
            traffic_light_position: Some(point(px(16.0), px(18.0))),
        }),
        ..Default::default()
    }
}

/// Native `NSGlassEffectView` on child panes adds macOS's milky light-gray frosted wash over
/// dark themes (desaturating deep themes like Moss Cathedral from `[19, 26, 20]` to `[32, 38, 35]`).
/// Instead we mount macOS's native `NSVisualEffectView` (`Sidebar` material) on the window shell
/// and render our pixel-matched 3-layer curve-hugging Liquid Glass squircle panes directly over it.
pub fn has_native_pane_glass() -> bool {
    false
}

#[cfg(target_os = "macos")]
const BACKDROP_ID: &str = "sup-material-backdrop";
#[cfg(target_os = "macos")]
const SHELL_TINT_ID: &str = "sup-shell-tint";
#[cfg(target_os = "macos")]
const PANE_HOST_IDS: [&str; 2] = ["sup-pane-host-0", "sup-pane-host-1"];
#[cfg(target_os = "macos")]
const PANE_CLIP_IDS: [&str; 2] = ["sup-pane-clip-0", "sup-pane-clip-1"];
#[cfg(target_os = "macos")]
const PANE_GLASS_IDS: [&str; 2] = ["sup-pane-glass-0", "sup-pane-glass-1"];
#[cfg(target_os = "macos")]
const PANE_BODY_IDS: [&str; 2] = ["sup-pane-body-0", "sup-pane-body-1"];

#[cfg(target_os = "macos")]
fn find_subview_by_id(
    parent: &objc2_app_kit::NSView,
    id: &str,
) -> Option<objc2::rc::Retained<objc2_app_kit::NSView>> {
    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2_foundation::NSString;

    parent.subviews().iter().find(|v| {
        let cur: Option<Retained<NSString>> = unsafe { msg_send![v, identifier] };
        cur.is_some_and(|s| s.to_string() == id)
    })
}

#[cfg(target_os = "macos")]
fn set_layer_bg(view: &objc2_app_kit::NSView, c: gpui::Rgba) {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    use objc2_app_kit::NSColor;

    let ns =
        NSColor::colorWithSRGBRed_green_blue_alpha(c.r as f64, c.g as f64, c.b as f64, c.a as f64);
    view.setWantsLayer(true);
    unsafe {
        let cg: *mut AnyObject = msg_send![&*ns, CGColor];
        let layer: *mut AnyObject = msg_send![view, layer];
        if !layer.is_null() {
            let _: () = msg_send![layer, setBackgroundColor: cg];
        }
    }
}

#[cfg(target_os = "macos")]
fn configure_pane_host_shadow(host: &objc2_app_kit::NSView, is_dark: bool) {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    use objc2_app_kit::NSColor;
    use objc2_foundation::NSSize;

    host.setWantsLayer(true);
    let black = NSColor::colorWithSRGBRed_green_blue_alpha(0.0, 0.0, 0.0, 1.0);
    let opacity: f32 = if is_dark { 0.22 } else { 0.06 };
    let radius: f64 = if is_dark { 4.5 } else { 5.0 };
    // Negative Y in non-flipped AppKit CALayer casts strictly downward (zero upward shadow halo).
    let offset = NSSize::new(0.0, -2.0);
    unsafe {
        let cg_black: *mut AnyObject = msg_send![&*black, CGColor];
        let layer: *mut AnyObject = msg_send![host, layer];
        if !layer.is_null() {
            let _: () = msg_send![layer, setMasksToBounds: false];
            let _: () = msg_send![layer, setShadowColor: cg_black];
            let _: () = msg_send![layer, setShadowOpacity: opacity];
            let _: () = msg_send![layer, setShadowRadius: radius];
            let _: () = msg_send![layer, setShadowOffset: offset];
        }
    }
}

#[cfg(target_os = "macos")]
fn configure_continuous_clip(clip: &objc2_app_kit::NSView, radius: f64) {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    use objc2_foundation::NSString;

    clip.setWantsLayer(true);
    let curve = NSString::from_str("continuous");
    unsafe {
        let layer: *mut AnyObject = msg_send![clip, layer];
        if !layer.is_null() {
            let _: () = msg_send![layer, setMasksToBounds: true];
            let _: () = msg_send![layer, setCornerRadius: radius];
            let _: () = msg_send![layer, setCornerCurve: &*curve];
        }
    }
}

/// Configures GPUI's `CAMetalLayer` to double-buffered (`maximumDrawableCount = 2`),
/// cutting full-window Retina IOSurface VRAM by 33% (e.g. −59 MB on a 5K Studio Display)
/// while keeping input-to-photon latency lower.
#[cfg(target_os = "macos")]
fn tune_metal_layer_drawables(content_view: &objc2_app_kit::NSView) {
    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2_foundation::NSArray;

    let Some(metal_cls) = AnyClass::get(c"CAMetalLayer") else {
        return;
    };
    unsafe {
        for subview in content_view.subviews().iter() {
            if !subview
                .class()
                .name()
                .to_string_lossy()
                .contains("GPUIView")
            {
                continue;
            }
            let layer: Option<Retained<AnyObject>> = msg_send![&*subview, layer];
            if let Some(layer) = layer {
                let is_metal: bool = msg_send![&*layer, isKindOfClass: metal_cls];
                if is_metal {
                    let cur: usize = msg_send![&*layer, maximumDrawableCount];
                    if cur > 2 {
                        let _: () = msg_send![&*layer, setMaximumDrawableCount: 2usize];
                    }
                }
                let sublayers: Option<Retained<NSArray<AnyObject>>> = msg_send![&*layer, sublayers];
                if let Some(subs) = sublayers {
                    for sub in subs.iter() {
                        let is_m: bool = msg_send![&*sub, isKindOfClass: metal_cls];
                        if is_m {
                            let cur: usize = msg_send![&*sub, maximumDrawableCount];
                            if cur > 2 {
                                let _: () = msg_send![&*sub, setMaximumDrawableCount: 2usize];
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn sync_window_material_views(win: &objc2_app_kit::NSWindow, mtm: objc2::MainThreadMarker) {
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2::{MainThreadOnly, msg_send};
    use objc2_app_kit::{
        NSAutoresizingMaskOptions, NSColor, NSView, NSVisualEffectBlendingMode,
        NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView, NSWindowOrderingMode,
    };
    use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};

    let Some(content_view) = win.contentView() else {
        return;
    };
    let subviews = content_view.subviews();
    let is_gpui_window = subviews
        .iter()
        .any(|v| v.class().name().to_string_lossy().contains("GPUIView"));
    if !is_gpui_window {
        return;
    }
    tune_metal_layer_drawables(&content_view);

    let mat = current_material();
    let theme = current_theme();
    let glass_cls = AnyClass::get(c"NSGlassEffectView");
    let use_native_pane = has_native_pane_glass() && glass_cls.is_some();

    let remove_id = |id: &str| {
        if let Some(v) = find_subview_by_id(&content_view, id) {
            v.removeFromSuperview();
        }
    };

    // Clean up any legacy unhosted glass views from earlier builds.
    for id in PANE_GLASS_IDS {
        remove_id(id);
    }

    if !mat.is_glass() {
        remove_id(BACKDROP_ID);
        remove_id(SHELL_TINT_ID);
        for id in PANE_HOST_IDS {
            remove_id(id);
        }
        return;
    }

    let bounds = content_view.bounds();
    let mask =
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable;
    // Sidebar material gives deep, even behind-window vibrancy without HUDWindow's bright sky bleed.
    let vfx_material = NSVisualEffectMaterial::Sidebar;

    let vfx_state = if crate::theme::is_screenshot_mode() {
        NSVisualEffectState::Active
    } else {
        // Lets WindowServer pause live behind-window blur compositing while Sup is unfocused.
        NSVisualEffectState::FollowsWindowActiveState
    };

    // 1. Bottom-most behind-window blur backdrop (frosted outer window shell).
    let backdrop = if let Some(existing) = find_subview_by_id(&content_view, BACKDROP_ID) {
        let is_vfx = existing
            .class()
            .name()
            .to_string_lossy()
            .contains("NSVisualEffectView");
        if is_vfx {
            unsafe {
                let _: () = msg_send![&*existing, setMaterial: vfx_material];
                let _: () = msg_send![&*existing, setBlendingMode: NSVisualEffectBlendingMode::BehindWindow];
                let _: () = msg_send![&*existing, setState: vfx_state];
            }
            existing
        } else {
            existing.removeFromSuperview();
            let vfx = NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(mtm), bounds);
            vfx.setAutoresizingMask(mask);
            vfx.setMaterial(vfx_material);
            vfx.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
            vfx.setState(vfx_state);
            let tag = NSString::from_str(BACKDROP_ID);
            unsafe {
                let _: () = msg_send![&*vfx, setIdentifier: &*tag];
            }
            content_view.addSubview_positioned_relativeTo(&vfx, NSWindowOrderingMode::Below, None);
            vfx.into_super()
        }
    } else {
        let vfx = NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(mtm), bounds);
        vfx.setAutoresizingMask(mask);
        vfx.setMaterial(vfx_material);
        vfx.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
        vfx.setState(vfx_state);
        let tag = NSString::from_str(BACKDROP_ID);
        unsafe {
            let _: () = msg_send![&*vfx, setIdentifier: &*tag];
        }
        content_view.addSubview_positioned_relativeTo(&vfx, NSWindowOrderingMode::Below, None);
        vfx.into_super()
    };

    if !use_native_pane {
        remove_id(SHELL_TINT_ID);
        for id in PANE_HOST_IDS {
            remove_id(id);
        }
        return;
    }

    // 2. Translucent theme wash for the outer window shell — positioned ABOVE backdrop
    // and BELOW the floating NSGlassEffectView panes so it never dulls the glass panes' bevels.
    let shell_tint = if let Some(existing) = find_subview_by_id(&content_view, SHELL_TINT_ID) {
        existing
    } else {
        let view = NSView::initWithFrame(NSView::alloc(mtm), bounds);
        view.setAutoresizingMask(mask);
        let tag = NSString::from_str(SHELL_TINT_ID);
        unsafe {
            let _: () = msg_send![&*view, setIdentifier: &*tag];
        }
        content_view.addSubview_positioned_relativeTo(
            &view,
            NSWindowOrderingMode::Above,
            Some(&backdrop),
        );
        view
    };
    set_layer_bg(&shell_tint, theme.shell_wash_color());

    // 3. Genuine macOS NSGlassEffectView floating panes inside continuous-squircle clip hosts:
    //    - `sup-pane-host-i`: casts only a subtle downward grounding shadow (zero upward halo)
    //    - `sup-pane-clip-i`: clips NSGlassEffectView's oversized default halo shadow cleanly at 20pt
    //    - `sup-pane-glass-i`: NSGlassEffectView with full-alpha theme tintColor + theme-tinted
    //      `contentView` so the pane blends the active theme while preserving 100%
    //      of Apple's Liquid Glass specular rim, dark groove, and corner refraction.
    let glass_style: isize = match mat.kind {
        MaterialKind::LiquidGlassClear => 1,
        _ => 0,
    };
    let pane_c = theme.pane_tint_color();
    let pane_tint = NSColor::colorWithSRGBRed_green_blue_alpha(
        pane_c.r as f64,
        pane_c.g as f64,
        pane_c.b as f64,
        pane_c.a as f64,
    );
    let body_c = theme.pane_interior_tint();

    let mut anchor = shell_tint;
    if let Some(cls) = glass_cls {
        for idx in 0..PANE_HOST_IDS.len() {
            let host = if let Some(existing) = find_subview_by_id(&content_view, PANE_HOST_IDS[idx])
            {
                existing
            } else {
                let zero = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(0.0, 0.0));
                let host = NSView::initWithFrame(NSView::alloc(mtm), zero);
                let host_tag = NSString::from_str(PANE_HOST_IDS[idx]);
                unsafe {
                    let _: () = msg_send![&*host, setIdentifier: &*host_tag];
                }
                host.setHidden(true);

                let clip = NSView::initWithFrame(NSView::alloc(mtm), zero);
                clip.setAutoresizingMask(mask);
                let clip_tag = NSString::from_str(PANE_CLIP_IDS[idx]);
                unsafe {
                    let _: () = msg_send![&*clip, setIdentifier: &*clip_tag];
                }
                configure_continuous_clip(&clip, 20.0);

                let glass_opt: Option<Retained<NSView>> = unsafe {
                    let raw: *mut AnyObject = msg_send![cls, alloc];
                    let raw: *mut AnyObject = msg_send![raw, initWithFrame: zero];
                    if raw.is_null() {
                        None
                    } else {
                        Some(Retained::from_raw(raw.cast::<NSView>()).unwrap())
                    }
                };
                let Some(glass) = glass_opt else {
                    continue;
                };
                glass.setAutoresizingMask(mask);
                let glass_tag = NSString::from_str(PANE_GLASS_IDS[idx]);
                unsafe {
                    let _: () = msg_send![&*glass, setIdentifier: &*glass_tag];
                }

                // Embed theme-tinted contentView inside NSGlassEffectView per Apple's NSGlassEffectView.h
                let body = NSView::initWithFrame(NSView::alloc(mtm), zero);
                body.setAutoresizingMask(mask);
                let body_tag = NSString::from_str(PANE_BODY_IDS[idx]);
                unsafe {
                    let _: () = msg_send![&*body, setIdentifier: &*body_tag];
                    let _: () = msg_send![&*glass, setContentView: &*body];
                }

                clip.addSubview(&glass);
                host.addSubview(&clip);
                content_view.addSubview_positioned_relativeTo(
                    &host,
                    NSWindowOrderingMode::Above,
                    Some(&anchor),
                );
                host
            };

            configure_pane_host_shadow(&host, theme.is_dark);
            if let Some(clip) = find_subview_by_id(&host, PANE_CLIP_IDS[idx])
                && let Some(glass) = find_subview_by_id(&clip, PANE_GLASS_IDS[idx])
            {
                unsafe {
                    let _: () = msg_send![&*glass, setStyle: glass_style];
                    let _: () = msg_send![&*glass, setTintColor: &*pane_tint];
                    let body: Option<Retained<NSView>> = msg_send![&*glass, contentView];
                    if let Some(body) = body {
                        set_layer_bg(&body, body_c);
                    }
                }
            }
            anchor = host;
        }
    }
}

#[cfg(target_os = "macos")]
#[derive(Copy, Clone, PartialEq, Eq)]
struct PaneGlassSnap {
    win_ptr: usize,
    active_count: usize,
    x_q: i32,
    y_q: i32,
    w_q: i32,
    h_q: i32,
    r_q: i32,
    a_q: i32,
    hidden: bool,
    generation: u64,
}

#[cfg(target_os = "macos")]
thread_local! {
    static PANE_GLASS_GEN: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static PANE_GLASS_SNAP: std::cell::RefCell<[Option<PaneGlassSnap>; 2]> =
        const { std::cell::RefCell::new([None, None]) };
}

#[cfg(target_os = "macos")]
fn invalidate_pane_glass_cache() {
    PANE_GLASS_GEN.with(|g| g.set(g.get().wrapping_add(1)));
    PANE_GLASS_SNAP.with(|s| *s.borrow_mut() = [None, None]);
}

/// Installs or updates the genuine native macOS material views (`NSVisualEffectView` outer shell +
/// `NSGlassEffectView` floating panes on macOS 26+) directly behind GPUI's transparent `GPUIView`.
#[cfg(target_os = "macos")]
pub fn sync_native_window_materials() {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;

    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    invalidate_pane_glass_cache();
    let app = NSApplication::sharedApplication(mtm);
    for win in app.windows().iter() {
        sync_window_material_views(&win, mtm);
    }
}

#[cfg(not(target_os = "macos"))]
pub fn sync_native_window_materials() {}

/// Synchronizes a floating `NSGlassEffectView` pane (`slot` 0 = primary/left, 1 = preview/right)
/// to the exact logical `bounds` of its GPUI card at 120Hz with zero CoreAnimation lag.
#[cfg(target_os = "macos")]
pub fn update_native_pane_glass(
    window: &gpui::Window,
    slot: usize,
    active_count: usize,
    bounds: Bounds<gpui::Pixels>,
    radius: f32,
    opacity: f32,
) {
    use objc2::runtime::AnyClass;
    use objc2::{MainThreadMarker, msg_send};
    use objc2_app_kit::NSView;
    use objc2_foundation::{NSPoint, NSRect, NSSize};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    if slot >= PANE_HOST_IDS.len() || !has_native_pane_glass() {
        return;
    }
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let Ok(wh) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::AppKit(appkit) = wh.as_raw() else {
        return;
    };
    let gpui_view: &NSView = unsafe { &*(appkit.ns_view.as_ptr() as *const NSView) };
    let Some(win) = gpui_view.window() else {
        return;
    };
    let Some(content_view) = win.contentView() else {
        return;
    };

    // Lazily ensure native material subviews exist even on Frame 0 before async startup completes.
    if find_subview_by_id(&content_view, PANE_HOST_IDS[slot]).is_none() {
        sync_window_material_views(&win, mtm);
    }

    let Some(host) = find_subview_by_id(&content_view, PANE_HOST_IDS[slot]) else {
        return;
    };

    let cb = content_view.bounds();
    let bx = bounds.origin.x.as_f32() as f64;
    let by = bounds.origin.y.as_f32() as f64;
    let bw = bounds.size.width.as_f32().max(0.0) as f64;
    let bh = bounds.size.height.as_f32().max(0.0) as f64;
    let ns_y = if content_view.isFlipped() {
        by
    } else {
        cb.size.height - (by + bh)
    };
    let rect = NSRect::new(NSPoint::new(bx, ns_y), NSSize::new(bw, bh));
    let local = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(bw, bh));
    let alpha = opacity.clamp(0.0, 1.0) as f64;
    let hidden = alpha <= 0.005 || bw < 2.0 || bh < 2.0;

    // Skip redundant CoreAnimation / WindowServer IPC on resting, hover, or scroll frames
    // where pane geometry, corner radius, and opacity have not changed.
    let snap = PaneGlassSnap {
        win_ptr: (&*win as *const objc2_app_kit::NSWindow) as usize,
        active_count,
        x_q: (bx * 4.0).round() as i32,
        y_q: (ns_y * 4.0).round() as i32,
        w_q: (bw * 4.0).round() as i32,
        h_q: (bh * 4.0).round() as i32,
        r_q: (radius * 16.0).round() as i32,
        a_q: (alpha * 1000.0).round() as i32,
        hidden,
        generation: PANE_GLASS_GEN.with(|g| g.get()),
    };
    let unchanged = PANE_GLASS_SNAP.with(|s| {
        let mut slots = s.borrow_mut();
        if slots[slot] == Some(snap) {
            true
        } else {
            slots[slot] = Some(snap);
            if active_count <= 1 && slot == 0 {
                slots[1] = None;
            }
            false
        }
    });
    if unchanged {
        return;
    }

    let cat_cls = AnyClass::get(c"CATransaction");
    unsafe {
        if let Some(cat) = cat_cls {
            let _: () = msg_send![cat, begin];
            let _: () = msg_send![cat, setDisableActions: true];
        }
        host.setHidden(hidden);
        if !hidden {
            host.setFrame(rect);
            host.setAlphaValue(alpha);
            if let Some(clip) = find_subview_by_id(&host, PANE_CLIP_IDS[slot]) {
                clip.setFrame(local);
                configure_continuous_clip(&clip, radius as f64);
                if let Some(glass) = find_subview_by_id(&clip, PANE_GLASS_IDS[slot]) {
                    glass.setFrame(local);
                    let _: () = msg_send![&*glass, setCornerRadius: radius as f64];
                }
            }
        }
        if active_count <= 1
            && slot == 0
            && let Some(other) = find_subview_by_id(&content_view, PANE_HOST_IDS[1])
        {
            other.setHidden(true);
        }
        if let Some(cat) = cat_cls {
            let _: () = msg_send![cat, commit];
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub fn update_native_pane_glass(
    _window: &gpui::Window,
    _slot: usize,
    _active_count: usize,
    _bounds: Bounds<gpui::Pixels>,
    _radius: f32,
    _opacity: f32,
) {
}

/// Syncs macOS NSApplication appearance (DarkAqua / Aqua) to match the active theme
/// so behind-window vibrancy, traffic lights, menus, and About panel harmonize with the theme.
#[cfg(target_os = "macos")]
pub fn sync_macos_appearance(is_dark: bool) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{
        NSAppearance, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplication,
    };

    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let name = unsafe {
        if is_dark {
            NSAppearanceNameDarkAqua
        } else {
            NSAppearanceNameAqua
        }
    };
    if let Some(appearance) = NSAppearance::appearanceNamed(name) {
        let app = NSApplication::sharedApplication(mtm);
        app.setAppearance(Some(&appearance));
    }
}

#[cfg(not(target_os = "macos"))]
pub fn sync_macos_appearance(_is_dark: bool) {}

/// Updates all open windows' macOS background material live (Liquid Glass / Frosted / Opaque).
pub fn apply_material_to_windows(cx: &mut App) {
    let bg = window_background_for_current_material(true);
    for win in cx.windows() {
        let _ = win.update(cx, |_, window, _| {
            window.set_background_appearance(bg);
            window.refresh();
        });
    }
    sync_native_window_materials();
}

struct UrlDispatcher {
    async_cx: AsyncApp,
    default_cfg: LaunchConfig,
    primary_window: Option<WindowHandle<SupApp>>,
}

thread_local! {
    static URL_DISPATCHER: RefCell<Option<UrlDispatcher>> = const { RefCell::new(None) };
}

pub fn register_url_dispatcher(async_cx: AsyncApp, default_cfg: LaunchConfig) {
    URL_DISPATCHER.with(|cell| {
        *cell.borrow_mut() = Some(UrlDispatcher {
            async_cx,
            default_cfg,
            primary_window: None,
        });
    });
}

pub fn set_primary_window(handle: WindowHandle<SupApp>) {
    URL_DISPATCHER.with(|cell| {
        if let Some(disp) = cell.borrow_mut().as_mut() {
            disp.primary_window = Some(handle);
        }
    });
}

/// Delivers GitHub PR links into an already-running Sup instance, bringing Sup to front.
/// Returns `false` if Sup hasn't finished launching yet (caller should queue them as cold-launch links).
pub fn dispatch_open_github_links(links: Vec<GithubLink>) -> bool {
    if links.is_empty() {
        return true;
    }
    let snapshot = URL_DISPATCHER.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|d| (d.async_cx.clone(), d.default_cfg.clone(), d.primary_window))
    });
    let Some((async_cx, default_cfg, primary_window)) = snapshot else {
        return false;
    };

    async_cx.update(move |cx| {
        cx.activate(true);
        if let Some(handle) = primary_window {
            let links_clone = links.clone();
            let res = handle.update(cx, |app, window, cx| {
                for link in links_clone {
                    app.open_github_link(link, cx);
                }
                window.activate_window();
            });
            if res.is_ok() {
                return;
            }
        }
        // Window was closed while Sup stayed running — open a fresh window straight onto the PR.
        let mut cfg = default_cfg;
        if let Some(last) = links.into_iter().last() {
            match last {
                GithubLink::Pr { pr, tab } => {
                    cfg.start_pr = Some(pr);
                    cfg.initial_tab = tab;
                }
                GithubLink::PrList { repo_filter } => {
                    cfg.start_pr = None;
                    if let Some(repo) = repo_filter {
                        cfg.initial_filter = Some(format!("#{repo}"));
                    }
                }
            }
        }
        open_main_window(cfg, true, cx);
    });
    true
}

pub fn open_main_window(cfg: LaunchConfig, interactive: bool, cx: &mut App) {
    let options = main_window_options(interactive, cx);
    if interactive {
        cx.activate(true);
    }
    let task = cx.open_window(options, move |window, cx| {
        cx.new(|cx| SupApp::new(cfg, window, cx))
    });
    if interactive {
        cx.spawn(async move |_| {
            if let Ok(handle) = task.await {
                set_primary_window(handle);
                sync_native_window_materials();
            }
        })
        .detach();
    }
}

#[cfg(target_os = "macos")]
pub fn show_standard_about_panel() {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;

    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    app.orderFrontStandardAboutPanel(None);
}

#[cfg(not(target_os = "macos"))]
pub fn show_standard_about_panel() {}

#[cfg(target_os = "macos")]
pub fn arrange_windows_in_front() {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;

    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    app.arrangeInFront(None);
}

#[cfg(not(target_os = "macos"))]
pub fn arrange_windows_in_front() {}

/// Fires a crisp native Force Touch trackpad tap on macOS (`NSHapticFeedbackPatternLevelChange`).
#[cfg(target_os = "macos")]
pub fn perform_star_haptic() {
    use objc2::runtime::AnyObject;
    use objc2::{MainThreadMarker, class, msg_send};

    if MainThreadMarker::new().is_none() {
        return;
    }
    unsafe {
        let performer: *mut AnyObject =
            msg_send![class!(NSHapticFeedbackManager), defaultPerformer];
        if !performer.is_null() {
            // NSHapticFeedbackPatternLevelChange = 2, NSHapticFeedbackPerformanceTimeNow = 1
            let _: () = msg_send![
                performer,
                performFeedbackPattern: 2_isize,
                performanceTime: 1_usize
            ];
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub fn perform_star_haptic() {}

/// Called by macOS when clicking the Dock icon or re-launching Sup.app while already running.
pub fn handle_reopen(default_cfg: LaunchConfig, cx: &mut App) {
    cx.activate(true);
    if let Some(win) = cx.windows().first().copied() {
        let _ = win.update(cx, |_, window, _| window.activate_window());
    } else {
        open_main_window(default_cfg, true, cx);
    }
}

/// The Edit menu's keys, apart so a test can type them.
pub fn bind_edit_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-z", Undo, None),
        KeyBinding::new("cmd-shift-z", Redo, None),
        KeyBinding::new("cmd-x", Cut, None),
        KeyBinding::new("cmd-c", Copy, None),
        KeyBinding::new("cmd-v", Paste, None),
        KeyBinding::new("cmd-a", SelectAll, None),
    ]);
}

/// Registers native macOS menus, keybindings, Dock menu, and app-level lifecycle actions.
pub fn setup_native_app(default_cfg: LaunchConfig, cx: &mut App) {
    sync_macos_appearance(current_theme().is_dark);
    cx.bind_keys([
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("cmd-alt-h", HideOthers, None),
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-n", NewWindow, None),
        KeyBinding::new("cmd-w", CloseWindow, None),
        KeyBinding::new("cmd-m", MinimizeWindow, None),
        KeyBinding::new("ctrl-cmd-f", ToggleFullScreen, None),
        KeyBinding::new("cmd-r", RefreshPrs, None),
        KeyBinding::new("cmd-k", OpenCommandPalette, None),
        KeyBinding::new("cmd-,", OpenThemePicker, None),
        KeyBinding::new("cmd-f", FocusSearch, None),
    ]);
    bind_edit_keys(cx);

    cx.on_action(|_: &About, cx| {
        cx.activate(true);
        show_standard_about_panel();
    });
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &BringAllToFront, cx| {
        cx.activate(true);
        arrange_windows_in_front();
        if let Some(win) = cx.windows().first().copied() {
            let _ = win.update(cx, |_, window, _| window.activate_window());
        }
    });

    let reopen_cfg = default_cfg;
    cx.on_action(move |_: &NewWindow, cx| {
        open_main_window(reopen_cfg.clone(), true, cx);
    });

    cx.set_menus(vec![
        Menu {
            name: "Sup".into(),
            disabled: false,
            items: vec![
                MenuItem::action("About Sup", About),
                MenuItem::action("Check for Updates…", CheckForUpdates),
                MenuItem::separator(),
                MenuItem::action("Switch Theme…", OpenThemePicker),
                MenuItem::action("Change Font…", OpenFontPicker),
                MenuItem::action("Open GitHub PR Links in Sup…", OpenBrowserExtension),
                MenuItem::action("Command Palette…", OpenCommandPalette),
                MenuItem::separator(),
                MenuItem::os_submenu("Services", SystemMenuType::Services),
                MenuItem::separator(),
                MenuItem::action("Hide Sup", Hide),
                MenuItem::action("Hide Others", HideOthers),
                MenuItem::action("Show All", ShowAll),
                MenuItem::separator(),
                MenuItem::action("Quit Sup", Quit),
            ],
        },
        Menu {
            name: "File".into(),
            disabled: false,
            items: vec![
                MenuItem::action("New Window", NewWindow),
                MenuItem::action("Refresh Pull Requests", RefreshPrs),
                MenuItem::separator(),
                MenuItem::action("Close Window", CloseWindow),
            ],
        },
        Menu {
            name: "Edit".into(),
            disabled: false,
            items: vec![
                MenuItem::os_action("Undo", Undo, OsAction::Undo),
                MenuItem::os_action("Redo", Redo, OsAction::Redo),
                MenuItem::separator(),
                MenuItem::os_action("Cut", Cut, OsAction::Cut),
                MenuItem::os_action("Copy", Copy, OsAction::Copy),
                MenuItem::os_action("Paste", Paste, OsAction::Paste),
                MenuItem::os_action("Select All", SelectAll, OsAction::SelectAll),
                MenuItem::separator(),
                MenuItem::action("Find…", FocusSearch),
            ],
        },
        Menu {
            name: "View".into(),
            disabled: false,
            items: vec![
                MenuItem::action("Command Palette…", OpenCommandPalette),
                MenuItem::action("Toggle Preview Pane", TogglePreview),
                MenuItem::action("Switch Theme…", OpenThemePicker),
                MenuItem::action("Change Font…", OpenFontPicker),
                MenuItem::separator(),
                MenuItem::action("All Pull Requests", FilterAll),
                MenuItem::action("My Pull Requests", FilterMine),
                MenuItem::action("Review Requests", FilterReviews),
                MenuItem::separator(),
                MenuItem::action("Toggle Full Screen", ToggleFullScreen),
            ],
        },
        Menu {
            name: "Window".into(),
            disabled: false,
            items: vec![
                MenuItem::action("Minimize", MinimizeWindow),
                MenuItem::action("Zoom", ZoomWindow),
                MenuItem::separator(),
                MenuItem::action("Bring All to Front", BringAllToFront),
            ],
        },
        Menu {
            name: "Help".into(),
            disabled: false,
            items: vec![
                MenuItem::action("Send Feedback…", SendFeedback),
                MenuItem::action("Star Sup on GitHub", StarSupRepo),
                MenuItem::separator(),
                MenuItem::action("Keyboard Shortcuts", ToggleShortcuts),
            ],
        },
    ]);

    cx.set_dock_menu(vec![
        MenuItem::action("New Window", NewWindow),
        MenuItem::action("Refresh Pull Requests", RefreshPrs),
    ]);
}
