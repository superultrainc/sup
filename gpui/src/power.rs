//! macOS power source / Low Power Mode detection and window-visibility gating so Sup
//! stays near-zero idle wakeups and App Nap friendly on battery.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::cache::{AUTO_REFRESH_EVERY, MAX_WARM_PRS, WARM_CONCURRENCY};

/// After this much idle time without user input, focused text carets stop blinking
/// and rest solid so a forgotten search box or modal doesn't wake the CPU forever.
pub const CARET_BLINK_IDLE_SECS: u64 = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerProfile {
    Ac,
    Battery,
    LowPower,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaretMode {
    /// Crisp ~530ms step blink (2 steps / 1060ms).
    Blink,
    /// Resting solid caret (idle timeout or screenshot capture).
    Static,
    /// Hidden caret (window inactive or occluded, matching native macOS NSTextField).
    Hidden,
}

static WINDOW_ACTIVE: AtomicBool = AtomicBool::new(true);
static WINDOW_VISIBLE: AtomicBool = AtomicBool::new(true);
static LAST_INPUT_SECS: AtomicU64 = AtomicU64::new(0);
static START_INSTANT: OnceLock<Instant> = OnceLock::new();

// Cached power-source probe so hot paths avoid repeated IOKit IPC.
static POWER_CACHE_AT_SECS: AtomicU64 = AtomicU64::new(0);
static POWER_CACHE_VAL: AtomicU64 = AtomicU64::new(0); // 0=Ac, 1=Battery, 2=LowPower
const POWER_CACHE_TTL_SECS: u64 = 5;

fn uptime_secs() -> u64 {
    let start = START_INSTANT.get_or_init(Instant::now);
    // Offset by 1 so 0 is always distinguishable as "never recorded".
    start.elapsed().as_secs() + 1
}

pub fn set_window_state(active: bool, visible: bool) {
    WINDOW_ACTIVE.store(active, Ordering::Relaxed);
    WINDOW_VISIBLE.store(visible, Ordering::Relaxed);
}

pub fn is_window_active() -> bool {
    WINDOW_ACTIVE.load(Ordering::Relaxed)
}

pub fn is_window_visible() -> bool {
    WINDOW_VISIBLE.load(Ordering::Relaxed)
}

pub fn note_user_input() {
    LAST_INPUT_SECS.store(uptime_secs(), Ordering::Relaxed);
}

pub fn is_caret_idle() -> bool {
    let last = LAST_INPUT_SECS.load(Ordering::Relaxed);
    if last == 0 {
        return false;
    }
    uptime_secs().saturating_sub(last) >= CARET_BLINK_IDLE_SECS
}

/// Decides how a focused text caret should render to avoid unnecessary GPU/timer wakeups.
pub fn caret_mode() -> CaretMode {
    if crate::theme::is_screenshot_mode() {
        return CaretMode::Static;
    }
    if !is_window_active() || !is_window_visible() {
        return CaretMode::Hidden;
    }
    if is_caret_idle() {
        return CaretMode::Static;
    }
    CaretMode::Blink
}

/// Spinners only tick while the window is actually visible on screen.
pub fn should_animate_spinner() -> bool {
    !crate::theme::is_screenshot_mode() && is_window_visible()
}

pub fn current_power_profile() -> PowerProfile {
    let now = uptime_secs();
    let cached_at = POWER_CACHE_AT_SECS.load(Ordering::Relaxed);
    if cached_at != 0 && now.saturating_sub(cached_at) < POWER_CACHE_TTL_SECS {
        return decode_profile(POWER_CACHE_VAL.load(Ordering::Relaxed));
    }
    let profile = probe_power_profile();
    POWER_CACHE_VAL.store(encode_profile(profile), Ordering::Relaxed);
    POWER_CACHE_AT_SECS.store(now, Ordering::Relaxed);
    profile
}

fn encode_profile(p: PowerProfile) -> u64 {
    match p {
        PowerProfile::Ac => 0,
        PowerProfile::Battery => 1,
        PowerProfile::LowPower => 2,
    }
}

fn decode_profile(v: u64) -> PowerProfile {
    match v {
        1 => PowerProfile::Battery,
        2 => PowerProfile::LowPower,
        _ => PowerProfile::Ac,
    }
}

/// Auto-refresh interval while the window is actively focused and visible.
/// Background auto-refresh is paused entirely when unfocused/occluded (focus-refresh handles return).
pub fn auto_refresh_interval(profile: PowerProfile) -> Duration {
    match profile {
        PowerProfile::Ac => AUTO_REFRESH_EVERY,
        PowerProfile::Battery => Duration::from_secs(5 * 60),
        PowerProfile::LowPower => Duration::from_secs(10 * 60),
    }
}

/// Speculative background warm-up budget: `(concurrency, max_prs)`.
pub fn warm_budget(profile: PowerProfile) -> (usize, usize) {
    match profile {
        PowerProfile::Ac => (WARM_CONCURRENCY, MAX_WARM_PRS),
        PowerProfile::Battery => (1, 5),
        PowerProfile::LowPower => (0, 0),
    }
}

/// Relative timestamp refresh interval while the window is visible (timestamps have 1m resolution).
pub fn clock_tick_interval(profile: PowerProfile) -> Duration {
    match profile {
        PowerProfile::Ac => Duration::from_secs(60),
        PowerProfile::Battery => Duration::from_secs(120),
        PowerProfile::LowPower => Duration::from_secs(180),
    }
}

#[cfg(target_os = "macos")]
fn probe_power_profile() -> PowerProfile {
    if is_low_power_mode_macos() {
        return PowerProfile::LowPower;
    }
    if is_on_battery_macos() {
        return PowerProfile::Battery;
    }
    PowerProfile::Ac
}

#[cfg(not(target_os = "macos"))]
fn probe_power_profile() -> PowerProfile {
    PowerProfile::Ac
}

#[cfg(target_os = "macos")]
fn is_low_power_mode_macos() -> bool {
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{class, msg_send};

    unsafe {
        let info: *mut AnyObject = msg_send![class!(NSProcessInfo), processInfo];
        if info.is_null() {
            return false;
        }
        let enabled: Bool = msg_send![info, isLowPowerModeEnabled];
        enabled.as_bool()
    }
}

#[cfg(target_os = "macos")]
fn is_on_battery_macos() -> bool {
    use std::ffi::{CStr, c_char, c_void};

    const CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOPSCopyPowerSourcesInfo() -> *const c_void;
        fn IOPSGetProvidingPowerSourceType(snapshot: *const c_void) -> *const c_void;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(cf: *const c_void);
        fn CFStringGetCString(
            the_string: *const c_void,
            buffer: *mut c_char,
            buffer_size: isize,
            encoding: u32,
        ) -> u8;
    }

    unsafe {
        let snapshot = IOPSCopyPowerSourcesInfo();
        if snapshot.is_null() {
            return false;
        }
        let mut on_battery = false;
        let source_type = IOPSGetProvidingPowerSourceType(snapshot);
        if !source_type.is_null() {
            let mut buf = [0 as c_char; 64];
            if CFStringGetCString(
                source_type,
                buf.as_mut_ptr(),
                buf.len() as isize,
                CF_STRING_ENCODING_UTF8,
            ) != 0
                && let Ok(s) = CStr::from_ptr(buf.as_ptr()).to_str()
            {
                on_battery = s == "Battery Power";
            }
        }
        CFRelease(snapshot);
        on_battery
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_power_profile_policies() {
        assert_eq!(auto_refresh_interval(PowerProfile::Ac), AUTO_REFRESH_EVERY);
        assert!(
            auto_refresh_interval(PowerProfile::Battery)
                > auto_refresh_interval(PowerProfile::Ac)
        );
        assert!(
            auto_refresh_interval(PowerProfile::LowPower)
                > auto_refresh_interval(PowerProfile::Battery)
        );

        assert_eq!(
            warm_budget(PowerProfile::Ac),
            (WARM_CONCURRENCY, MAX_WARM_PRS)
        );
        assert_eq!(warm_budget(PowerProfile::Battery), (1, 5));
        assert_eq!(warm_budget(PowerProfile::LowPower), (0, 0));

        assert!(clock_tick_interval(PowerProfile::Ac) >= Duration::from_secs(60));
        assert!(
            clock_tick_interval(PowerProfile::Battery) >= clock_tick_interval(PowerProfile::Ac)
        );
        assert!(
            clock_tick_interval(PowerProfile::LowPower)
                >= clock_tick_interval(PowerProfile::Battery)
        );
    }

    #[test]
    fn test_window_state_gates_caret_and_spinner() {
        set_window_state(true, true);
        note_user_input();
        assert_eq!(caret_mode(), CaretMode::Blink);
        assert!(should_animate_spinner());

        // Unfocused window hides caret (0 wakeups) while keeping visible spinner running
        set_window_state(false, true);
        assert_eq!(caret_mode(), CaretMode::Hidden);
        assert!(should_animate_spinner());

        // Occluded/hidden window stops both caret and spinner animations
        set_window_state(false, false);
        assert_eq!(caret_mode(), CaretMode::Hidden);
        assert!(!should_animate_spinner());

        // Restore default state for other tests in the process
        set_window_state(true, true);
    }

    #[test]
    fn test_probe_power_profile_does_not_crash() {
        let _ = current_power_profile();
    }
}
