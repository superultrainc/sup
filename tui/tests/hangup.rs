//! The app must end when its terminal closes, also with no controlling terminal (no SIGHUP),
//! and use no CPU doing it.
#![cfg(unix)]

use std::fs::File;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Held from `openpty` until the child is spawned, so no test's app inherits
/// another's terminal and keeps it open.
static SPAWN: Mutex<()> = Mutex::new(());

/// Runs the demo on a new terminal, types `keys`, closes the terminal, and says whether the app ended.
fn ends_after_close(keys: &[u8], name: &str) -> bool {
    let home = std::env::temp_dir().join(format!("sup-hangup-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    let one = SPAWN.lock().unwrap_or_else(PoisonError::into_inner);
    let (mut master, mut slave) = (0, 0);
    let mut size = libc::winsize {
        ws_row: 40,
        ws_col: 120,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: plain out-parameters; name and termios may be null.
    let made = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &raw mut size,
        )
    };
    assert_eq!(made, 0);
    // SAFETY: openpty just returned these and nothing else owns them.
    let (mut master, slave) = unsafe { (File::from_raw_fd(master), File::from_raw_fd(slave)) };
    // SAFETY: plain fcntl calls on our own descriptor; the app must not inherit it.
    unsafe {
        libc::fcntl(master.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC);
        libc::fcntl(master.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK);
    }
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_sup"));
    cmd.arg("--demo")
        .env_clear()
        .env("HOME", &home)
        .env("XDG_CACHE_HOME", home.join("cache"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("GH_CONFIG_DIR", home.join("gh"))
        .env("GH_TOKEN", "sup-test-no-token")
        .env("GITHUB_TOKEN", "sup-test-no-token")
        .env("PATH", "/usr/bin:/bin")
        .env("TERM", "xterm-256color")
        .stdin(Stdio::from(slave.try_clone().unwrap()))
        .stdout(Stdio::from(slave.try_clone().unwrap()))
        .stderr(Stdio::from(slave));
    // SAFETY: setsid is async-signal-safe. It leaves the app without a controlling terminal.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        })
    };
    let mut app = cmd.spawn().unwrap();
    drop(cmd);
    drop(one);

    let mut screen = Vec::new();
    let mut drain = |master: &mut File, time: Duration, until: Option<&[u8]>| {
        let end = Instant::now() + time;
        let mut buf = [0; 65536];
        while Instant::now() < end {
            match master.read(&mut buf) {
                Ok(n) => screen.extend_from_slice(&buf[..n]),
                Err(_) => std::thread::sleep(Duration::from_millis(5)),
            }
            if until.is_some_and(|u| screen.windows(u.len()).any(|w| w == u)) {
                return true;
            }
        }
        until.is_none()
    };
    // The list header shows the UI is up and reading keys.
    let up = drain(&mut master, Duration::from_secs(20), Some(b"STATUS"));
    drain(&mut master, Duration::from_millis(300), None);
    if up && !keys.is_empty() {
        master.write_all(keys).unwrap();
        drain(&mut master, Duration::from_millis(300), None);
    }
    drop(master);

    let end = Instant::now() + Duration::from_secs(5);
    let mut ended = false;
    while !ended && Instant::now() < end {
        ended = app.try_wait().unwrap().is_some();
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = app.kill();
    let _ = app.wait();
    let _ = std::fs::remove_dir_all(&home);
    assert!(up, "the app never drew its list");
    ended
}

#[test]
fn ends_when_the_terminal_closes() {
    assert!(ends_after_close(b"", "idle"));
}

#[test]
fn ends_when_the_terminal_closes_after_keys() {
    assert!(ends_after_close(b"jjj", "keys"));
}

#[test]
fn ends_when_the_terminal_closes_inside_an_escape_sequence() {
    assert!(ends_after_close(b"j\x1b[", "partial"));
}

const EXIT_WITHIN: Duration = Duration::from_secs(1);
const CPU_UNDER: Duration = Duration::from_millis(50);

struct App {
    child: Child,
    master: Option<OwnedFd>,
    seen: Vec<u8>,
    _home: tempfile::TempDir,
}

/// A pty with neither end inherited by other tests' children.
fn pty() -> (OwnedFd, OwnedFd) {
    let (mut master, mut slave) = (-1, -1);
    let mut size = libc::winsize {
        ws_row: 40,
        ws_col: 120,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: `openpty` fills both descriptors, which we then own.
    unsafe {
        let null = std::ptr::null_mut();
        assert_eq!(
            libc::openpty(&mut master, &mut slave, null, null.cast(), &raw mut size),
            0
        );
        for fd in [master, slave] {
            libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
        }
        (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave))
    }
}

/// Starts the app in a session of its own, so the pty is not its controlling terminal.
fn start(args: &[&str], home: tempfile::TempDir, api: &str) -> App {
    let _one = SPAWN.lock().unwrap_or_else(PoisonError::into_inner);
    let (master, slave) = pty();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_sup"));
    cmd.args(args).env_clear();
    for var in ["HOME", "XDG_CACHE_HOME", "XDG_CONFIG_HOME", "GH_CONFIG_DIR"] {
        cmd.env(var, home.path());
    }
    cmd.envs([
        ("PATH", "/usr/bin:/bin"),
        ("TERM", "xterm-256color"),
        ("SUP_IMAGES", "blocks"),
        ("SUP_NO_UPDATE_CHECK", "1"),
        ("SUP_TEST_API_ROOT", api),
        ("GH_TOKEN", "sup-test-no-token"),
        ("GITHUB_TOKEN", "sup-test-no-token"),
    ]);
    cmd.stdin(Stdio::from(slave.try_clone().unwrap()));
    cmd.stdout(Stdio::from(slave.try_clone().unwrap()));
    cmd.stderr(Stdio::from(slave));
    // SAFETY: `setsid` is async-signal-safe.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    App {
        child: cmd.spawn().unwrap(),
        master: Some(master),
        seen: Vec::new(),
        _home: home,
    }
}

impl App {
    fn fd(&self) -> libc::c_int {
        self.master.as_ref().unwrap().as_raw_fd()
    }

    /// Reads output for `time`, answering the query that ends the terminal probe.
    fn pump(&mut self, time: Duration) {
        let end = Instant::now() + time;
        let mut answered = self.seen.windows(3).any(|w| w == b"\x1b[c");
        while Instant::now() < end {
            let mut ready = libc::pollfd {
                fd: self.fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: one valid entry.
            if unsafe { libc::poll(&mut ready, 1, 10) } <= 0 {
                continue;
            }
            let mut buf = [0u8; 4096];
            // SAFETY: reads into a buffer of the length given.
            let n = unsafe { libc::read(self.fd(), buf.as_mut_ptr().cast(), buf.len()) };
            if n <= 0 {
                return;
            }
            self.seen.extend_from_slice(&buf[..n as usize]);
            if !answered && self.seen.windows(3).any(|w| w == b"\x1b[c") {
                answered = true;
                self.send(b"\x1b[?62c");
            }
        }
    }

    fn pump_until(&mut self, text: &str) {
        let end = Instant::now() + Duration::from_secs(20);
        while !String::from_utf8_lossy(&self.seen).contains(text) {
            assert!(Instant::now() < end, "no {text:?} on screen");
            self.pump(Duration::from_millis(20));
        }
    }

    fn send(&self, keys: &[u8]) {
        // SAFETY: writes from a live buffer of the length given.
        let n = unsafe { libc::write(self.fd(), keys.as_ptr().cast(), keys.len()) };
        assert_eq!(n, keys.len() as isize);
    }

    fn type_keys(&mut self, keys: &str) {
        for key in keys.bytes() {
            self.send(&[key]);
            self.pump(Duration::from_millis(30));
        }
    }

    fn resize(&self, cols: u16, rows: u16) {
        let size = libc::winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // SAFETY: sets the size from a valid struct, then tells the app.
        unsafe {
            libc::ioctl(self.fd(), libc::TIOCSWINSZ, &size);
            libc::kill(self.child.id() as libc::pid_t, libc::SIGWINCH);
        }
    }

    /// Whether the app has ended; it is left unreaped, so its CPU time can be read.
    fn ended(&self) -> bool {
        // SAFETY: `waitid` only writes `info`, and `WNOWAIT` leaves the child.
        unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            let flags = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
            libc::waitid(libc::P_PID, self.child.id(), &mut info, flags) == 0
                && info.si_signo == libc::SIGCHLD
        }
    }

    /// Closes the terminal and requires a prompt, cheap exit.
    fn hang_up_and_expect_exit(mut self) {
        assert!(!self.ended(), "gone before the terminal closed");
        let before = cpu(self.child.id());
        let closed = Instant::now();
        drop(self.master.take());
        while !self.ended() && closed.elapsed() < EXIT_WITHIN {
            std::thread::sleep(Duration::from_millis(2));
        }
        let (took, ended) = (closed.elapsed(), self.ended());
        let used = cpu(self.child.id()).saturating_sub(before);
        let _ = self.child.kill();
        let status = self.child.wait().unwrap();
        assert!(ended, "still running after {took:?}, having used {used:?}");
        assert!(status.code().is_some(), "ended by a signal: {status}");
        assert!(used < CPU_UNDER, "used {used:?} of CPU to leave");
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(target_os = "macos")]
#[allow(deprecated)] // libc's mach types; not worth a crate for a test.
fn cpu(pid: u32) -> Duration {
    // SAFETY: both calls only fill the structs given.
    unsafe {
        let mut used: libc::rusage_info_v2 = std::mem::zeroed();
        let buf = (&raw mut used).cast();
        assert_eq!(
            libc::proc_pid_rusage(pid as i32, libc::RUSAGE_INFO_V2, buf),
            0
        );
        let mut base: libc::mach_timebase_info = std::mem::zeroed();
        libc::mach_timebase_info(&mut base);
        let ticks = used.ri_user_time + used.ri_system_time;
        Duration::from_nanos(ticks * u64::from(base.numer) / u64::from(base.denom))
    }
}

#[cfg(not(target_os = "macos"))]
fn cpu(pid: u32) -> Duration {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    let fields: Vec<&str> = stat[stat.rfind(')').unwrap() + 2..].split(' ').collect();
    let ticks: u64 = fields[11..13]
        .iter()
        .map(|f| f.parse::<u64>().unwrap())
        .sum();
    // SAFETY: only reads a system constant.
    Duration::from_millis(ticks * 1000 / unsafe { libc::sysconf(libc::_SC_CLK_TCK) } as u64)
}

fn demo() -> App {
    let mut app = start(&["--demo"], tempfile::tempdir().unwrap(), "");
    app.pump_until("live text streaming");
    app.pump(Duration::from_millis(500));
    app
}

#[test]
fn leaves_during_a_repaint() {
    let mut app = demo();
    app.type_keys("j");
    app.resize(160, 50);
    app.send(b"jjjjjjjj\r");
    app.hang_up_and_expect_exit();
}

#[test]
fn leaves_with_output_still_queued() {
    let mut app = demo();
    app.type_keys("j");
    // Nobody reads from here on, so the app blocks writing.
    for n in 0..20 {
        app.resize(200 + n % 2, 60);
        std::thread::sleep(Duration::from_millis(20));
    }
    app.send(b"jj");
    std::thread::sleep(Duration::from_millis(100));
    app.hang_up_and_expect_exit();
}

/// Half an escape sequence: the library is inside its read loop, waiting for the
/// rest, when the terminal goes, so nothing outside it gets a turn first.
#[test]
fn leaves_in_the_middle_of_a_key() {
    let mut app = demo();
    app.type_keys("j");
    app.send(b"\x1b[");
    app.pump(Duration::from_millis(200));
    app.hang_up_and_expect_exit();
}

/// A GitHub that takes requests and never answers them. Reports each one, and
/// holds the connections until the returned sender is dropped.
fn silent_server() -> (String, Receiver<String>, mpsc::Sender<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (seen_tx, seen) = mpsc::channel();
    let (hold, released) = mpsc::channel::<()>();
    let held = std::sync::Arc::new(Mutex::new(Vec::new()));
    let kept = held.clone();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut buf = [0u8; 2048];
            let n = stream.read(&mut buf).unwrap_or(0);
            let line = String::from_utf8_lossy(&buf[..n]);
            let _ = seen_tx.send(line.lines().next().unwrap_or_default().to_string());
            kept.lock().unwrap().push(stream);
        }
    });
    std::thread::spawn(move || {
        let _ = released.recv();
        held.lock().unwrap().clear();
    });
    (url, seen, hold)
}

