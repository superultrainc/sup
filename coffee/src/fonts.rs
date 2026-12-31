//! The code and interface fonts, remembered in the same files as the GPUI app.

use std::cell::Cell;
use std::fs;
use std::path::PathBuf;

use coffee::Font;

use crate::github::cache_dir;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontTarget {
    Code,
    Ui,
}

const RECOMMENDED_CODE: &[&str] = &[
    "Menlo",
    "Monaco",
    "JetBrains Mono",
    "Berkeley Mono",
    "Fira Code",
    "Geist Mono",
    "IBM Plex Mono",
    "Cascadia Code",
    "Source Code Pro",
    "Hack",
];
const RECOMMENDED_UI: &[&str] = &[
    "Helvetica Neue",
    "Inter",
    "Geist",
    "Avenir Next",
    "SF Pro Text",
];

thread_local! {
    static CODE: Cell<Option<(Font, &'static str)>> = const { Cell::new(None) };
    static UI: Cell<Option<(Font, &'static str)>> = const { Cell::new(None) };
}

impl FontTarget {
    fn default_name(self) -> &'static str {
        match self {
            Self::Code => "SF Mono",
            Self::Ui => "SF Pro (System)",
        }
    }

    fn pref(self) -> (PathBuf, Option<String>) {
        match self {
            Self::Code => (
                cache_dir().join("code-font"),
                std::env::var("SUP_CODE_FONT").ok(),
            ),
            Self::Ui => (
                cache_dir().join("ui-font"),
                std::env::var("SUP_UI_FONT").ok(),
            ),
        }
    }

    fn resolve(self, name: &str) -> (Font, &'static str) {
        let id = name.trim().to_ascii_lowercase();
        // Listing every font takes milliseconds of a launch, and the default isn't in the list.
        let wanted = (!id.is_empty())
            .then(installed)
            .and_then(|all| all.into_iter().find(|f| f.to_ascii_lowercase() == id));
        match wanted {
            Some(f) => {
                let f: &'static str = Box::leak(f.into_boxed_str());
                (Font::family(f), f)
            }
            None if self == Self::Code => (Font::MONO, self.default_name()),
            None => (Font::SYSTEM, self.default_name()),
        }
    }

    fn current(self) -> (Font, &'static str) {
        let slot = if self == Self::Code { &CODE } else { &UI };
        if let Some(f) = slot.get() {
            return f;
        }
        let (path, env) = self.pref();
        let saved = env
            .or_else(|| fs::read_to_string(path).ok())
            .unwrap_or_default();
        let is_default = matches!(saved.trim(), "" | "sf-mono" | "system");
        let font = if is_default {
            self.resolve("")
        } else {
            self.resolve(&saved)
        };
        slot.set(Some(font));
        font
    }

    pub fn name(self) -> &'static str {
        self.current().1
    }

    /// Shows `name`; `persist` also remembers it for both apps.
    pub fn set(self, name: &str, persist: bool) {
        let font = self.resolve(name);
        let slot = if self == Self::Code { &CODE } else { &UI };
        slot.set(Some(font));
        let (path, env) = self.pref();
        if persist && env.is_none() {
            let id = match (font.1 == self.default_name(), self) {
                (true, Self::Code) => "sf-mono".to_string(),
                (true, Self::Ui) => "system".to_string(),
                _ => font.1.to_ascii_lowercase(),
            };
            let _ = fs::write(path, id);
        }
    }

    /// The default, the usual picks that are installed, then every other family.
    pub fn options(self) -> Vec<String> {
        let all = installed();
        let picks = if self == Self::Code {
            RECOMMENDED_CODE
        } else {
            RECOMMENDED_UI
        };
        let mut out = vec![self.default_name().to_string()];
        out.extend(
            picks
                .iter()
                .filter(|p| all.iter().any(|f| f == *p))
                .map(|p| p.to_string()),
        );
        out.extend(all.into_iter().filter(|f| !picks.contains(&f.as_str())));
        out
    }
}

pub fn code() -> Font {
    FontTarget::Code.current().0
}

pub fn code_name() -> &'static str {
    FontTarget::Code.name()
}

pub fn ui() -> Font {
    FontTarget::Ui.current().0
}

/// Has macOS find what draws each of `chars` beside the default code font. Safe on any thread.
pub fn find_fallbacks(chars: &[char], size: f32) {
    use objc2_app_kit::{NSFont, NSFontWeightRegular};
    use objc2_core_foundation::{CFRange, CFString};
    use objc2_core_text::CTFont;
    objc2::rc::autoreleasepool(|_| {
        // SAFETY: a constant AppKit exports.
        let regular = unsafe { NSFontWeightRegular };
        let font = NSFont::monospacedSystemFontOfSize_weight(size.into(), regular);
        // SAFETY: NSFont and CTFont are toll-free bridged, and `font` outlives the borrow.
        let font: &CTFont = unsafe { &*(&raw const *font).cast() };
        for c in chars {
            let s = CFString::from_str(c.encode_utf8(&mut [0; 4]));
            let all = CFRange {
                location: 0,
                length: c.len_utf16() as isize,
            };
            // SAFETY: `all` is within `s`.
            unsafe { font.for_string(&s, all) };
        }
    });
}

fn installed() -> Vec<String> {
    let mtm = objc2::MainThreadMarker::new().expect("fonts are read on the main thread");
    let families = objc2_app_kit::NSFontManager::sharedFontManager(mtm).availableFontFamilies();
    let mut out: Vec<String> = families
        .iter()
        .map(|f| f.to_string())
        .filter(|f| !f.starts_with('.'))
        .collect();
    out.sort_by_key(|f| f.to_lowercase());
    out
}
