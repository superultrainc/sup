//! The app must end when its terminal closes, also with no controlling terminal (no SIGHUP).
#![cfg(unix)]

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Runs the demo on a new terminal, types `keys`, closes the terminal, and says whether the app ended.
fn ends_after_close(keys: &[u8], name: &str) -> bool {
    let home = std::env::temp_dir().join(format!("sup-hangup-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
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
