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

/// Installs or updates the genuine native macOS material view (`NSGlassEffectView` on macOS 26+
/// for Liquid Glass, or full-vibrancy `NSVisualEffectView` for Frosted Glass) directly behind
/// GPUI's transparent `GPUIView` across all app windows.
#[cfg(target_os = "macos")]
pub fn sync_native_window_materials() {
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2::{MainThreadMarker, MainThreadOnly, msg_send};
    use objc2_app_kit::{
        NSApplication, NSAutoresizingMaskOptions, NSColor, NSView, NSVisualEffectBlendingMode,
        NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView, NSWindowOrderingMode,
    };
    use objc2_foundation::NSString;

    const BACKDROP_ID: &str = "sup-material-backdrop";

    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let mat = current_material();
    let theme = current_theme();
    let app = NSApplication::sharedApplication(mtm);
    let windows = app.windows();
    let glass_cls = AnyClass::get(c"NSGlassEffectView");
    let tag_str = NSString::from_str(BACKDROP_ID);

    for win in windows.iter() {
        let Some(content_view) = win.contentView() else {
            continue;
        };
        // Only attach to GPUI windows (skip macOS About panel, menus, popovers).
        let subviews = content_view.subviews();
        let is_gpui_window = subviews.iter().any(|v| {
            let name = v.class().name().to_string_lossy();
            name.contains("GPUIView")
        });
        if !is_gpui_window {
            continue;
        }

        // Find any previously installed backdrop view.
        let existing: Option<Retained<NSView>> = subviews
            .iter()
            .find(|v| {
                let id: Option<Retained<NSString>> = unsafe { msg_send![&*v, identifier] };
                id.is_some_and(|s| s.to_string() == BACKDROP_ID)
            });

        if !mat.is_glass() {
            if let Some(old) = existing {
                old.removeFromSuperview();
            }
            continue;
        }

        let want_liquid_glass = matches!(
            mat.kind,
            MaterialKind::LiquidGlass | MaterialKind::LiquidGlassClear
        ) && glass_cls.is_some();

        let tint_color = NSColor::colorWithSRGBRed_green_blue_alpha(
            theme.bg.r as f64,
            theme.bg.g as f64,
            theme.bg.b as f64,
            mat.glass_tint_alpha as f64,
        );
        let glass_style: isize = match mat.kind {
            MaterialKind::LiquidGlassClear => 1,
            _ => 0,
        };
        let vfx_material = if theme.is_dark {
            NSVisualEffectMaterial::HUDWindow
        } else {
            NSVisualEffectMaterial::UnderWindowBackground
        };

        // Reuse existing backdrop view in-place when its class already matches (zero flicker!).
        if let Some(old) = existing {
            let old_name = old.class().name().to_string_lossy();
            let is_existing_glass = old_name.contains("NSGlassEffectView");
            let is_existing_vfx = old_name.contains("NSVisualEffectView");

            if want_liquid_glass && is_existing_glass {
                unsafe {
                    let _: () = msg_send![&*old, setStyle: glass_style];
                    let _: () = msg_send![&*old, setTintColor: &*tint_color];
                }
                continue;
            }
            if !want_liquid_glass && is_existing_vfx {
                unsafe {
                    let _: () = msg_send![&*old, setMaterial: vfx_material];
                    let _: () = msg_send![&*old, setBlendingMode: NSVisualEffectBlendingMode::BehindWindow];
                    let _: () = msg_send![&*old, setState: NSVisualEffectState::Active];
                }
                continue;
            }
            old.removeFromSuperview();
        }

        let bounds = content_view.bounds();
        let mask = NSAutoresizingMaskOptions::ViewWidthSizable
            | NSAutoresizingMaskOptions::ViewHeightSizable;

        if want_liquid_glass
            && let Some(cls) = glass_cls
        {
            unsafe {
                let raw: *mut AnyObject = msg_send![cls, alloc];
                let raw: *mut AnyObject = msg_send![raw, initWithFrame: bounds];
                if !raw.is_null() {
                    let view = Retained::from_raw(raw.cast::<NSView>()).unwrap();
                    view.setAutoresizingMask(mask);
                    let _: () = msg_send![&*view, setIdentifier: &*tag_str];
                    let _: () = msg_send![&*view, setStyle: glass_style];
                    let _: () = msg_send![&*view, setTintColor: &*tint_color];
                    content_view.addSubview_positioned_relativeTo(
                        &view,
                        NSWindowOrderingMode::Below,
                        None,
                    );
                }
            }
        } else {
            let vfx = NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(mtm), bounds);
            vfx.setAutoresizingMask(mask);
            vfx.setMaterial(vfx_material);
            vfx.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
            vfx.setState(NSVisualEffectState::Active);
            unsafe {
                let _: () = msg_send![&*vfx, setIdentifier: &*tag_str];
            }
            content_view.addSubview_positioned_relativeTo(
                &vfx,
                NSWindowOrderingMode::Below,
                None,
            );
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub fn sync_native_window_materials() {}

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
