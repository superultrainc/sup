//! Code & interface font configuration, macOS SF Mono resolution, dynamic installed-font
//! discovery, and live-switchable persistence (`~/.cache/sup/code-font`, `~/.cache/sup/ui-font`).

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::sync::{OnceLock, RwLock};

use gpui::{App, SharedString};

use crate::github::cache_dir;

pub const DEFAULT_CODE_FONT_ID: &str = "sf-mono";
pub const DEFAULT_UI_FONT_ID: &str = "system";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontOption {
    pub id: String,
    pub name: String,
    pub family: SharedString,
    pub is_recommended: bool,
}

#[derive(Clone, Debug)]
struct FontState {
    code_options: Vec<FontOption>,
    ui_options: Vec<FontOption>,
    active_code: FontOption,
    active_ui: FontOption,
    catalog_loaded: bool,
}

fn default_code_option(family: SharedString) -> FontOption {
    FontOption {
        id: DEFAULT_CODE_FONT_ID.to_string(),
        name: "SF Mono".to_string(),
        family,
        is_recommended: true,
    }
}

fn default_ui_option() -> FontOption {
    FontOption {
        id: DEFAULT_UI_FONT_ID.to_string(),
        name: "SF Pro (System)".to_string(),
        family: SharedString::from(".SystemUIFont"),
        is_recommended: true,
    }
}

fn default_state() -> FontState {
    let active_code = default_code_option(SharedString::from(".SF NS Mono"));
    let active_ui = default_ui_option();
    FontState {
        code_options: vec![
            active_code.clone(),
            FontOption {
                id: "menlo".into(),
                name: "Menlo".into(),
                family: SharedString::from("Menlo"),
                is_recommended: true,
            },
            FontOption {
                id: "monaco".into(),
                name: "Monaco".into(),
                family: SharedString::from("Monaco"),
                is_recommended: true,
            },
        ],
        ui_options: vec![
            active_ui.clone(),
            FontOption {
                id: "helvetica neue".into(),
                name: "Helvetica Neue".into(),
                family: SharedString::from("Helvetica Neue"),
                is_recommended: true,
            },
        ],
        active_code,
        active_ui,
        catalog_loaded: false,
    }
}

fn font_state_lock() -> &'static RwLock<FontState> {
    static STATE: OnceLock<RwLock<FontState>> = OnceLock::new();
    STATE.get_or_init(|| RwLock::new(default_state()))
}

fn code_font_pref_path() -> PathBuf {
    cache_dir().join("code-font")
}

fn ui_font_pref_path() -> PathBuf {
    cache_dir().join("ui-font")
}

fn normalize_id(name: &str) -> String {
    name.trim().to_ascii_lowercase()
}

/// Resolves macOS SF Mono reliably across all Macs:
/// - Prefers `"SF Mono"` when installed in `/Library/Fonts`
/// - Otherwise loads Apple's bundled `/System/Library/Fonts/SFNSMono*.ttf` and uses `".SF NS Mono"`
/// - Falls back to `"Menlo"` only if neither resolves.
fn resolve_sf_mono_family(cx: &App, installed: &[String]) -> SharedString {
    if installed.iter().any(|n| n == "SF Mono") {
        return SharedString::from("SF Mono");
    }

    // Load macOS's built-in system SF Mono faces into GPUI's memory font source so
    // `.SF NS Mono` is guaranteed resolvable even without Apple's standalone SF Mono pkg.
    let ts = cx.text_system();
    let mut sys_faces: Vec<Cow<'static, [u8]>> = Vec::new();
    for path in [
        "/System/Library/Fonts/SFNSMono.ttf",
        "/System/Library/Fonts/SFNSMonoItalic.ttf",
    ] {
        if let Ok(bytes) = fs::read(path) {
            sys_faces.push(Cow::Owned(bytes));
        }
    }
    if !sys_faces.is_empty() {
        let _ = ts.add_fonts(sys_faces);
    }

    // Asking for one family costs microseconds; listing every font costs ~13ms of startup.
    let missing = ts.resolve_font(&gpui::font("Sup Missing Font"));
    for family in ["SF Mono", ".SF NS Mono"] {
        if ts.resolve_font(&gpui::font(family)) != missing {
            return SharedString::from(family);
        }
    }
    SharedString::from("Menlo")
}