/// A live session with one cached PR, so it starts without asking who we are.
#[cfg(debug_assertions)]
fn live(api: &str) -> App {
    let home = tempfile::tempdir().unwrap();
    let cache = home.path().join("sup");
    std::fs::create_dir_all(&cache).unwrap();
    let demo: serde_json::Value =
        serde_json::from_str(include_str!("../../core/testdata/demo.json")).unwrap();
    let prs = serde_json::json!([demo["prs"][0]["pr"]]);
    std::fs::write(cache.join("prs.json"), prs.to_string()).unwrap();
    let meta = r#"{"orgs":["acme"],"currentUser":"tester"}"#;
    std::fs::write(cache.join("meta.json"), meta).unwrap();
    let mut app = start(&[], home, api);
    app.pump_until("live text streaming");
    app
}

// Release builds always talk to GitHub, which a test must not.
#[cfg(debug_assertions)]
#[test]
fn leaves_while_a_request_is_running() {
    let (url, seen, _hold) = silent_server();
    let mut app = live(&url);
    seen.recv_timeout(Duration::from_secs(10)).unwrap();
    app.type_keys("jk");
    app.hang_up_and_expect_exit();
}

/// What you asked GitHub to do is still finished, which must not cost CPU.
#[cfg(debug_assertions)]
#[test]
fn waits_quietly_for_a_write_then_leaves() {
    let (url, seen, hold) = silent_server();
    let mut app = live(&url);
    app.pump(Duration::from_millis(500));
    app.type_keys("A\r");
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        let left = end.saturating_duration_since(Instant::now());
        let request = seen.recv_timeout(left).expect("no review was sent");
        if request.starts_with("POST") && request.contains("/reviews") {
            break;
        }
    }
    let before = cpu(app.child.id());
    drop(app.master.take());
    std::thread::sleep(Duration::from_secs(1));
    let used = cpu(app.child.id()).saturating_sub(before);
    assert!(used < CPU_UNDER, "used {used:?} of CPU while waiting");
    assert!(!app.ended(), "left with a review unsent");
    drop(hold);
    let released = Instant::now();
    while !app.ended() && released.elapsed() < EXIT_WITHIN {
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(app.ended(), "stayed after the reply");
}

