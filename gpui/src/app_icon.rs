//! Embedded macOS app icon variants (selectable live from the Command Palette,
//! persisted to `~/.cache/sup/app-icon`).

use std::fs;
use std::path::PathBuf;
use std::sync::{OnceLock, RwLock};

use crate::github::cache_dir;

#[derive(Copy, Clone, Debug)]
pub struct AppIconSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub asset_path: &'static str,
    pub png: &'static [u8],
}

#[cfg(test)]
const DEFAULT_APP_ICON_ID: &str = "tahoe-glass";

pub const APP_ICONS: [AppIconSpec; 4] = [
    AppIconSpec {
        id: "tahoe-glass",
        name: "Tahoe Liquid Glass",
        asset_path: "app-icons/tahoe-glass.png",
        png: include_bytes!("../assets/icons/tahoe-glass.png"),
    },
    AppIconSpec {
        id: "ceramic-obsidian",
        name: "Ceramic Obsidian",
        asset_path: "app-icons/ceramic-obsidian.png",
        png: include_bytes!("../assets/icons/ceramic-obsidian.png"),
    },
    AppIconSpec {
        id: "machined-titanium",
        name: "Machined Titanium",
        asset_path: "app-icons/machined-titanium.png",
        png: include_bytes!("../assets/icons/machined-titanium.png"),
    },
    AppIconSpec {
        id: "ember-porcelain",
        name: "Ember Porcelain",
        asset_path: "app-icons/ember-porcelain.png",
        png: include_bytes!("../assets/icons/ember-porcelain.png"),
    },
];

pub fn find_app_icon(id: &str) -> Option<&'static AppIconSpec> {
    let q = id.trim().to_lowercase();
    APP_ICONS
        .iter()
        .find(|s| s.id == q || s.name.to_lowercase() == q)
}

fn icon_pref_path() -> PathBuf {
    cache_dir().join("app-icon")
}

fn load_saved_icon() -> &'static AppIconSpec {
    if let Ok(env_id) = std::env::var("SUP_APP_ICON")
        && let Some(spec) = find_app_icon(&env_id)
    {
        return spec;
    }
    if let Ok(saved) = fs::read_to_string(icon_pref_path())
        && let Some(spec) = find_app_icon(&saved)
    {
        return spec;
    }
    &APP_ICONS[0]
}

fn active_icon_lock() -> &'static RwLock<&'static AppIconSpec> {
    static ACTIVE: OnceLock<RwLock<&'static AppIconSpec>> = OnceLock::new();
    ACTIVE.get_or_init(|| RwLock::new(load_saved_icon()))
}

pub fn current_app_icon() -> &'static AppIconSpec {
    *active_icon_lock().read().unwrap()
}

/// Applies the saved (or default Tahoe Liquid Glass) app icon to macOS Dock & Cmd+Tab.
pub fn init_app_icon() {
    let spec = current_app_icon();
    apply_platform_icon(spec.png);
}

/// Switches the active app icon, updates the live macOS Dock icon, and persists the choice.
pub fn select_app_icon(id: &str) -> Option<&'static AppIconSpec> {
    let spec = find_app_icon(id)?;
    *active_icon_lock().write().unwrap() = spec;
    if std::env::var_os("SUP_APP_ICON").is_none() {
        let _ = fs::write(icon_pref_path(), spec.id);
    }
    apply_platform_icon(spec.png);
    Some(spec)
}

#[cfg(target_os = "macos")]
fn apply_platform_icon(png_bytes: &[u8]) {
    use objc2::AnyThread;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSImage, NSWorkspace, NSWorkspaceIconCreationOptions};
    use objc2_foundation::{NSBundle, NSData};

    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let data = NSData::with_bytes(png_bytes);
    if let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) {
        let app = NSApplication::sharedApplication(mtm);
        unsafe {
            app.setApplicationIconImage(Some(&image));
        }
        app.dockTile().display();

        // Sync the .app bundle's custom icon via NSWorkspace so Cmd+Tab, Finder,
        // and Spotlight stay 100% in sync with the live Dock icon.
        let bundle_path = NSBundle::mainBundle().bundlePath();
        if bundle_path.to_string().ends_with(".app") {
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
fn apply_platform_icon(_png_bytes: &[u8]) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_icon_is_tahoe_glass_and_all_pngs_valid() {
        assert_eq!(APP_ICONS[0].id, DEFAULT_APP_ICON_ID);
        assert_eq!(APP_ICONS.len(), 4);
        for spec in APP_ICONS {
            assert!(
                spec.png.starts_with(b"\x89PNG\r\n\x1a\n"),
                "{} is not a valid PNG",
                spec.id
            );
            assert!(find_app_icon(spec.id).is_some());
        }
    }
}
