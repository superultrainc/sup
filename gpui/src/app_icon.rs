//! Embedded macOS Machined Titanium app icon synchronized across Dock, Cmd+Tab, and Finder.

pub const APP_ICON_PNG: &[u8] = include_bytes!("../assets/icons/machined-titanium.png");

/// Applies the Machined Titanium app icon to macOS Dock, Cmd+Tab, and the `.app` bundle.
pub fn init_app_icon() {
    apply_platform_icon(APP_ICON_PNG);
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
    fn machined_titanium_icon_png_is_valid() {
        assert!(APP_ICON_PNG.starts_with(b"\x89PNG\r\n\x1a\n"));
    }
}
