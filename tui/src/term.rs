//! The terminal: startup queries, raw mode, input events, and drawing changed lines.

use std::io::{self, IsTerminal, Write};
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Once};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind,
};
use crossterm::terminal;

use crate::ansi;
use crate::app::Msg;
use crate::fatal;

/// A key press, named like "ctrl+k", "shift+tab", "enter" or the typed character.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Key {
    pub name: String,
    /// What the key types into a text field, if anything.
    pub text: Option<String>,
}

impl Key {
    pub fn named(name: &str) -> Key {
        Key {
            name: name.to_string(),
            text: None,
        }
    }

    pub fn typed(c: char) -> Key {
        Key {
            name: c.to_string(),
            text: Some(c.to_string()),
        }
    }

    /// Pasted text: goes into text fields but never matches a shortcut.
    pub fn paste(text: &str) -> Key {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        Key {
            name: "[paste]".to_string(),
            text: Some(sup_core::github::strip_controls(&text)),
        }
    }

    /// The typed text on one line, for single-line fields.
    pub fn line_text(&self) -> Option<String> {
        self.text.as_ref().map(|t| t.replace(['\n', '\t'], " "))
    }
}

fn key_from(ev: KeyEvent) -> Option<Key> {
    if ev.kind == KeyEventKind::Release {
        return None;
    }
    let ctrl = ev.modifiers.contains(KeyModifiers::CONTROL);
    let alt = ev.modifiers.contains(KeyModifiers::ALT);
    let shift = ev.modifiers.contains(KeyModifiers::SHIFT);
    let base = match ev.code {
        KeyCode::Char(c) if ctrl => {
            let name = format!("ctrl+{}", c.to_ascii_lowercase());
            return Some(Key::named(&if alt { format!("alt+{name}") } else { name }));
        }
        KeyCode::Char(c) if alt => return Some(Key::named(&format!("alt+{c}"))),
        KeyCode::Char(c) => return Some(Key::typed(c)),
        KeyCode::BackTab => return Some(Key::named("shift+tab")),
        KeyCode::Enter => "enter",
        KeyCode::Esc => "esc",
        KeyCode::Tab => "tab",
        KeyCode::Backspace => "backspace",
        KeyCode::Delete => "delete",
        KeyCode::Up => "up",
        KeyCode::Down => "down",
        KeyCode::Left => "left",
        KeyCode::Right => "right",
        KeyCode::Home => "home",
        KeyCode::End => "end",
        KeyCode::PageUp => "pgup",
        KeyCode::PageDown => "pgdown",
        _ => return None,
    };
    let mut name = String::new();
    for (on, prefix) in [(alt, "alt+"), (ctrl, "ctrl+"), (shift, "shift+")] {
        if on {
            name.push_str(prefix);
        }
    }
    Some(Key::named(&(name + base)))
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MouseKind {
    WheelUp,
    WheelDown,
    LeftPress,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Mouse {
    pub kind: MouseKind,
    pub x: usize,
    pub y: usize,
}

fn msg_from(ev: Event) -> Option<Msg> {
    match ev {
        Event::Key(k) => key_from(k).map(Msg::Key),
        Event::Paste(s) => Some(Msg::Key(Key::paste(&s))),
        Event::Resize(w, h) => Some(Msg::Resize(w as usize, h as usize)),
        Event::FocusGained => Some(Msg::Focus),
        Event::FocusLost => None,
        Event::Mouse(m) => {
            let kind = match m.kind {
                MouseEventKind::ScrollUp => MouseKind::WheelUp,
                MouseEventKind::ScrollDown => MouseKind::WheelDown,
                MouseEventKind::Down(MouseButton::Left) => MouseKind::LeftPress,
                _ => return None,
            };
            Some(Msg::Mouse(Mouse {
                kind,
                x: m.column as usize,
                y: m.row as usize,
            }))
        }
    }
}

static KILLED: AtomicBool = AtomicBool::new(false);
/// The write end of `watch_pipe`, for the signal handler.
static WAKE: AtomicI32 = AtomicI32::new(-1);

extern "C" fn on_signal(_: libc::c_int) {
    KILLED.store(true, Ordering::Relaxed);
    wake_watcher();
}

/// Async-signal-safe: an atomic load and a `write`.
pub fn wake_watcher() {
    let fd = WAKE.load(Ordering::Relaxed);
    if fd >= 0 {
        // SAFETY: writes one byte from a live buffer to a pipe that is never closed.
        unsafe { libc::write(fd, [0u8].as_ptr().cast(), 1) };
    }
}

/// crossterm reads a terminal that hung up over and over: end of file is not the
/// "would block" that ends its loop. So if ours is gone, this puts an empty pipe in
/// its place, which is. Nothing is left to restore.
fn mute_if_gone() {
    static MUTED: Once = Once::new();
    if !gone() {
        return;
    }
    MUTED.call_once(|| {
        let Ok((silent, writer)) = io::pipe() else {
            return;
        };
        // SAFETY: both change descriptors that are open.
        unsafe {
            libc::fcntl(silent.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK);
            libc::dup2(silent.as_raw_fd(), 0);
        }
        // With the writer gone it would read as the end of a file again.
        std::mem::forget(writer);
    });
}

/// Whether the terminal behind stdin has hung up. Asked afresh, macOS says so even
/// where a `poll` that was already waiting doesn't.
fn gone() -> bool {
    let mut fd = libc::pollfd {
        fd: 0,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one valid entry, and no wait.
    let ready = unsafe { libc::poll(&mut fd, 1, 0) };
    ready > 0 && fd.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0
}

/// Whether stdin is still a live terminal.
fn has_tty() -> bool {
    // isatty stays true on macOS after a terminal closes, and with no controlling terminal no SIGHUP comes.
    // SAFETY: isatty only inspects the descriptor.
    !gone() && unsafe { libc::isatty(0) == 1 }
}

/// A pipe that wakes the watcher thread; its read end, or -1 if there is none.
fn watch_pipe() -> libc::c_int {
    let mut fds = [-1; 2];
    // SAFETY: `pipe` fills the two descriptors, and `fcntl` only flags them.
    unsafe {
        if libc::pipe(fds.as_mut_ptr()) != 0 {
            return -1;
        }
        for fd in fds {
            libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
        }
    }
    WAKE.store(fds[1], Ordering::Relaxed);
    fds[0]
}

/// Sleeps until the terminal hangs up (`true`) or `pipe` has something to read.
fn hung_up(tty: libc::c_int, pipe: libc::c_int, queue: Option<libc::c_int>) -> bool {
    // macOS reports a hangup only when asked for it; Linux always does.
    let watched = queue.map_or((tty, libc::POLLHUP), |q| (q, libc::POLLIN));
    let mut fds = [watched, (pipe, libc::POLLIN)].map(|(fd, events)| libc::pollfd {
        fd,
        events,
        revents: 0,
    });
    // Without a pipe there is nothing to wake it, so look now and then.
    let timeout = if pipe < 0 { 100 } else { -1 };
    // SAFETY: two valid entries; `poll` skips negative descriptors.
    let n = unsafe { libc::poll(fds.as_mut_ptr(), 2, timeout) };
    if n > 0 && fds[1].revents != 0 {
        let mut byte = [0u8];
        // SAFETY: reads at most one byte into a one-byte buffer.
        unsafe { libc::read(pipe, byte.as_mut_ptr().cast(), 1) };
    }
    if n <= 0 || fds[0].revents == 0 {
        return false;
    }
    match queue {
        Some(q) => queued_eof(q),
        None => fds[0].revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0,
    }
}

/// A terminal that isn't our controlling one sends no `SIGHUP`, and once it has had
/// input macOS stops telling `poll` that it hung up. A `kqueue` still hears it.
#[cfg(target_os = "macos")]
fn hangup_queue(tty: libc::c_int) -> Option<libc::c_int> {
    // SAFETY: both only look up a session.
    if tty < 0 || unsafe { libc::tcgetsid(tty) == libc::getsid(0) } {
        return None;
    }
    let change = libc::kevent {
        ident: tty as libc::uintptr_t,
        filter: libc::EVFILT_READ,
        flags: libc::EV_ADD | libc::EV_CLEAR,
        fflags: 0,
        data: 0,
        udata: std::ptr::null_mut(),
    };
    // SAFETY: one valid change and no room for events; the queue lives as long as we do.
    unsafe {
        let queue = libc::kqueue();
        let added = libc::kevent(queue, &change, 1, std::ptr::null_mut(), 0, std::ptr::null());
        (added == 0).then_some(queue)
    }
}

/// Whether what woke the queue was the end of the terminal, not just input.
#[cfg(target_os = "macos")]
fn queued_eof(queue: libc::c_int) -> bool {
    let now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: room for the one event asked for; all zeroes is a valid `kevent`.
    unsafe {
        let mut event: libc::kevent = std::mem::zeroed();
        libc::kevent(queue, std::ptr::null(), 0, &mut event, 1, &now) == 1
            && event.flags & libc::EV_EOF != 0
    }
}

/// Elsewhere `poll` reports every hangup.
#[cfg(not(target_os = "macos"))]
fn hangup_queue(_tty: libc::c_int) -> Option<libc::c_int> {
    None
}

#[cfg(not(target_os = "macos"))]
fn queued_eof(_queue: libc::c_int) -> bool {
    false
}

/// Reads input on its own thread until stopped, so nothing competes with a
/// child process for stdin after the UI closes.
pub struct Input {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

/// The read end of `watch_pipe`.
static HEARD: AtomicI32 = AtomicI32::new(-1);

/// Takes over the signals that end the app, which from here quits the ordinary way. Call
/// before touching the terminal: the default action would leave it as it then is.
pub fn catch_signals() {
    fatal::arm();
    // Before the handlers, so no signal goes unheard.
    HEARD.store(watch_pipe(), Ordering::Relaxed);
    for sig in [libc::SIGTERM, libc::SIGHUP, libc::SIGINT] {
        let handler: extern "C" fn(libc::c_int) = on_signal;
        // SAFETY: the handler only stores to an atomic and writes to a pipe.
        unsafe { libc::signal(sig, handler as libc::sighandler_t) };
    }
}

/// Call once the terminal is back: the checkout and any last requests run after the UI,
/// and ctrl+c should end them.
pub fn release_signals() {
    for sig in [libc::SIGTERM, libc::SIGHUP, libc::SIGINT] {
        // SAFETY: restores the default action.
        unsafe { libc::signal(sig, libc::SIG_DFL) };
    }
}

impl Input {
    pub fn start(tx: Sender<Msg>) -> Input {
        let pipe = HEARD.load(Ordering::Relaxed);
        let stop = Arc::new(AtomicBool::new(false));
        // On its own thread: crossterm's read never returns once the terminal is gone.
        let (stopped, quit) = (stop.clone(), tx.clone());
        let tty = if has_tty() { 0 } else { -1 };
        std::thread::spawn(move || {
            let queue = hangup_queue(tty);
            while !stopped.load(Ordering::Relaxed) {
                if fatal::RESUMED.swap(false, Ordering::AcqRel) {
                    let _ = quit.send(Msg::Resumed);
                }
                if KILLED.load(Ordering::Relaxed) || hung_up(tty, pipe, queue) {
                    // Now, so nothing spins while the UI closes or a last request runs.
                    mute_if_gone();
                    let _ = quit.send(Msg::Quit);
                    return;
                }
            }
        });
        let stopped = stop.clone();
        let thread = std::thread::spawn(move || {
            while !stopped.load(Ordering::Relaxed) {
                // Blocks until a key or a resize; `stop` sends itself the latter.
                let msg = crossterm::event::read().map(msg_from);
                if stopped.load(Ordering::Relaxed) {
                    return;
                }
                match msg {
                    Ok(Some(m)) => {
                        if tx.send(m).is_err() {
                            return;
                        }
                    }
                    Ok(None) => {}
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    // The terminal went away.
                    Err(_) => {
                        let _ = tx.send(Msg::Quit);
                        return;
                    }
                }
            }
        });
        Input {
            stop,
            thread: Some(thread),
        }
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        wake_watcher();
        if let Some(t) = self.thread.take() {
            // A resize signal ends its read, unless the terminal is gone. Repeated
            // in case the thread hadn't started listening yet.
            let give_up = Instant::now() + Duration::from_millis(500);
            while !t.is_finished() && Instant::now() < give_up {
                // The terminal may be gone without the watcher having heard.
                mute_if_gone();
                // SAFETY: SIGWINCH is ignored unless something is listening.
                unsafe { libc::raise(libc::SIGWINCH) };
                std::thread::sleep(Duration::from_millis(2));
            }
        }
    }
}

/// What the terminal said about itself before the UI took over.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Caps {
    pub kitty: bool,
    pub cell_px: (u32, u32),
    pub light: bool,
    /// Grapheme clustering (mode 2027) exists but is off, so we switch it on.
    pub grapheme_mode: bool,
}

/// Asks everything in one round trip. Every terminal answers the last query
/// (device attributes), so the replies are complete once that arrives.
pub fn query_caps(env: impl Fn(&str) -> String) -> Caps {
    let term = env("TERM");
    let images = env("SUP_IMAGES");
    let reply = if term == "dumb" || !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        String::new()
    } else {
        ask(
            "\x1b]11;?\x1b\\\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\\x1b[16t\x1b[?2027$p\x1b[c",
            Duration::from_millis(1000),
        )
        .unwrap_or_default()
    };
    let mut caps = parse_caps(&reply, &env("COLORFGBG"));
    if caps.cell_px == (0, 0) {
        caps.cell_px = match terminal::window_size() {
            Ok(s) if s.columns > 0 && s.width >= s.columns && s.rows > 0 && s.height >= s.rows => {
                ((s.width / s.columns) as u32, (s.height / s.rows) as u32)
            }
            _ => (10, 20),
        };
    }
    match images.as_str() {
        "kitty" => caps.kitty = true,
        "blocks" => caps.kitty = false,
        // WezTerm answers the graphics query but doesn't support placeholders.
        _ if env("TERM_PROGRAM").eq_ignore_ascii_case("WezTerm") => caps.kitty = false,
        _ => {}
    }
    caps
}

fn between<'a>(s: &'a str, start: &str, end: &[char]) -> Option<&'a str> {
    let rest = &s[s.find(start)? + start.len()..];
    Some(&rest[..rest.find(end)?])
}