fn build_catalogs(
    sf_mono_family: SharedString,
    installed_names: &[String],
) -> (Vec<FontOption>, Vec<FontOption>) {
    // Deduplicate and filter out internal dot-prefixed Apple system fonts from the general list.
    let mut visible_set: BTreeSet<String> = BTreeSet::new();
    for name in installed_names {
        let trimmed = name.trim();
        if trimmed.is_empty() || trimmed.starts_with('.') {
            continue;
        }
        visible_set.insert(trimmed.to_string());
    }
    let visible: Vec<String> = visible_set.into_iter().collect();

    // Curated monospace / coding fonts shown first (only if installed on this Mac)
    let curated_code_patterns: &[&str] = &[
        "berkeley mono",
        "berkeleymono",
        "jetbrains mono",
        "jetbrainsmono",
        "geist mono",
        "fira code",
        "firacode",
        "cascadia code",
        "cascadia mono",
        "ibm plex mono",
        "iosevka",
        "maple mono",
        "monaspace",
        "victor mono",
        "commit mono",
        "hack",
        "source code pro",
        "roboto mono",
        "meslolgs",
        "menlo",
        "monaco",
        "pt mono",
        "andale mono",
        "courier new",
    ];

    let mut code_options = Vec::new();
    let mut code_seen: BTreeSet<String> = BTreeSet::new();
    code_options.push(default_code_option(sf_mono_family.clone()));
    code_seen.insert("sf mono".to_string());

    for pat in curated_code_patterns {
        for name in &visible {
            let low = normalize_id(name);
            if !code_seen.contains(&low) && (low == *pat || low.starts_with(pat)) {
                code_seen.insert(low.clone());
                code_options.push(FontOption {
                    id: low,
                    name: name.clone(),
                    family: SharedString::from(name.clone()),
                    is_recommended: true,
                });
            }
        }
    }
    for name in &visible {
        let low = normalize_id(name);
        if !code_seen.contains(&low) {
            code_seen.insert(low.clone());
            code_options.push(FontOption {
                id: low,
                name: name.clone(),
                family: SharedString::from(name.clone()),
                is_recommended: false,
            });
        }
    }

    // Curated UI fonts shown first (SF Pro System always default)
    let curated_ui_patterns: &[&str] = &[
        "inter",
        "geist",
        "sf pro",
        "sf compact",
        "new york",
        "ibm plex sans",
        "plus jakarta sans",
        "dm sans",
        "manrope",
        "helvetica neue",
        "avenir next",
        "optima",
        "georgia",
        "charter",
        "sf mono",
        "berkeley mono",
        "jetbrains mono",
        "menlo",
    ];

    let mut ui_options = Vec::new();
    let mut ui_seen: BTreeSet<String> = BTreeSet::new();
    ui_options.push(default_ui_option());
    ui_seen.insert(DEFAULT_UI_FONT_ID.to_string());

    for pat in curated_ui_patterns {
        if *pat == "sf mono" {
            let low = "sf-mono".to_string();
            if !ui_seen.contains(&low) {
                ui_seen.insert(low.clone());
                ui_seen.insert("sf mono".to_string());
                ui_options.push(FontOption {
                    id: low,
                    name: "SF Mono".to_string(),
                    family: sf_mono_family.clone(),
                    is_recommended: true,
                });
            }
            continue;
        }
        for name in &visible {
            let low = normalize_id(name);
            if !ui_seen.contains(&low) && (low == *pat || low.starts_with(pat)) {
                ui_seen.insert(low.clone());
                ui_options.push(FontOption {
                    id: low,
                    name: name.clone(),
                    family: SharedString::from(name.clone()),
                    is_recommended: true,
                });
            }
        }
    }
    for name in &visible {
        let low = normalize_id(name);
        if !ui_seen.contains(&low) {
            ui_seen.insert(low.clone());
            ui_options.push(FontOption {
                id: low,
                name: name.clone(),
                family: SharedString::from(name.clone()),
                is_recommended: false,
            });
        }
    }

    (code_options, ui_options)
}

fn find_option<'a>(options: &'a [FontOption], query: &str) -> Option<&'a FontOption> {
    let q = normalize_id(query);
    if q.is_empty() {
        return None;
    }
    options
        .iter()
        .find(|o| o.id == q || normalize_id(&o.name) == q || normalize_id(o.family.as_ref()) == q)
}

