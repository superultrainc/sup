//! Native macOS application menu bar, Dock menu, standard About panel,
//! Hide / Hide Others / Show All, Window management, and Dock reopen lifecycle.

use gpui::{
    App, Bounds, KeyBinding, Menu, MenuItem, OsAction, SystemMenuType, TitlebarOptions,
    WindowBackgroundAppearance, WindowBounds, WindowOptions, actions, point, prelude::*, px, size,
};

use crate::theme::{MaterialKind, current_material, current_theme};
use crate::ui::{LaunchConfig, SupApp};

actions!(
    sup,
    [
        About,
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
    let bounds = Bounds::centered(None, size(px(1360.), px(860.)), cx);
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        focus: interactive,
        window_background: window_background_for_current_material(interactive),
        titlebar: Some(TitlebarOptions {
            title: None,
            appears_transparent: true,
            traffic_light_position: Some(point(px(16.0), px(19.0))),
        }),
        ..Default::default()
    }
}

/// Returns true when genuine macOS 26+ `NSGlassEffectView` floating pane glass is active
/// (Liquid Glass / Clear Glass in interactive runs — disabled in headless `SUP_SCREENSHOT`
/// captures where AppKit does not composite behind-window views into the Metal target).
#[cfg(target_os = "macos")]
pub fn has_native_pane_glass() -> bool {
    use std::sync::OnceLock;
    static HAS_GLASS_CLASS: OnceLock<bool> = OnceLock::new();
    static IS_SCREENSHOT: OnceLock<bool> = OnceLock::new();

    if *IS_SCREENSHOT.get_or_init(|| std::env::var_os("SUP_SCREENSHOT").is_some()) {
        return false;
    }
    let mat = current_material();
    if !matches!(
        mat.kind,
        MaterialKind::LiquidGlass | MaterialKind::LiquidGlassClear
    ) {
        return false;
    }
    *HAS_GLASS_CLASS.get_or_init(|| objc2::runtime::AnyClass::get(c"NSGlassEffectView").is_some())
}

#[cfg(not(target_os = "macos"))]
pub fn has_native_pane_glass() -> bool {
    false
}

#[cfg(target_os = "macos")]
const BACKDROP_ID: &str = "sup-material-backdrop";
#[cfg(target_os = "macos")]
const SHELL_TINT_ID: &str = "sup-shell-tint";
#[cfg(target_os = "macos")]
const PANE_GLASS_IDS: [&str; 2] = ["sup-pane-glass-0", "sup-pane-glass-1"];

#[cfg(target_os = "macos")]
fn find_subview_by_id(
    content_view: &objc2_app_kit::NSView,
    id: &str,
) -> Option<objc2::rc::Retained<objc2_app_kit::NSView>> {
    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2_foundation::NSString;

    content_view.subviews().iter().find(|v| {
        let cur: Option<Retained<NSString>> = unsafe { msg_send![&*v, identifier] };
        cur.is_some_and(|s| s.to_string() == id)
    })
}