fn parse_caps(reply: &str, colorfgbg: &str) -> Caps {
    let light = match between(reply, "]11;rgb:", &['\x07', '\x1b']).and_then(parse_rgb) {
        Some((r, g, b)) => (r.max(g).max(b) + r.min(g).min(b)) / 2.0 >= 0.5,
        // rxvt-style "foreground;background" palette indexes.
        None => colorfgbg
            .rsplit(';')
            .next()
            .and_then(|b| b.parse::<u8>().ok())
            .is_some_and(|b| b == 7 || (9..=15).contains(&b)),
    };
    let cell_px = between(reply, "\x1b[6;", &['t'])
        .and_then(|s| s.split_once(';'))
        .and_then(|(h, w)| Some((w.parse().ok()?, h.parse().ok()?)))
        .filter(|&(w, h): &(u32, u32)| w > 0 && h > 0)
        .unwrap_or((0, 0));
    Caps {
        kitty: reply.contains("_Gi=31;OK"),
        cell_px,
        light,
        grapheme_mode: reply.contains("\x1b[?2027;2$y"),
    }
}

/// "ffff/ffff/ffff", one to four hex digits each, as 0..=1.
fn parse_rgb(s: &str) -> Option<(f64, f64, f64)> {
    let mut it = s.split('/').map(|h| {
        let v = u32::from_str_radix(h, 16).ok()?;
        (1..=4)
            .contains(&h.len())
            .then(|| v as f64 / ((1u32 << (4 * h.len())) - 1) as f64)
    });
    Some((it.next()??, it.next()??, it.next()??))
}