/// Fast startup font init: ensures SF Mono is resolvable and restores saved preferences without
/// enumerating all ~300 system fonts unless a non-default custom font was saved.
pub fn init_fonts(cx: &App) {
    let saved_code_str = std::env::var("SUP_CODE_FONT")
        .ok()
        .or_else(|| fs::read_to_string(code_font_pref_path()).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let saved_ui_str = std::env::var("SUP_UI_FONT")
        .ok()
        .or_else(|| fs::read_to_string(ui_font_pref_path()).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let needs_full_scan = saved_code_str.as_deref().is_some_and(|s| {
        !matches!(
            normalize_id(s).as_str(),
            "sf-mono" | "sf mono" | ".sf ns mono" | "menlo" | "monaco"
        )
    }) || saved_ui_str.as_deref().is_some_and(|s| {
        !matches!(
            normalize_id(s).as_str(),
            "system" | "sf pro" | "sf pro (system)" | ".systemuifont" | "helvetica neue"
        )
    });

    if needs_full_scan {
        ensure_catalog_loaded(cx);
        return;
    }

    // Fast path: load SF Mono directly from /System/Library/Fonts without enumerating all system fonts.
    let sf_mono_family = resolve_sf_mono_family(cx, &[]);
    let mut state = default_state();
    state.code_options[0] = default_code_option(sf_mono_family);
    state.active_code = saved_code_str
        .as_deref()
        .and_then(|s| find_option(&state.code_options, s).cloned())
        .unwrap_or_else(|| state.code_options[0].clone());
    state.active_ui = saved_ui_str
        .as_deref()
        .and_then(|s| find_option(&state.ui_options, s).cloned())
        .unwrap_or_else(|| state.ui_options[0].clone());

    let mut guard = font_state_lock().write().unwrap();
    *guard = state;
}

/// Lazily enumerates all installed system fonts the first time the Fonts picker modal is opened.
pub fn ensure_catalog_loaded(cx: &App) {
    if font_state_lock().read().unwrap().catalog_loaded {
        return;
    }
    let installed = cx.text_system().all_font_names();
    let sf_mono_family = resolve_sf_mono_family(cx, &installed);
    let (code_options, ui_options) = build_catalogs(sf_mono_family, &installed);

    let saved_code = std::env::var("SUP_CODE_FONT")
        .ok()
        .or_else(|| fs::read_to_string(code_font_pref_path()).ok())
        .and_then(|s| find_option(&code_options, &s).cloned());
    let active_code = saved_code.unwrap_or_else(|| code_options[0].clone());

    let saved_ui = std::env::var("SUP_UI_FONT")
        .ok()
        .or_else(|| fs::read_to_string(ui_font_pref_path()).ok())
        .and_then(|s| find_option(&ui_options, &s).cloned());
    let active_ui = saved_ui.unwrap_or_else(|| ui_options[0].clone());

    let mut guard = font_state_lock().write().unwrap();
    *guard = FontState {
        code_options,
        ui_options,
        active_code,
        active_ui,
        catalog_loaded: true,
    };
}

pub fn code_font_family() -> SharedString {
    font_state_lock().read().unwrap().active_code.family.clone()
}

pub fn ui_font_family() -> SharedString {
    font_state_lock().read().unwrap().active_ui.family.clone()
}

pub fn current_code_font_id() -> String {
    font_state_lock().read().unwrap().active_code.id.clone()
}

pub fn current_ui_font_id() -> String {
    font_state_lock().read().unwrap().active_ui.id.clone()
}

pub fn current_code_font_name() -> String {
    font_state_lock().read().unwrap().active_code.name.clone()
}

pub fn current_ui_font_name() -> String {
    font_state_lock().read().unwrap().active_ui.name.clone()
}

pub fn code_font_options() -> Vec<FontOption> {
    font_state_lock().read().unwrap().code_options.clone()
}

pub fn ui_font_options() -> Vec<FontOption> {
    font_state_lock().read().unwrap().ui_options.clone()
}

pub fn set_code_font(id: &str, persist: bool) -> Option<FontOption> {
    let mut guard = font_state_lock().write().unwrap();
    let opt = find_option(&guard.code_options, id)?.clone();
    guard.active_code = opt.clone();
    if persist && std::env::var_os("SUP_CODE_FONT").is_none() {
        let _ = fs::write(code_font_pref_path(), &opt.id);
    }
    Some(opt)
}

pub fn set_ui_font(id: &str, persist: bool) -> Option<FontOption> {
    let mut guard = font_state_lock().write().unwrap();
    let opt = find_option(&guard.ui_options, id)?.clone();
    guard.active_ui = opt.clone();
    if persist && std::env::var_os("SUP_UI_FONT").is_none() {
        let _ = fs::write(ui_font_pref_path(), &opt.id);
    }
    Some(opt)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_catalog_puts_sf_mono_and_sf_pro_first_and_discovers_installed() {
        let installed = vec![
            ".SF NS Mono".to_string(),
            ".AppleSystemUIFont".to_string(),
            "Menlo".to_string(),
            "JetBrains Mono".to_string(),
            "Berkeley Mono Trial".to_string(),
            "Inter".to_string(),
            "Helvetica Neue".to_string(),
            "Zapfino".to_string(),
        ];
        let (code, ui) = build_catalogs(SharedString::from(".SF NS Mono"), &installed);
        assert_eq!(code[0].id, DEFAULT_CODE_FONT_ID);
        assert_eq!(code[0].name, "SF Mono");
        assert!(code[0].is_recommended);
        // Curated coding fonts appear before general fonts
        let jb_idx = code
            .iter()
            .position(|f| f.name == "JetBrains Mono")
            .unwrap();
        let zap_idx = code.iter().position(|f| f.name == "Zapfino").unwrap();
        assert!(jb_idx < zap_idx);
        assert!(code[jb_idx].is_recommended);
        assert!(!code[zap_idx].is_recommended);
        // Dot-prefixed internal fonts are never leaked into the list
        assert!(!code.iter().any(|f| f.name.starts_with('.')));
        assert!(!ui.iter().any(|f| f.name.starts_with('.')));

        assert_eq!(ui[0].id, DEFAULT_UI_FONT_ID);
        assert_eq!(ui[0].family.as_ref(), ".SystemUIFont");
        assert!(ui.iter().any(|f| f.name == "Inter" && f.is_recommended));
    }
}
