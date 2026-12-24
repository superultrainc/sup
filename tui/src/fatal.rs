//! Puts the terminal back when a signal is about to end or stop the process, and
//! takes it again on the way back. Handlers here do only async-signal-safe work.

use std::mem::MaybeUninit;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicPtr, Ordering};

use crate::{images, kitty, term};

/// Signals that end the process by default and can be caught, past those the UI quits on.
const FATAL: [libc::c_int; 7] = [
    libc::SIGQUIT,
    libc::SIGABRT,
    libc::SIGSEGV,
    libc::SIGBUS,
    libc::SIGILL,
    libc::SIGFPE,
    libc::SIGTRAP,
];

/// Whether the terminal's settings are ours to put back.
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// Whether the alternate screen and its modes are on too.
static SCREEN: AtomicBool = AtomicBool::new(false);
/// Set when the process was continued and the screen needs drawing again.
pub static RESUMED: AtomicBool = AtomicBool::new(false);
static TTY: AtomicI32 = AtomicI32::new(0);
/// The terminal's settings from before raw mode; leaked, as a handler may read it any time.
static COOKED: AtomicPtr<libc::termios> = AtomicPtr::new(std::ptr::null_mut());
/// What each of `FATAL` did before, such as std's stack overflow report.
static PREVIOUS: OnceLock<[libc::sigaction; FATAL.len()]> = OnceLock::new();

/// The screen is about to be taken over.
pub fn took_screen() {
    SCREEN.store(true, Ordering::Release);
}

/// Call before raw mode, so the settings saved are the ones to go back to.
pub fn arm() {
    // SAFETY: plain queries and an open of the controlling terminal.
    unsafe {
        // The descriptor crossterm sets raw mode on.
        if libc::isatty(0) != 1 {
            let tty = libc::open(c"/dev/tty".as_ptr(), libc::O_RDWR | libc::O_CLOEXEC);
            TTY.store(tty, Ordering::Relaxed);
        }
        let mut now = MaybeUninit::<libc::termios>::uninit();
        if libc::tcgetattr(TTY.load(Ordering::Relaxed), now.as_mut_ptr()) == 0 {
            let now = Box::into_raw(Box::new(now.assume_init()));
            COOKED.store(now, Ordering::Release);
        }
    }
    install();
    ACTIVE.store(true, Ordering::Release);
}

/// The screen has been put back the ordinary way.
pub fn disarm() {
    SCREEN.store(false, Ordering::Release);
    ACTIVE.store(false, Ordering::Release);
}

fn install() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let previous = PREVIOUS.get_or_init(|| FATAL.map(current));
        for (sig, was) in FATAL.into_iter().zip(previous) {
            if was.sa_sigaction != libc::SIG_IGN {
                handle(sig, on_fatal as *const () as usize, libc::SA_ONSTACK);
            }
        }
        // A shell without job control ignores it, and so should we.
        if current(libc::SIGTSTP).sa_sigaction != libc::SIG_IGN {
            handle(
                libc::SIGTSTP,
                on_stop as *const () as usize,
                libc::SA_RESTART,
            );
        }
    });
}

fn current(sig: libc::c_int) -> libc::sigaction {
    // SAFETY: a null new action only reads the old one into a zeroed struct.
    unsafe {
        let mut was: libc::sigaction = std::mem::zeroed();
        libc::sigaction(sig, std::ptr::null(), &mut was);
        was
    }
}

fn handle(sig: libc::c_int, handler: usize, flags: libc::c_int) {
    // SAFETY: `handler` takes the three arguments `SA_SIGINFO` passes.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = handler;
        action.sa_flags = flags | libc::SA_SIGINFO;
        libc::sigemptyset(&mut action.sa_mask);
        libc::sigaction(sig, &action, std::ptr::null_mut());
    }
}

fn write(seq: &str) {
    // SAFETY: a buffer of the length given.
    unsafe { libc::write(1, seq.as_ptr().cast(), seq.len()) };
}

fn put_back() {
    if SCREEN.load(Ordering::Acquire) {
        leave_screen();
    }
    let cooked = COOKED.load(Ordering::Acquire);
    if !cooked.is_null() {
        // SAFETY: set once from a whole struct and never freed.
        unsafe { libc::tcsetattr(TTY.load(Ordering::Relaxed), libc::TCSANOW, cooked) };
    }
}

fn leave_screen() {
    // Ends a sequence or a synchronized frame cut off half way.
    write("\x1b\\\x1b[?2026l");
    if images::kitty_enabled() && kitty::SENT.load(Ordering::Relaxed) {
        write(kitty::FREE_ALL);
    }
    write(term::LEAVE);
    if term::GRAPHEMES.load(Ordering::Relaxed) {
        write(term::GRAPHEMES_OFF);
    }
}

extern "C" fn on_fatal(sig: libc::c_int, info: *mut libc::siginfo_t, context: *mut libc::c_void) {
    if ACTIVE.swap(false, Ordering::AcqRel) {
        put_back();
    }
    let was = FATAL
        .iter()
        .position(|&s| s == sig)
        .and_then(|i| PREVIOUS.get().map(|p| p[i]));
    if let Some(was) = was
        && was.sa_sigaction != libc::SIG_DFL
        && was.sa_flags & libc::SA_SIGINFO != 0
    {
        type Handler = extern "C" fn(libc::c_int, *mut libc::siginfo_t, *mut libc::c_void);
        // std's reports a stack overflow and aborts; otherwise it just returns.
        // SAFETY: installed with `SA_SIGINFO`, so it has this signature.
        let was: Handler = unsafe { std::mem::transmute(was.sa_sigaction) };
        was(sig, info, context);
    }
    // Delivered when this returns, so the exit status is what it would have been.
    // SAFETY: both are async-signal-safe.
    unsafe {
        libc::signal(sig, libc::SIG_DFL);
        libc::raise(sig);
    }
}

extern "C" fn on_stop(sig: libc::c_int, _: *mut libc::siginfo_t, _: *mut libc::c_void) {
    let taken = ACTIVE.load(Ordering::Acquire);
    let tty = TTY.load(Ordering::Relaxed);
    let mut raw = MaybeUninit::<libc::termios>::uninit();
    // SAFETY: only async-signal-safe calls, on locals that are filled before use.
    unsafe {
        let saved = taken && libc::tcgetattr(tty, raw.as_mut_ptr()) == 0;
        if taken {
            put_back();
        }
        let mut this: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut this);
        libc::sigaddset(&mut this, sig);
        libc::signal(sig, libc::SIG_DFL);
        libc::raise(sig);
        // Stops here until continued.
        libc::pthread_sigmask(libc::SIG_UNBLOCK, &this, std::ptr::null_mut());
        handle(sig, on_stop as *const () as usize, libc::SA_RESTART);
        if saved {
            libc::tcsetattr(tty, libc::TCSANOW, raw.as_ptr());
        }
    }
    if SCREEN.load(Ordering::Acquire) {
        write(term::ENTER);
        if term::GRAPHEMES.load(Ordering::Relaxed) {
            write(term::GRAPHEMES_ON);
        }
        RESUMED.store(true, Ordering::Release);
        term::wake_watcher();
    }
}