fn has_da1(buf: &str) -> bool {
    let mut rest = buf;
    while let Some(i) = rest.find("\x1b[?") {
        rest = &rest[i + 3..];
        let end = rest.find(|c: char| !c.is_ascii_digit() && c != ';');
        if end.is_some_and(|e| rest[e..].starts_with('c')) {
            return true;
        }
    }
    false
}

/// Writes `query` and reads until the device attributes reply or `timeout`.
fn ask(query: &str, timeout: Duration) -> io::Result<String> {
    terminal::enable_raw_mode()?;
    let reply = read_reply(query, timeout);
    terminal::disable_raw_mode()?;
    reply
}

fn read_reply(query: &str, timeout: Duration) -> io::Result<String> {
    let mut out = io::stdout();
    out.write_all(query.as_bytes())?;
    out.flush()?;
    let fd = io::stdin().as_raw_fd();
    let deadline = Instant::now() + timeout;
    let mut buf = Vec::new();
    while !has_da1(&String::from_utf8_lossy(&buf)) {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd, and a buffer of the length given.
        let n = unsafe { libc::poll(&mut pfd, 1, left.as_millis().max(1) as libc::c_int) };
        if n <= 0 {
            continue;
        }
        let mut tmp = [0u8; 1024];
        let r = unsafe { libc::read(fd, tmp.as_mut_ptr().cast(), tmp.len()) };
        if r <= 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..r as usize]);
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