#[cfg(target_os = "macos")]
fn sync_window_material_views(
    win: &objc2_app_kit::NSWindow,
    mtm: objc2::MainThreadMarker,
) {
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

    let mat = current_material();
    let theme = current_theme();
    let glass_cls = AnyClass::get(c"NSGlassEffectView");
    let use_native_pane = has_native_pane_glass() && glass_cls.is_some();

    let remove_id = |id: &str| {
        if let Some(v) = find_subview_by_id(&content_view, id) {
            v.removeFromSuperview();
        }
    };

    if !mat.is_glass() {
        remove_id(BACKDROP_ID);
        remove_id(SHELL_TINT_ID);
        for id in PANE_GLASS_IDS {
            remove_id(id);
        }
        return;
    }

    let bounds = content_view.bounds();
    let mask = NSAutoresizingMaskOptions::ViewWidthSizable
        | NSAutoresizingMaskOptions::ViewHeightSizable;
    let vfx_material = if theme.is_dark {
        NSVisualEffectMaterial::HUDWindow
    } else {
        NSVisualEffectMaterial::UnderWindowBackground
    };

    // 1. Bottom-most behind-window blur backdrop (frosted outer window shell, matching Rex).
    // When native pane glass is active, keep the outer window as clean NSVisualEffectView blur
    // so the floating NSGlassEffectView panes render full-strength refraction & lensing above it.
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
                let _: () = msg_send![&*existing, setState: NSVisualEffectState::Active];
            }
            existing
        } else {
            existing.removeFromSuperview();
            let vfx = NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(mtm), bounds);
            vfx.setAutoresizingMask(mask);
            vfx.setMaterial(vfx_material);
            vfx.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
            vfx.setState(NSVisualEffectState::Active);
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
        vfx.setState(NSVisualEffectState::Active);
        let tag = NSString::from_str(BACKDROP_ID);
        unsafe {
            let _: () = msg_send![&*vfx, setIdentifier: &*tag];
        }
        content_view.addSubview_positioned_relativeTo(&vfx, NSWindowOrderingMode::Below, None);
        vfx.into_super()
    };

    if !use_native_pane {
        remove_id(SHELL_TINT_ID);
        for id in PANE_GLASS_IDS {
            remove_id(id);
        }
        return;
    }

    // 2. Translucent Rex theme wash for the outer window shell — positioned ABOVE backdrop
    // and BELOW the floating NSGlassEffectView panes so it never dulls the glass panes' bevels.
    let shell_c = theme.shell_wash_color();
    let shell_ns = NSColor::colorWithSRGBRed_green_blue_alpha(
        shell_c.r as f64,
        shell_c.g as f64,
        shell_c.b as f64,
        shell_c.a as f64,
    );
    let shell_tint = if let Some(existing) = find_subview_by_id(&content_view, SHELL_TINT_ID) {
        existing
    } else {
        let view = NSView::initWithFrame(NSView::alloc(mtm), bounds);
        view.setAutoresizingMask(mask);
        view.setWantsLayer(true);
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
    shell_tint.setWantsLayer(true);
    unsafe {
        let cg: *mut AnyObject = msg_send![&*shell_ns, CGColor];
        let layer: *mut AnyObject = msg_send![&*shell_tint, layer];
        if !layer.is_null() {
            let _: () = msg_send![layer, setBackgroundColor: cg];
        }
    }

    // 3. Genuine macOS NSGlassEffectView floating panes — positioned ABOVE shell_tint and BELOW
    // GPUIView so macOS renders authentic Liquid Glass refraction, corner lensing, double-hairline
    // specular bevels, and ambient cast shadows in lockstep with GPUI's layout.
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

    let mut anchor = shell_tint;
    if let Some(cls) = glass_cls {
        for id in PANE_GLASS_IDS {
            let pane_view = if let Some(existing) = find_subview_by_id(&content_view, id) {
                existing
            } else {
                let zero = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(0.0, 0.0));
                let created: Option<Retained<NSView>> = unsafe {
                    let raw: *mut AnyObject = msg_send![cls, alloc];
                    let raw: *mut AnyObject = msg_send![raw, initWithFrame: zero];
                    if raw.is_null() {
                        None
                    } else {
                        Some(Retained::from_raw(raw.cast::<NSView>()).unwrap())
                    }
                };
                let Some(view) = created else {
                    continue;
                };
                let tag = NSString::from_str(id);
                unsafe {
                    let _: () = msg_send![&*view, setIdentifier: &*tag];
                }
                view.setHidden(true);
                content_view.addSubview_positioned_relativeTo(
                    &view,
                    NSWindowOrderingMode::Above,
                    Some(&anchor),
                );
                view
            };
            unsafe {
                let _: () = msg_send![&*pane_view, setStyle: glass_style];
                let _: () = msg_send![&*pane_view, setTintColor: &*pane_tint];
            }
            anchor = pane_view;
        }
    }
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

    if slot >= PANE_GLASS_IDS.len() || !has_native_pane_glass() {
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
    if find_subview_by_id(&content_view, PANE_GLASS_IDS[slot]).is_none() {
        sync_window_material_views(&win, mtm);
    }

    let Some(pane_view) = find_subview_by_id(&content_view, PANE_GLASS_IDS[slot]) else {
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
    let alpha = opacity.clamp(0.0, 1.0) as f64;
    let hidden = alpha <= 0.005 || bw < 2.0 || bh < 2.0;

    let cat_cls = AnyClass::get(c"CATransaction");
    unsafe {
        if let Some(cat) = cat_cls {
            let _: () = msg_send![cat, begin];
            let _: () = msg_send![cat, setDisableActions: true];
        }
        pane_view.setHidden(hidden);
        if !hidden {
            pane_view.setFrame(rect);
            pane_view.setAlphaValue(alpha);
            let _: () = msg_send![&*pane_view, setCornerRadius: radius as f64];
        }
        if active_count <= 1 && slot == 0 {
            if let Some(other) = find_subview_by_id(&content_view, PANE_GLASS_IDS[1]) {
                other.setHidden(true);
            }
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

/// Syncs macOS NSApplication appearance (DarkAqua / Aqua) to match the active Rex theme
/// so behind-window vibrancy, traffic lights, menus, and About panel harmonize with the theme.
#[cfg(target_os = "macos")]
pub fn sync_macos_appearance(is_dark: bool) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSAppearance, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplication};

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

pub fn open_main_window(cfg: LaunchConfig, interactive: bool, cx: &mut App) {
    let options = main_window_options(interactive, cx);
    if interactive {
        cx.activate(true);
    }
    let task = cx.open_window(options, move |_, cx| cx.new(|cx| SupApp::new(cfg, cx)));
    if interactive {
        cx.spawn(async move |_| {
            if task.await.is_ok() {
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

/// Called by macOS when clicking the Dock icon or re-launching Sup.app while already running.
pub fn handle_reopen(default_cfg: LaunchConfig, cx: &mut App) {
    cx.activate(true);
    if let Some(win) = cx.windows().first().copied() {
        let _ = win.update(cx, |_, window, _| window.activate_window());
    } else {
        open_main_window(default_cfg, true, cx);
    }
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
        KeyBinding::new("cmd-z", Undo, None),
        KeyBinding::new("cmd-shift-z", Redo, None),
        KeyBinding::new("cmd-x", Cut, None),
        KeyBinding::new("cmd-c", Copy, None),
        KeyBinding::new("cmd-v", Paste, None),
        KeyBinding::new("cmd-a", SelectAll, None),
    ]);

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
                MenuItem::separator(),
                MenuItem::action("Switch Theme…", OpenThemePicker),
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
            items: vec![MenuItem::action("Keyboard Shortcuts", ToggleShortcuts)],
        },
    ]);

    cx.set_dock_menu(vec![
        MenuItem::action("New Window", NewWindow),
        MenuItem::action("Refresh Pull Requests", RefreshPrs),
    ]);
}