/// Raw mode is on while the app waits for the terminal to describe itself, and a signal
/// whose default action ran then left it that way. Nothing answers here, so it waits.
#[test]
fn a_signal_during_the_startup_query_leaves_the_terminal_as_it_was() {
    use std::os::unix::process::ExitStatusExt;

    for signal in [libc::SIGTERM, libc::SIGHUP, libc::SIGINT, libc::SIGQUIT] {
        let home = tempfile::tempdir().unwrap();
        let spawn = SPAWN.lock().unwrap_or_else(PoisonError::into_inner);
        let (master, slave) = pty();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_sup"));
        cmd.arg("--demo").env_clear();
        for var in ["HOME", "XDG_CACHE_HOME", "XDG_CONFIG_HOME", "GH_CONFIG_DIR"] {
            cmd.env(var, home.path());
        }
        cmd.envs([
            ("PATH", "/usr/bin:/bin"),
            ("TERM", "xterm-256color"),
            ("GH_TOKEN", "sup-test-no-token"),
        ]);
        cmd.stdin(Stdio::from(slave.try_clone().unwrap()));
        cmd.stdout(Stdio::from(slave.try_clone().unwrap()));
        cmd.stderr(Stdio::from(slave.try_clone().unwrap()));
        // SAFETY: `setsid` and `signal` are async-signal-safe.
        unsafe {
            cmd.pre_exec(move || {
                libc::setsid();
                // A runner under `nohup` or started with `&` hands these down ignored.
                libc::signal(signal, libc::SIG_DFL);
                Ok(())
            });
        }
        let mut app = App {
            child: cmd.spawn().unwrap(),
            master: Some(master),
            seen: Vec::new(),
            _home: home,
        };
        drop(cmd);
        drop(spawn);
        // Not `pump`, which would answer.
        let end = Instant::now() + Duration::from_secs(20);
        while !app.seen.windows(3).any(|w| w == b"\x1b[c") {
            assert!(Instant::now() < end, "no query");
            let mut buf = [0u8; 256];
            // SAFETY: reads into a buffer of the length given.
            let n = unsafe { libc::read(app.fd(), buf.as_mut_ptr().cast(), buf.len()) };
            assert!(n > 0, "the app left before asking");
            app.seen.extend_from_slice(&buf[..n as usize]);
        }
        // SAFETY: signals our own child.
        unsafe { libc::kill(app.child.id() as libc::pid_t, signal) };
        let end = Instant::now() + Duration::from_secs(20);
        while !app.ended() {
            assert!(Instant::now() < end, "signal {signal}: still running");
            app.pump(Duration::from_millis(20));
        }
        app.pump(Duration::from_millis(100));
        let status = app.child.wait().unwrap();
        if signal == libc::SIGQUIT {
            assert_eq!(status.signal(), Some(signal), "{status}");
        } else {
            assert!(status.success(), "signal {signal}: {status}");
        }
        // SAFETY: fills the struct from a descriptor we hold open.
        let mode = unsafe {
            let mut mode: libc::termios = std::mem::zeroed();
            assert_eq!(libc::tcgetattr(slave.as_raw_fd(), &mut mode), 0);
            mode
        };
        let cooked = libc::ICANON | libc::ECHO;
        assert_eq!(mode.c_lflag & cooked, cooked, "signal {signal}: left raw");
        let shown = String::from_utf8_lossy(&app.seen);
        assert_eq!(
            shown.matches("\x1b[?1049h").count(),
            shown.matches("\x1b[?1049l").count(),
            "signal {signal}: left on the other screen"
        );
    }
}