pub const ENTER: &str = "\x1b[?1049h\x1b[2J\x1b[?25l\x1b[?1002h\x1b[?1006h\x1b[?1004h\x1b[?2004h";
pub const LEAVE: &str = "\x1b[?2004l\x1b[?1004l\x1b[?1006l\x1b[?1002l\x1b[0m\x1b[?25h\x1b[?1049l";

pub const GRAPHEMES_ON: &str = "\x1b[?2027h";
pub const GRAPHEMES_OFF: &str = "\x1b[?2027l";
pub static GRAPHEMES: AtomicBool = AtomicBool::new(false);

/// Puts the terminal back; also runs from the panic hook, so it must be safe to call twice.
fn restore() {
    let mut out = io::stdout();
    if let Some(seq) = crate::kitty::free_all_sequence() {
        let _ = out.write_all(seq.as_bytes());
    }
    let _ = out.write_all(LEAVE.as_bytes());
    if GRAPHEMES.swap(false, Ordering::Relaxed) {
        let _ = out.write_all(GRAPHEMES_OFF.as_bytes());
    }
    let _ = out.flush();
    let _ = terminal::disable_raw_mode();
    fatal::disarm();
}

/// The alternate screen; remembers what's on it so only changed lines are sent.
pub struct Screen {
    shown: Vec<String>,
    width: usize,
    height: usize,
}

impl Drop for Screen {
    fn drop(&mut self) {
        restore();
    }
}

