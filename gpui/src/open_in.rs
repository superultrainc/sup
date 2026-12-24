//! Opens a PR in a terminal or agent app, with its link typed in but not sent.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::github;
use crate::model::PR;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenIn {
    Rex,
    Herdr,
    T3Code,
}

impl OpenIn {
    pub fn name(self) -> &'static str {
        match self {
            Self::Rex => "Rex",
            Self::Herdr => "Herdr",
            Self::T3Code => "T3 Code",
        }
    }

    /// The installed ones. Checked once per launch, since the PR page asks on every draw.
    pub fn installed() -> &'static [Self] {
        static APPS: OnceLock<Vec<OpenIn>> = OnceLock::new();
        APPS.get_or_init(|| {
            [Self::Rex, Self::Herdr, Self::T3Code]
                .into_iter()
                .filter(|app| match app {
                    Self::Rex => rex_cli().is_some(),
                    Self::Herdr => find_program("herdr").is_some(),
                    Self::T3Code => crate::url_handler::handler_bundle_id("t3code://new").is_some(),
                })
                .collect()
        })
    }

    /// The one used last, or the first installed.
    pub fn preferred() -> Option<Self> {
        let saved = std::fs::read_to_string(pref_path()).unwrap_or_default();
        let apps = Self::installed();
        apps.iter()
            .find(|app| app.name() == saved.trim())
            .or(apps.first())
            .copied()
    }

    pub fn save_preferred(self) {
        let _ = std::fs::write(pref_path(), self.name());
    }

    /// Blocks on git, the app and possibly a macOS permission prompt.
    pub fn open(self, pr: &PR) -> Result<String> {
        let behind = match self {
            Self::Rex => open_rex(pr)?,
            Self::Herdr => open_herdr(pr)?,
            Self::T3Code => {
                run(Path::new("/usr/bin/open"), &[t3_link(pr)])?;
                false
            }
        };
        let opened = format!("Opened #{} in {}", pr.number, self.name());
        Ok(if behind {
            format!("{opened}. Its worktree isn't on the PR's latest commit")
        } else {
            opened
        })
    }
}

fn pref_path() -> PathBuf {
    github::cache_dir().join("open-in")
}

/// `main` adds the usual install folders to `PATH`.
fn find_program(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .chain(std::env::home_dir().map(|home| home.join(".claude/local")))
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
}

fn find_claude() -> Result<PathBuf> {
    find_program("claude").context(
        "can't find claude in ~/.local/bin, ~/.claude/local, /opt/homebrew/bin or /usr/local/bin",
    )
}

/// The PR isn't trusted: no title or branch, none of its Claude settings, and Claude asks first.
fn claude_args(pr: &PR) -> Vec<String> {
    vec![
        "--setting-sources".into(),
        "user".into(),
        "--permission-mode".into(),
        "default".into(),
        // Undocumented, but Claude's own claude-cli:// links use it.
        "--prefill".into(),
        pr.url(),
    ]
}

fn run(program: &Path, args: &[String]) -> Result<String> {
    let name = program.file_name().unwrap_or_default().to_string_lossy();
    let out = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("failed to run {name}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        bail!("{name} failed: {stderr}{stdout}");
    }
    Ok(stdout)
}

/// The `id_key` of the item with exactly this label.
fn find_labelled(items: &Value, label: &str, id_key: &str) -> Option<String> {
    let item = items.as_array()?.iter().find(|i| i["label"] == label)?;
    item[id_key].as_str().map(str::to_string)
}

// ---------------------------------------------------------------------------
// Rex (superlogical.com/rex)
// ---------------------------------------------------------------------------

/// The CLI can't select a session by default, and Rex.app learns of new ones a moment late.
const SHOW_REX_SESSION: &str = r#"on run argv
    repeat with i from 1 to 20
        try
            with timeout of 60 seconds
                tell application id "com.superlogical.rex" to show (first session whose id ends with (item 1 of argv))
            end timeout
            return
        on error message number code
            if code is -1743 or code is -1712 or i is 20 then error message number code
        end try
        delay 0.25
    end repeat
end run"#;

fn rex_cli() -> Option<PathBuf> {
    let home = std::env::home_dir()?;
    let app = [PathBuf::from("/Applications"), home.join("Applications")]
        .into_iter()
        .map(|dir| dir.join("Rex.app"))
        .find(|app| app.exists())?;
    // The server's own copy matches its version; the app's is there before first launch.
    [
        home.join("Library/Application Support/com.superlogical.rex/RexServer/Versions/Current/Rex Server.app/Contents/MacOS/rex"),
        app.join("Contents/Helpers/Rex Server.rex/Contents/MacOS/rex"),
    ]
    .into_iter()
    .find(|cli| cli.is_file())
}

fn new_rex_session_args(pr: &PR, dir: &Path, claude: &Path) -> Vec<String> {
    let mut args = vec![
        "new".into(),
        pr.key(),
        "--cwd".into(),
        dir.to_string_lossy().into(),
        "--".into(),
        claude.to_string_lossy().into(),
    ];
    args.extend(claude_args(pr));
    args
}

