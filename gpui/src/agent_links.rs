//! Adds Sup's PR-link rule to Claude Code's global instructions.
//! Claude Code only: Codex (0.172) prints `sup://` links as plain text, but makes https ones clickable.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const BEGIN: &str = "<!-- sup:pr-links -->";
const END: &str = "<!-- /sup:pr-links -->";

/// What gets added, minus the markers. Shown to the user before anything is written.
/// Names Claude Code because people often share this file with other agents.
pub const RULE: &str = "In Claude Code, write GitHub PR links in chat as `[repo #123](sup://github.com/owner/repo/pull/123)` so they open in Sup. Keep https links in PRs, commits and anything teammates read.";

/// `~/.claude/CLAUDE.md`, or `None` when Claude Code has never run here.
pub fn claude_file(home: &Path) -> Option<PathBuf> {
    let dir = home.join(".claude");
    dir.is_dir().then(|| dir.join("CLAUDE.md"))
}

pub fn is_enabled(path: &Path) -> bool {
    fs::read_to_string(path).is_ok_and(|s| block_range(&s).is_some())
}

fn block_range(s: &str) -> Option<std::ops::Range<usize>> {
    let start = s.find(BEGIN)?;
    let end = start + s[start..].find(END)? + END.len();
    Some(start..end)
}

fn with_rule(s: &str) -> String {
    let block = format!("{BEGIN}\n{RULE}\n{END}");
    if let Some(r) = block_range(s) {
        return format!("{}{block}{}", &s[..r.start], &s[r.end..]);
    }
    let gap = match s {
        "" => "",
        s if s.ends_with('\n') => "\n",
        _ => "\n\n",
    };
    format!("{s}{gap}{block}\n")
}

fn without_rule(s: &str) -> String {
    let Some(r) = block_range(s) else {
        return s.to_string();
    };
    let before = &s[..r.start];
    let after = s[r.end..].strip_prefix('\n').unwrap_or(&s[r.end..]);
    let before = before
        .strip_suffix("\n\n")
        .map_or(before.to_string(), |b| format!("{b}\n"));
    format!("{before}{after}")
}

/// Adds or removes the rule, leaving the rest of the file untouched.
pub fn set_enabled(path: &Path, on: bool) -> io::Result<()> {
    // Dotfile setups symlink these files: write through the link, never replace it.
    let real = match fs::canonicalize(path) {
        Ok(p) => p,
        Err(e) if e.kind() == io::ErrorKind::NotFound && !path.is_symlink() => path.to_path_buf(),
        Err(e) => return Err(e),
    };
    let old = match fs::read_to_string(&real) {
        Ok(s) => s,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e), // unreadable or not UTF-8: never overwrite it
    };
    let new = if on {
        with_rule(&old)
    } else {
        without_rule(&old)
    };
    if new == old {
        return Ok(());
    }
    let mut tmp_name = real.file_name().unwrap_or_default().to_os_string();
    tmp_name.push(format!(".sup-{}.tmp", std::process::id()));
    let tmp = real.with_file_name(tmp_name);
    let res = fs::write(&tmp, new)
        .and_then(|()| match fs::metadata(&real) {
            Ok(m) => fs::set_permissions(&tmp, m.permissions()),
            Err(_) => Ok(()), // new file: default permissions
        })
        .and_then(|()| fs::rename(&tmp, &real));
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home(label: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("sup-agent-links-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn add_then_remove_restores_the_file() {
        for old in ["", "# Mine\n- rule\n", "no newline"] {
            let on = with_rule(old);
            assert!(on.contains(RULE) && on.starts_with(old));
            assert_eq!(with_rule(&on), on, "adding twice changes nothing");
            assert_eq!(without_rule(&on).trim_end(), old.trim_end());
        }
        let edited = format!("{}\n## Later\n", with_rule("# Mine\n"));
        assert_eq!(without_rule(&edited), "# Mine\n\n## Later\n");
    }

    #[test]
    fn writes_through_a_symlink() {
        let h = home("symlink");
        for d in [".claude", "dotfiles"] {
            fs::create_dir_all(h.join(d)).unwrap();
        }
        let real = h.join("dotfiles/AGENTS.md");
        fs::write(&real, "# Mine\n").unwrap();
        std::os::unix::fs::symlink(&real, h.join(".claude/CLAUDE.md")).unwrap();

        let p = claude_file(&h).unwrap();
        set_enabled(&p, true).unwrap();
        assert!(p.is_symlink() && is_enabled(&p));
        set_enabled(&p, false).unwrap();
        assert_eq!(fs::read_to_string(&real).unwrap(), "# Mine\n");
        fs::remove_dir_all(h).unwrap();
    }

    #[test]
    fn creates_a_missing_file_but_never_replaces_an_unreadable_one() {
        let h = home("missing");
        assert!(claude_file(&h).is_none(), "Claude Code not installed");
        fs::create_dir_all(h.join(".claude")).unwrap();
        let p = claude_file(&h).unwrap();
        set_enabled(&p, true).unwrap();
        assert!(is_enabled(&p));
        fs::write(&p, [0xff, 0xfe, 0x00]).unwrap();
        assert!(set_enabled(&p, true).is_err());
        assert_eq!(fs::read(&p).unwrap(), [0xff, 0xfe, 0x00]);
        fs::remove_dir_all(h).unwrap();
    }
}