impl Screen {
    pub fn open(caps: &Caps) -> io::Result<Screen> {
        terminal::enable_raw_mode()?;
        let default_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore();
            default_hook(info);
            // A worker's panic would otherwise leave the app running without its screen.
            if std::thread::current().name() != Some("main") {
                std::process::exit(101);
            }
        }));
        // Made first, so its drop restores the terminal if a step below fails.
        let mut screen = Screen {
            shown: Vec::new(),
            width: 0,
            height: 0,
        };
        let mut out = io::stdout();
        fatal::took_screen();
        out.write_all(ENTER.as_bytes())?;
        if caps.grapheme_mode {
            GRAPHEMES.store(true, Ordering::Relaxed);
            out.write_all(GRAPHEMES_ON.as_bytes())?;
        }
        out.flush()?;
        let (w, h) = terminal::size()?;
        screen.resize(w as usize, h as usize);
        Ok(screen)
    }

    pub fn size(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    /// Forgets what's on screen; a resize reflows it.
    pub fn resize(&mut self, w: usize, h: usize) {
        self.width = w;
        self.height = h;
        self.shown.clear();
    }

    /// Draws `rows`, preceded by `prelude` (image data, which takes no space).
    pub fn draw(&mut self, prelude: &str, rows: Vec<String>) -> io::Result<()> {
        let frame = self.frame(rows);
        if prelude.is_empty() && frame.is_empty() {
            return Ok(());
        }
        let mut out = io::stdout().lock();
        // Synchronized output, so a half-drawn frame never shows.
        out.write_all(b"\x1b[?2026h")?;
        out.write_all(prelude.as_bytes())?;
        out.write_all(frame.as_bytes())?;
        out.write_all(b"\x1b[?2026l")?;
        out.flush()
    }

    fn frame(&mut self, mut rows: Vec<String>) -> String {
        // Too tall for the screen: keep the bottom, where the prompts are.
        if rows.len() > self.height {
            rows.drain(..rows.len() - self.height);
        }
        let mut out = String::new();
        if self.shown.is_empty() {
            out.push_str("\x1b[0m\x1b[2J");
            self.shown = vec![String::new(); self.height];
        }
        rows.resize(self.height, String::new());
        for (i, row) in rows.into_iter().enumerate() {
            // What is shown has been through the steps below, which leave it as it is.
            if self.shown[i] == row {
                continue;
            }
            // GitHub text may hold a line break where one line is expected.
            let row = if row.bytes().any(|b| matches!(b, b'\n' | b'\r' | b'\t')) {
                row.replace(['\n', '\r', '\t'], " ")
            } else {
                row
            };
            let row = if ansi::width(&row) > self.width {
                ansi::truncate(&row, self.width, "")
            } else {
                row
            };
            let row = without_blank_tail(row);
            if self.shown[i] == row {
                continue;
            }
            push_changes(&mut out, i + 1, self.width, &self.shown[i], &row);
            self.shown[i] = row;
        }
        out
    }
}

const RESET: &str = "\x1b[0m";

/// `row` without trailing blanks that no style colours: erasing to the end of the line does the same.
fn without_blank_tail(mut row: String) -> String {
    let kept = row.strip_suffix(RESET).unwrap_or(&row);
    let end = kept.bytes().rposition(|b| b != b' ').map_or(0, |i| i + 1);
    let text = &kept[..end];
    // Fewer blanks than the erase takes are cheaper written.
    if kept.len() - text.len() > 3 && !style_is_open(text) {
        row.truncate(text.len());
    }
    row
}

/// Part of a row from one style reset to the next, so it depends on nothing before.
#[derive(Clone, Copy, PartialEq)]
struct Piece<'a> {
    /// Its first column, while the terminal is sure to agree on it.
    column: Option<usize>,
    /// Its width, when the terminal is sure to agree on that too.
    width: Option<usize>,
    text: &'a str,
}

/// Cuts `row` before each reset, reading each byte once.
fn pieces(row: &str) -> impl Iterator<Item = Piece<'_>> {
    let mut rest = row;
    let mut column = Some(1);
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let b = rest.as_bytes();
        let (mut at, mut width, mut certain) = (0, 0, true);
        while at < b.len() {
            match b[at] {
                0x20..0x7f => {
                    let run = 1 + ansi::plain_prefix(&b[at + 1..]);
                    width += run;
                    at += run;
                    continue;
                }
                0x1b if b[at..].starts_with(RESET.as_bytes()) && at > 0 => break,
                0x1b if b.get(at + 1) == Some(&b'[') => {
                    at += 2;
                    while b.get(at).is_some_and(|b| !(0x40..0x7f).contains(b)) {
                        at += 1;
                    }
                }
                // Box drawing, blocks and `…` are one column everywhere; emoji,
                // links and the rest are not certain.
                0xe2 if matches!(b.get(at + 1..at + 3), Some([0x94..=0x96, _] | [0x80, 0xa6])) => {
                    width += 1;
                    at += 2;
                }
                _ => certain = false,
            }
            at += 1;
        }
        let (text, after) = rest.split_at(at.min(b.len()));
        rest = after;
        let piece = Piece {
            column,
            width: certain.then_some(width),
            text,
        };
        column = column.filter(|_| certain).map(|c| c + width);
        Some(piece)
    })
}

