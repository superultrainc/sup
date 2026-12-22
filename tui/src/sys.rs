//! The browser, the clipboard, and checking out a PR.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use base64::Engine;
use sup_core::github::{find_repo_path, find_worktree_path};
use sup_core::model::PR;

/// Opens a URL without taking focus where the system allows it.
pub fn open_url(url: &str) -> Result<(), String> {
    open(url, false)
}

/// Opens a page the user has to act on now, so the browser comes forward.
pub fn open_url_in_front(url: &str) -> Result<(), String> {
    open(url, true)
}

fn open(url: &str, in_front: bool) -> Result<(), String> {
    // Never hand anything but a web link to the system opener; PR text can name any URL.
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return Err("Error: not a web link".into());
    }
    let mut cmd = if cfg!(target_os = "macos") {
        let mut c = Command::new("open");
        if !in_front {
            c.arg("-g");
        }
        c
    } else {
        Command::new("xdg-open")
    };
    let child = cmd
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match child {
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
            Ok(())
        }
        Err(e) => Err(format!("Error opening browser: {e}")),
    }
}

/// Becomes the program at `exe`, with the same arguments. Returns only on failure.
pub fn restart(exe: &Path) -> std::io::Error {
    use std::os::unix::process::CommandExt;
    Command::new(exe).args(std::env::args_os().skip(1)).exec()
}

/// Copies text with the system tool, or asks the terminal to when there's none.
pub fn copy(text: &str) -> Result<(), String> {
    // Tests must not touch the developer's clipboard.
    if cfg!(test) {
        return Ok(());
    }
    let has = |var| std::env::var_os(var).is_some_and(|v| !v.is_empty());
    let mut tools: Vec<&[&str]> = Vec::new();
    if cfg!(target_os = "macos") {
        tools.push(&["pbcopy"]);
    } else {
        if has("WAYLAND_DISPLAY") {
            tools.push(&["wl-copy"]);
        }
        if has("DISPLAY") {
            tools.push(&["xclip", "-selection", "clipboard"]);
            tools.push(&["xsel", "--clipboard", "--input"]);
        }
    }
    for tool in tools {
        let child = Command::new(tool[0])
            .args(&tool[1..])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        let Ok(mut child) = child else { continue };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
        if child.wait().is_ok_and(|s| s.success()) {
            return Ok(());
        }
    }
    // OSC 52 works over SSH too.
    let data = base64::engine::general_purpose::STANDARD.encode(text);
    let mut out = std::io::stdout();
    write!(out, "\x1b]52;c;{data}\x07")
        .and_then(|()| out.flush())
        .map_err(|e| format!("Error copying link: {e}"))
}

/// Where shell wrappers from before SUP_SELECTION_FILE look for the folder to cd into.
const LEGACY_SELECTION: &str = "/tmp/sup-selection";

/// The file the shell wrapper reads to cd after a checkout.
pub fn selection_path() -> PathBuf {
    std::env::var_os("SUP_SELECTION_FILE")
        .filter(|p| !p.is_empty())
        .map_or_else(|| LEGACY_SELECTION.into(), PathBuf::from)
}

/// Won't follow a symlink or use someone else's file, so one planted in /tmp
/// can't redirect the write or the shell's cd.
fn write_selection(path: &Path, dir: &str) -> std::io::Result<()> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    let meta = file.metadata()?;
    // SAFETY: geteuid has no preconditions.
    if !meta.is_file() || meta.uid() != unsafe { libc::geteuid() } {
        return Err(std::io::Error::other("not our file"));
    }
    file.set_len(0)?;
    file.write_all(dir.as_bytes())
}

/// Checks out a PR in its local clone, with git's output on the terminal.
pub fn checkout(pr: &PR) -> Result<(), String> {
    let slug = pr.slug();
    let (owner, name) = (&pr.repository.owner.login, &pr.repository.name);
    let Some(repo) = find_repo_path(owner, name) else {
        return Err(format!(
            "No clone of {slug} found in common locations.\n\
             Clone it: gh repo clone {slug}\n\
             Or set SUP_DEV_DIR to your repos directory."
        ));
    };
    let mut target = repo.clone();
    if let Some(tree) = find_worktree_path(&repo, &pr.head_ref_name) {
        println!(
            "Branch '{}' already checked out at {}",
            pr.head_ref_name,
            tree.display()
        );
        target = tree;
    } else {
        println!("Checking out PR #{} in {}...", pr.number, repo.display());
        // No --force: it would reset a local branch and drop unpushed commits.
        let status = Command::new("gh")
            .args(["pr", "checkout", &pr.number.to_string(), "--repo", &slug])
            .current_dir(&repo)
            .status()
            .map_err(|e| format!("Error: gh pr checkout failed: {e}"))?;
        if !status.success() {
            return Err(format!("Error: gh pr checkout failed: {status}"));
        }
    }
    if let Err(e) = write_selection(&selection_path(), &target.to_string_lossy()) {
        eprintln!(
            "Checked out at {} (couldn't tell the shell to cd there: {e})",
            target.display()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_file_ignores_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let victim = dir.path().join("zshrc");
        std::fs::write(&victim, "keep me").unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&victim, &link).unwrap();
        assert!(write_selection(&link, "/somewhere").is_err());
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep me");

        let real = dir.path().join("real");
        write_selection(&real, "/repo/path").unwrap();
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "/repo/path");
    }

    #[test]
    fn only_web_links_are_opened() {
        for url in ["file:///etc/passwd", "javascript:alert(1)", "-a Calculator"] {
            assert!(open_url(url).is_err(), "{url}");
        }
    }
}