fn open_rex(pr: &PR) -> Result<bool> {
    let cli = rex_cli().context("Rex isn't installed")?;
    let list: Value = serde_json::from_str(&run(&cli, &["ls".into(), "--json".into()])?)
        .context("unexpected rex output")?;
    let (session, behind) = match find_labelled(&list["sessions"], &pr.key(), "session_id") {
        Some(id) => (id, None),
        None => {
            let claude = find_claude()?;
            let (dir, behind) = github::pr_worktree(pr)?;
            let id = run(&cli, &new_rex_session_args(pr, &dir, &claude))?;
            (id, Some(behind))
        }
    };

    let shown = run(
        Path::new("/usr/bin/osascript"),
        &["-e".into(), SHOW_REX_SESSION.into(), session],
    );
    // AppleScript selects the session but doesn't bring Rex forward.
    run(
        Path::new("/usr/bin/open"),
        &["-b".into(), "com.superlogical.rex".into()],
    )?;
    if let Err(e) = shown {
        let label = pr.key();
        if e.to_string().contains("-1743") {
            bail!(
                "{label} is open in Rex, but Sup can't switch to it. Allow it in System Settings → Privacy & Security → Automation"
            );
        }
        if e.to_string().contains("-1719") {
            bail!(
                "Claude exited right after opening {label} in Rex. Run claude in a terminal to see why"
            );
        }
        bail!("{label} is open in Rex, but Sup couldn't switch to it: {e}");
    }
    // Asks GitHub, so only once Rex is up.
    Ok(behind.unwrap_or_else(|| github::pr_worktree_behind(pr)))
}

// ---------------------------------------------------------------------------
// Herdr (herdr.dev)
// ---------------------------------------------------------------------------

/// Can't bring Herdr's window forward: it's in a terminal Sup can't identify.
fn open_herdr(pr: &PR) -> Result<bool> {
    let cli = find_program("herdr").context("Herdr isn't installed")?;
    let herdr = |args: &[&str]| -> Result<Value> {
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        let out = run(&cli, &args).map_err(|e| {
            if e.to_string().contains("server_not_running") {
                anyhow::anyhow!("Herdr isn't running. Start it in a terminal and try again")
            } else {
                e
            }
        })?;
        // Some commands print nothing.
        Ok(serde_json::from_str(&out).unwrap_or_default())
    };
    let label = pr.key();
    let list = herdr(&["workspace", "list"])?;
    if let Some(id) = find_labelled(&list["result"]["workspaces"], &label, "workspace_id") {
        herdr(&["workspace", "focus", &id])?;
        return Ok(github::pr_worktree_behind(pr));
    }

    find_claude()?;
    let (dir, behind) = github::pr_worktree(pr)?;
    let dir = dir.to_string_lossy();
    let new = herdr(&[
        "workspace",
        "create",
        "--cwd",
        &dir,
        "--label",
        &label,
        "--focus",
    ])?;
    let id = |v: &Value| v.as_str().map(str::to_string);
    let workspace = id(&new["result"]["workspace"]["workspace_id"]);
    let pane = id(&new["result"]["root_pane"]["pane_id"]);
    let (Some(workspace), Some(pane)) = (workspace, pane) else {
        bail!("unexpected herdr output");
    };
    let name = format!("pr-{}-{workspace}", pr.number);
    let claude_args = claude_args(pr);
    let mut start = vec![
        "agent", "start", &name, "--kind", "claude", "--pane", &pane, "--",
    ];
    start.extend(claude_args.iter().map(String::as_str));
    // agent_not_ready: Claude is up but asking something first, like whether to trust the folder.
    if let Err(e) = herdr(&start)
        && !e.to_string().contains("agent_not_ready")
    {
        // Or the next try would find a workspace without Claude in it.
        let _ = herdr(&["workspace", "close", &workspace]);
        return Err(e);
    }
    Ok(behind)
}

// ---------------------------------------------------------------------------
// T3 Code (t3.codes)
// ---------------------------------------------------------------------------

/// T3 Code finds the project, checks out the PR and fills in the prompt itself.
fn t3_link(pr: &PR) -> String {
    let enc = |s: &str| github::percent_encode_component(s, false);
    let pull = format!("{}/{}", pr.slug(), pr.number);
    format!("t3code://new?pr={}&prompt={}", enc(&pull), enc(&pr.url()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Owner, Pull, Repository};

    #[test]
    fn hostile_titles_and_branches_never_reach_the_command() {
        let evil = "$(touch /tmp/pwned); `id` ' \" --dangerously-skip-permissions";
        let pr = PR::from(Pull {
            number: 7,
            title: evil.into(),
            head_ref_name: evil.into(),
            repository: Repository {
                name: "app".into(),
                owner: Owner {
                    login: "acme".into(),
                },
            },
            ..Default::default()
        });
        assert_eq!(
            new_rex_session_args(&pr, Path::new("/tmp/a b"), Path::new("/bin/claude")),
            [
                "new",
                "acme/app#7",
                "--cwd",
                "/tmp/a b",
                "--",
                "/bin/claude",
                "--setting-sources",
                "user",
                "--permission-mode",
                "default",
                "--prefill",
                "https://github.com/acme/app/pull/7"
            ]
        );
        assert_eq!(
            t3_link(&pr),
            "t3code://new?pr=acme%2Fapp%2F7&prompt=https%3A%2F%2Fgithub.com%2Facme%2Fapp%2Fpull%2F7"
        );
    }

    #[test]
    fn labels_match_whole() {
        let list = serde_json::json!([
            {"session_id": "session:1", "label": "acme/app#70"},
            {"session_id": "session:2", "label": "acme/app#7"},
        ]);
        let find = |label| find_labelled(&list, label, "session_id");
        assert_eq!(find("acme/app#7").as_deref(), Some("session:2"));
        assert_eq!(find("acme/app#8"), None);
        assert_eq!(
            find_labelled(&Value::Null, "acme/app#7", "session_id"),
            None
        );
    }
}