/// Writes what turns screen row `y`, showing `old`, into `new`: the pieces that differ.
fn push_changes(out: &mut String, y: usize, width: usize, old: &str, new: &str) {
    /// Unchanged bytes worth a cursor move of up to six.
    const WORTH_SKIPPING: usize = 8;
    let mut before = pieces(old).peekable();
    // The bytes of `new` waiting to be written, and the column they start at.
    let (mut from, mut to, mut from_column) = (0, 0, 1);
    let (mut skipped, mut skipped_column) = (0, 1);
    let mut moved = false;
    let mut at = 0;
    let mut end_column = Some(1);
    let mut last = None;
    let mut write = |out: &mut String, column: usize, text: &str| {
        if moved {
            out.push_str(&format!("\x1b[{column}G"));
        } else {
            out.push_str(&format!("\x1b[{y};{column}H"));
            moved = true;
        }
        push_without_restyles(out, text);
    };
    for piece in pieces(new) {
        let column = piece.column;
        end_column = column.zip(piece.width).map(|(c, w)| c + w);
        let same = end_column.is_some() && {
            // Skip what ends before it, and empty pieces that share its column.
            while let Some(old) = before.next_if(|old| {
                old.column.zip(column).is_some_and(|(o, c)| {
                    o < c || (o == c && old.width == Some(0) && *old != piece)
                })
            }) {
                last = Some(old);
            }
            let found = before.next_if_eq(&piece);
            last = found.or(last);
            found.is_some()
        };
        let piece = piece.text;
        if same {
            if skipped == 0 {
                skipped_column = column.unwrap_or(1);
            }
            skipped += piece.len();
        } else {
            if skipped > WORTH_SKIPPING {
                if to > from {
                    write(out, from_column, &new[from..to]);
                }
                (from, from_column) = (at, column.unwrap_or(1));
            } else if skipped > 0 && to == from {
                (from, from_column) = (at - skipped, skipped_column);
            } else if to == from {
                (from, from_column) = (at, column.unwrap_or(1));
            }
            skipped = 0;
            to = at + piece.len();
        }
        at += piece.len();
    }
    if to > from {
        write(out, from_column, &new[from..to]);
    }
    // Erasing after a full row would wipe its last cell.
    let shorter = match (before.last().or(last), end_column) {
        (None, _) => false,
        (Some(old), Some(end)) => old.column.zip(old.width).is_none_or(|(c, w)| c + w > end),
        _ => true,
    };
    let end = end_column.unwrap_or_else(|| ansi::width(new) + 1);
    let erase = shorter && end <= width;
    if erase && (to != new.len() || to == from) {
        write(out, end, "");
    }
    if style_is_open(out) {
        out.push_str(RESET);
    }
    if erase {
        out.push_str("\x1b[K");
    }
}

/// Whether the last style written is not a reset.
fn style_is_open(out: &str) -> bool {
    let b = out.as_bytes();
    // A byte search from the end: every changed row asks, and most end in a style.
    memchr::memrchr_iter(b'\x1b', b)
        .find_map(|at| {
            let params = b[at + 1..].strip_prefix(b"[")?;
            let end = params
                .iter()
                .position(|c| !matches!(c, b'0'..=b'9' | b';'))?;
            (params[end] == b'm').then(|| &out[at..at + end + 3] != RESET)
        })
        .unwrap_or(false)
}

