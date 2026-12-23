//! The terminal: startup queries, raw mode, input events, and drawing changed lines.

use std::io::{self, IsTerminal, Write};
use std::os::fd::AsRawFd;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind,
};
use crossterm::terminal;

use crate::ansi;
use crate::app::Msg;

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

extern "C" fn on_signal(_: libc::c_int) {
    KILLED.store(true, Ordering::Relaxed);
}

/// Whether stdin is still a live terminal.
fn has_tty() -> bool {
    // isatty stays true on macOS after a terminal closes, and with no controlling terminal no SIGHUP comes.
    let mut fd = libc::pollfd {
        fd: 0,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: both calls only inspect the descriptor; `fd` outlives the poll.
    let gone = unsafe { libc::poll(&mut fd, 1, 0) } > 0
        && fd.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0;
    !gone && unsafe { libc::isatty(0) == 1 }
}

/// Reads input on its own thread until stopped, so nothing competes with a
/// child process for stdin after the UI closes.
pub struct Input {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Input {
    pub fn start(tx: Sender<Msg>) -> Input {
        for sig in [libc::SIGTERM, libc::SIGHUP, libc::SIGINT] {
            let handler: extern "C" fn(libc::c_int) = on_signal;
            // SAFETY: the handler only stores to an atomic.
            unsafe { libc::signal(sig, handler as libc::sighandler_t) };
        }
        let stop = Arc::new(AtomicBool::new(false));
        // On its own thread: crossterm's read never returns once the terminal is gone.
        let (stopped, quit) = (stop.clone(), tx.clone());
        let was_tty = has_tty();
        std::thread::spawn(move || {
            while !stopped.load(Ordering::Relaxed) {
                if KILLED.load(Ordering::Relaxed) || (was_tty && !has_tty()) {
                    let _ = quit.send(Msg::Quit);
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        let stopped = stop.clone();
        let thread = std::thread::spawn(move || {
            while !stopped.load(Ordering::Relaxed) {
                let msg = match crossterm::event::poll(Duration::from_millis(100)) {
                    Ok(false) => continue,
                    Ok(true) => crossterm::event::read().map(msg_from),
                    Err(e) => Err(e),
                };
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
        if let Some(t) = self.thread.take() {
            // It ends within one 100 ms poll, or never if the terminal is gone.
            let give_up = Instant::now() + Duration::from_millis(500);
            while !t.is_finished() && Instant::now() < give_up {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        // The checkout and any last requests run after the UI; ctrl+c should end them.
        for sig in [libc::SIGTERM, libc::SIGHUP, libc::SIGINT] {
            // SAFETY: restores the default action.
            unsafe { libc::signal(sig, libc::SIG_DFL) };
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

const ENTER: &str = "\x1b[?1049h\x1b[2J\x1b[?25l\x1b[?1002h\x1b[?1006h\x1b[?1004h\x1b[?2004h";
const LEAVE: &str = "\x1b[?2004l\x1b[?1004l\x1b[?1006l\x1b[?1002l\x1b[0m\x1b[?25h\x1b[?1049l";

static GRAPHEMES: AtomicBool = AtomicBool::new(false);

/// Puts the terminal back; also runs from the panic hook, so it must be safe to call twice.
fn restore() {
    let mut out = io::stdout();
    if let Some(seq) = crate::kitty::free_all_sequence() {
        let _ = out.write_all(seq.as_bytes());
    }
    let _ = out.write_all(LEAVE.as_bytes());
    if GRAPHEMES.swap(false, Ordering::Relaxed) {
        let _ = out.write_all(b"\x1b[?2027l");
    }
    let _ = out.flush();
    let _ = terminal::disable_raw_mode();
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
        out.write_all(ENTER.as_bytes())?;
        if caps.grapheme_mode {
            GRAPHEMES.store(true, Ordering::Relaxed);
            out.write_all(b"\x1b[?2027h")?;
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
            // GitHub text may hold a line break where one line is expected.
            let row = if row.contains(['\n', '\r', '\t']) {
                row.replace(['\n', '\r', '\t'], " ")
            } else {
                row
            };
            let row = if ansi::width(&row) > self.width {
                ansi::truncate(&row, self.width, "")
            } else {
                row
            };
            if self.shown[i] == row {
                continue;
            }
            out.push_str(&format!("\x1b[{};1H", i + 1));
            out.push_str(&row);
            // Erasing after a full row would wipe its last cell.
            if ansi::width(&row) < self.width {
                out.push_str("\x1b[0m\x1b[K");
            }
            self.shown[i] = row;
        }
        out
    }
}

#[cfg(test)]
mod tests {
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
        assert!(first.contains("\x1b[1;1Hone\x1b[0m\x1b[K"));
        // A row that fills the width isn't erased after.
        assert!(first.contains("\x1b[2;1Hwide "));
        assert!(!first.contains("wide \x1b[0m\x1b[K"));
        assert_eq!(s.frame(vec!["one".into(), "wide row".into()]), "");
        assert_eq!(
            s.frame(vec!["two".into(), "wide row".into()]),
            "\x1b[1;1Htwo\x1b[0m\x1b[K"
        );
        // Four rows in three: the first is dropped.
        let f = s.frame(vec!["a".into(), "b".into(), "c".into(), "d".into()]);
        assert!(!f.contains("Ha") && f.contains("\x1b[3;1Hd"));
        let f = s.frame(vec!["a\r\nb".into()]);
        assert!(f.contains("a  b") && !f.contains(['\r', '\n']));
    }
}