/// Appends `row`, leaving out a reset that is followed by the style already in force.
fn push_without_restyles(out: &mut String, row: &str) {
    // The one style set since the last reset, if that is all that was set.
    let mut active = "";
    let mut after_reset = false;
    let mut kept = 0;
    let mut reset_at = 0;
    for at in memchr::memchr_iter(b'\x1b', row.as_bytes()) {
        let rest = &row[at..];
        let style = rest
            .strip_prefix("\x1b[")
            .and_then(|r| r.find(|c: char| !matches!(c, '0'..='9' | ';')))
            .filter(|&n| rest.as_bytes()[2 + n] == b'm')
            .map(|n| &rest[..n + 3]);
        match style {
            Some(RESET) => (after_reset, reset_at) = (true, at),
            // Text between the reset and the style would show unstyled.
            Some(style) if after_reset && at == reset_at + RESET.len() => {
                if style == active && !rest[style.len()..].starts_with("\x1b[") {
                    out.push_str(&row[kept..reset_at]);
                    kept = at + style.len();
                } else {
                    // One sequence for both: `ESC[0;...m`.
                    out.push_str(&row[kept..reset_at]);
                    out.push_str("\x1b[0;");
                    kept = at + 2;
                }
                active = if rest[style.len()..].starts_with("\x1b[") {
                    ""
                } else {
                    style
                };
                after_reset = false;
            }
            // Anything else leaves the state unknown.
            _ => (active, after_reset) = ("", false),
        }
    }
    out.push_str(&row[kept..]);
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_the_pieces_that_differ_are_sent() {
        let diff = |old: &str, new: &str| {
            let mut out = String::new();
            super::push_changes(&mut out, 2, 40, old, new);
            out
        };
        let row = |mid: &str, tail: &str| {
            format!("\x1b[0m\x1b[31mleft side\x1b[0m{mid}\x1b[0m\x1b[32mright side{tail}\x1b[0m")
        };
        // The middle alone, with the unchanged sides skipped.
        assert_eq!(diff(&row("ab", ""), &row("cd", "")), "\x1b[2;10H\x1b[0mcd");
        // A second change is reached by column.
        assert_eq!(
            diff(&row("ab", ""), &row("cd", "!")),
            "\x1b[2;10H\x1b[0mcd\x1b[0;32mright side!\x1b[0m"
        );
        // A shorter row is erased past its new end.
        assert_eq!(
            diff(&row("ab", "!!"), &row("ab", "")),
            "\x1b[2;12H\x1b[0;32mright side\x1b[0m\x1b[K"
        );
        // Past a character of uncertain width nothing is skipped.
        let out = diff(&row("🚀", ""), &row("🚀", "?"));
        assert!(out.contains("right side?") && out.contains("🚀"), "{out:?}");
    }

    #[test]
    fn redrawing_changes_matches_drawing_from_scratch() {
        const WIDTH: usize = 24;
        // A one-row terminal: cells of (char, style), for the sequences a frame holds.
        fn apply(cells: &mut [(char, String)], out: &str) {
            let (mut x, mut style) = (0, String::new());
            let mut chars = out.chars();
            while let Some(c) = chars.next() {
                if c != '\x1b' {
                    cells[x] = (c, style.clone());
                    x += 1;
                    continue;
                }
                chars.next();
                let mut arg = String::new();
                let end = chars.by_ref().find(|&c| {
                    arg.push(c);
                    c.is_ascii_alphabetic()
                });
                arg.pop();
                match end.unwrap() {
                    'm' if arg == "0" => style.clear(),
                    'm' => match arg.strip_prefix("0;") {
                        Some(rest) => style = rest.into(),
                        None if style.is_empty() => style = arg,
                        None => style = format!("{style};{arg}"),
                    },
                    'H' => x = arg.split(';').nth(1).unwrap().parse::<usize>().unwrap() - 1,
                    'G' => x = arg.parse::<usize>().unwrap() - 1,
                    'K' => cells[x..].fill((' ', style.clone())),
                    other => panic!("{other}"),
                }
            }
            assert!(style.is_empty(), "left a style open: {out:?}");
        }
        let atoms = ["a", "b", " ", "──", "…", "longer text here", "é", ""];
        let styles = ["", "\x1b[31m", "\x1b[1m", "\x1b[48;5;7m"];
        let mut seed = 1u64;
        let mut next = move |n: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            (seed >> 33) as usize % n
        };
        let mut row = move || {
            let mut row = String::new();
            for _ in 0..next(7) {
                let (style, atom) = (styles[next(4)], atoms[next(8)]);
                row += &match style {
                    "" => atom.to_string(),
                    style => format!("{style}{atom}\x1b[0m"),
                };
            }
            ansi::truncate(&row, WIDTH, "")
        };
        let blank = || vec![(' ', String::new()); WIDTH];
        let mut old = String::new();
        let mut screen = blank();
        for _ in 0..20_000 {
            let new = row();
            let mut out = String::new();
            push_changes(&mut out, 1, WIDTH, &old, &new);
            apply(&mut screen, &out);
            let mut want = blank();
            apply(&mut want, &format!("{new}\x1b[0m"));
            // `é` is past what is certain, so it takes the erasing path.
            assert_eq!(screen, want, "{old:?} -> {new:?} sent {out:?}");
            old = new;
        }
    }

    #[test]
    fn repeated_styles_are_not_sent_again() {
        let squeeze = |row: &str| {
            let mut out = String::new();
            super::push_without_restyles(&mut out, row);
            out
        };
        assert_eq!(
            squeeze("\x1b[0m\x1b[31ma\x1b[0m\x1b[31mb\x1b[0m\x1b[32mc\x1b[0m"),
            "\x1b[0;31mab\x1b[0;32mc\x1b[0m"
        );
        // A plain gap, a second style or another sequence keeps both.
        // A second style or another sequence keeps both, as one.
        for (row, sent) in [
            ("\x1b[31ma\x1b[0m \x1b[31mb", "\x1b[31ma\x1b[0m \x1b[31mb"),
            (
                "\x1b[31ma\x1b[1mb\x1b[0m\x1b[31mc",
                "\x1b[31ma\x1b[1mb\x1b[0;31mc",
            ),
            (
                "\x1b[31ma\x1b[0m\x1b[31m\x1b[1mc",
                "\x1b[31ma\x1b[0;31m\x1b[1mc",
            ),
            (
                "\x1b[31ma\x1b]8;;u\x1b\\\x1b[0m\x1b[31mb",
                "\x1b[31ma\x1b]8;;u\x1b\\\x1b[0;31mb",
            ),
        ] {
            assert_eq!(squeeze(row), sent);
        }
    }

    use super::*;

    #[test]
    fn names_keys_like_the_docs() {
        let k = |code, m| key_from(KeyEvent::new(code, m)).unwrap().name;
        assert_eq!(k(KeyCode::Char('k'), KeyModifiers::CONTROL), "ctrl+k");
        assert_eq!(k(KeyCode::BackTab, KeyModifiers::SHIFT), "shift+tab");
        assert_eq!(k(KeyCode::Char('A'), KeyModifiers::SHIFT), "A");
        assert_eq!(k(KeyCode::Char(' '), KeyModifiers::NONE), " ");
        assert_eq!(k(KeyCode::Enter, KeyModifiers::ALT), "alt+enter");
        assert_eq!(k(KeyCode::Left, KeyModifiers::ALT), "alt+left");
    }

    #[test]
    fn pastes_never_act_as_shortcuts() {
        let p = Key::paste("q\r\n\x1b[31mred");
        assert_eq!(p.name, "[paste]");
        assert_eq!(p.text.as_deref(), Some("q\n[31mred"));
        assert_eq!(p.line_text().as_deref(), Some("q [31mred"));
    }

    #[test]
    fn reads_terminal_replies() {
        let c = parse_caps(
            "\x1b]11;rgb:ffff/ffff/ffff\x1b\\\x1b_Gi=31;OK\x1b\\\x1b[6;34;16t\x1b[?2027;2$y\x1b[?62;4c",
            "",
        );
        assert_eq!(
            c,
            Caps {
                kitty: true,
                cell_px: (16, 34),
                light: true,
                grapheme_mode: true
            }
        );
        let c = parse_caps("\x1b]11;rgb:1e/1e/1e\x07\x1b[?1;2c", "0;15");
        assert!(!c.light && !c.kitty && !c.grapheme_mode);
        assert!(parse_caps("", "0;15").light);
        assert!(!parse_caps("", "15;0").light);
        assert!(has_da1("junk\x1b[?2027;0$y\x1b[?62;22c"));
        assert!(!has_da1("\x1b[?2027;0$y"));
    }

    #[test]
    fn frames_send_only_changed_lines() {
        let mut s = Screen {
            shown: Vec::new(),
            width: 5,
            height: 3,
        };
        let first = s.frame(vec!["one".into(), "wide row".into()]);
        assert!(first.starts_with("\x1b[0m\x1b[2J"));
        // Nothing to erase on a cleared screen.
        assert!(first.ends_with("\x1b[1;1Hone\x1b[2;1Hwide "), "{first:?}");
        assert_eq!(s.frame(vec!["one".into(), "wide row".into()]), "");
        assert_eq!(
            s.frame(vec!["two".into(), "wide row".into()]),
            "\x1b[1;1Htwo"
        );
        // A shorter row erases what is left of the longer one.
        assert_eq!(
            s.frame(vec!["to".into(), "wide row".into()]),
            "\x1b[1;1Hto\x1b[K"
        );
        // Four rows in three: the first is dropped.
        let f = s.frame(vec!["a".into(), "b".into(), "c".into(), "d".into()]);
        assert!(!f.contains("Ha") && f.contains("\x1b[3;1Hd"));
        let f = s.frame(vec!["a\r\nb".into()]);
        assert!(f.contains("a  b") && !f.contains(['\r', '\n']));
    }

    #[test]
    fn blank_tails_are_erased_unless_a_style_colours_them() {
        let trimmed = |row: &str| without_blank_tail(row.to_string());
        assert_eq!(trimmed("ab      "), "ab");
        assert_eq!(
            trimmed("\x1b[31mab\x1b[0m      \x1b[0m"),
            "\x1b[31mab\x1b[0m"
        );
        assert_eq!(trimmed("        "), "");
        for kept in ["ab   ", "\x1b[44mab      \x1b[0m", "\x1b[7m      "] {
            assert_eq!(trimmed(kept), kept);
        }
    }
}
