//! `sup update`, the daily release check, and what the update dialog runs.

use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{
    AtomicU8, AtomicU64,
    Ordering::{AcqRel, Acquire, Relaxed, Release as Publish},
};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use chrono::{DateTime, TimeDelta, Utc};
use flate2::read::MultiGzDecoder;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sup_core::github::{
    DEFAULT_GITHUB_API, cache_dir, cached_gh_token_optional, load_gh_token, strip_controls,
};
use sup_core::model::null_as_default;

const RELEASE_REPO: &str = "superultrainc/sup";
const UPDATE_CHECK_HOURS: i64 = 24;
const MAX_DOWNLOAD: u64 = 200 << 20;

/// The version stamped by the release build and the Makefile through `SUP_VERSION`.
pub fn current_version() -> &'static str {
    match option_env!("SUP_VERSION") {
        Some(v) if !v.is_empty() => v,
        _ if cfg!(debug_assertions) => "dev",
        _ => env!("CARGO_PKG_VERSION"),
    }
}

/// Reads "v1.2.3" (prerelease and build suffixes ignored).
fn parse_version(s: &str) -> Option<[u64; 3]> {
    let s = s.trim();
    let s = s.strip_prefix('v').unwrap_or(s);
    let s = s.split(['-', '+']).next().unwrap_or(s);
    let mut parts = s.split('.').map(|p| p.parse().ok());
    let v = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(v)
}

/// An unparseable current version (a dev build) counts as older.
fn newer_version(latest: &str, current: &str) -> bool {
    let Some(latest) = parse_version(latest) else {
        return false;
    };
    parse_version(current).is_none_or(|current| latest > current)
}

/// Matches the archive names the release workflow publishes, which keep Go's platform names.
fn asset_name(os: &str, arch: &str) -> String {
    let os = if os == "macos" { "darwin" } else { os };
    let arch = match arch {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => other,
    };
    format!("sup_{os}_{arch}.tar.gz")
}

#[derive(Clone, Deserialize)]
struct Asset {
    #[serde(default)]
    name: String,
    #[serde(default, rename = "browser_download_url")]
    url: String,
}

#[derive(Clone, Deserialize)]
pub struct Release {
    #[serde(default, rename = "tag_name")]
    pub tag: String,
    /// Release notes, in Markdown.
    #[serde(default, rename = "body", deserialize_with = "null_as_default")]
    pub notes: String,
    #[serde(default)]
    assets: Vec<Asset>,
}

/// How far an install has got, read by the UI while it runs.
#[derive(Default)]
pub struct Progress {
    pub done: AtomicU64,
    /// Size of the download, or 0 until it's known.
    pub total: AtomicU64,
    state: AtomicU8,
}

const DOWNLOADING: u8 = 0;
const INSTALLING: u8 = 1;
const CANCELLED: u8 = 2;
const ENDED: u8 = 3;

impl Progress {
    /// One value, so a cancel and the install can't both win.
    fn leave_download(&self, to: u8) -> bool {
        self.state
            .compare_exchange(DOWNLOADING, to, AcqRel, Acquire)
            .is_ok()
    }

    /// Stops the download; false once the file is being replaced.
    pub fn cancel(&self) -> bool {
        self.leave_download(CANCELLED)
    }

    pub fn cancelled(&self) -> bool {
        self.state.load(Acquire) == CANCELLED
    }

    pub fn installing(&self) -> bool {
        self.state.load(Acquire) == INSTALLING
    }
}

impl Release {
    /// Stands in for a real release in `--demo`.
    pub fn demo() -> Release {
        Release {
            tag: "v9.9.9".into(),
            notes: "- Update from inside the terminal app\n- Star sup and send feedback from the \
                    command palette\n- Approve held workflows"
                .into(),
            assets: Vec::new(),
        }
    }

    pub fn url(&self) -> String {
        format!(
            "https://github.com/{RELEASE_REPO}/releases/tag/{}",
            self.tag
        )
    }

    fn asset(&self, name: &str) -> Option<&Asset> {
        self.assets.iter().find(|a| a.name == name)
    }
}

fn http_agent(timeout: Duration) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout(timeout)
        // Tests talk to localhost, which a developer's proxy must not intercept.
        .try_proxy_from_env(!cfg!(test))
        // A redirect must never carry the token to another host.
        .redirect_auth_headers(ureq::RedirectAuthHeaders::Never)
        .user_agent(concat!("sup/", env!("CARGO_PKG_VERSION")))
        .build()
}

fn read_body(resp: ureq::Response) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    resp.into_reader()
        .take(MAX_DOWNLOAD)
        .read_to_end(&mut data)?;
    Ok(data)
}

/// Uses the token when there is one, else goes unauthenticated.
#[allow(clippy::result_large_err)] // ureq's own error type, built once per check
fn fetch_latest_release(agent: &ureq::Agent, api: &str, token: Option<&str>) -> Result<Release> {
    let url = format!("{api}/repos/{RELEASE_REPO}/releases/latest");
    let get = |token: Option<&str>| {
        let mut req = agent.get(&url).set("Accept", "application/vnd.github+json");
        if let Some(t) = token {
            req = req.set("Authorization", &format!("Bearer {t}"));
        }
        req.call()
    };
    let mut resp = get(token);
    if token.is_some() && matches!(resp, Err(ureq::Error::Status(401, _))) {
        resp = get(None);
    }
    let resp = match resp {
        Ok(r) => r,
        Err(ureq::Error::Status(status, r)) => {
            #[derive(Deserialize)]
            struct ApiError {
                message: String,
            }
            match serde_json::from_slice::<ApiError>(&read_body(r)?) {
                Ok(e) if !e.message.is_empty() => {
                    bail!("{}", e.message.replace(char::is_control, " "))
                }
                _ => bail!("GitHub API {status}"),
            }
        }
        Err(e) => return Err(e.into()),
    };
    if resp.status() != 200 {
        bail!("GitHub API {}", resp.status());
    }
    let release: Release = serde_json::from_slice(&read_body(resp)?)?;
    if release.tag.is_empty() {
        bail!("latest release has no tag");
    }
    // The tag and notes are printed to the terminal.
    let release = Release {
        notes: strip_controls(&release.notes),
        ..release
    };
    if release.tag.chars().any(char::is_control) {
        bail!("latest release has a malformed tag");
    }
    Ok(release)
}

fn download(agent: &ureq::Agent, url: &str) -> Result<Vec<u8>> {
    match agent.get(url).call() {
        Ok(r) if r.status() == 200 => read_body(r),
        Ok(r) => bail!("download {url}: HTTP {}", r.status()),
        Err(ureq::Error::Status(status, _)) => bail!("download {url}: HTTP {status}"),
        Err(e) => Err(e.into()),
    }
}

/// The same, counting bytes as they arrive and stopping when cancelled.
fn download_counted(agent: &ureq::Agent, url: &str, progress: &Progress) -> Result<Vec<u8>> {
    let resp = match agent.get(url).call() {
        Ok(r) if r.status() == 200 => r,
        Ok(r) => bail!("download {url}: HTTP {}", r.status()),
        Err(ureq::Error::Status(status, _)) => bail!("download {url}: HTTP {status}"),
        Err(e) => return Err(e.into()),
    };
    let total = resp.header("Content-Length").and_then(|n| n.parse().ok());
    progress.total.store(total.unwrap_or(0), Relaxed);
    let mut body = resp.into_reader().take(MAX_DOWNLOAD);
    let (mut data, mut chunk) = (Vec::new(), vec![0; 64 << 10]);
    loop {
        if progress.cancelled() {
            bail!("cancelled");
        }
        let n = body.read(&mut chunk)?;
        if n == 0 {
            return Ok(data);
        }
        data.extend_from_slice(&chunk[..n]);
        progress.done.store(data.len() as u64, Relaxed);
    }
}

/// Finds `name`'s sha256 in checksums.txt.
fn checksum_for(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let mut f = line.split_whitespace();
        match (f.next(), f.next(), f.next()) {
            (Some(sum), Some(n), None) if n == name => Some(sum.to_lowercase()),
            _ => None,
        }
    })
}

/// Pulls the `sup` file out of a release tar.gz; nothing else is ever written to disk.
fn extract_binary(archive: &[u8]) -> Result<Vec<u8>> {
    let mut tar = tar::Archive::new(MultiGzDecoder::new(archive));
    for entry in tar.entries()? {
        let entry = entry?;
        if entry.header().entry_type() == tar::EntryType::Regular
            && entry.path()?.file_name() == Some("sup".as_ref())
        {
            let mut bin = Vec::new();
            entry.take(MAX_DOWNLOAD + 1).read_to_end(&mut bin)?;
            if bin.len() as u64 > MAX_DOWNLOAD {
                bail!("the sup binary in the archive is too large");
            }
            return Ok(bin);
        }
    }
    bail!("archive has no sup binary")
}

/// Fetches `name`, checks it against checksums.txt and returns the binary inside.
fn download_release(
    agent: &ureq::Agent,
    release: &Release,
    name: &str,
    progress: &Progress,
) -> Result<Vec<u8>> {
    let tag = &release.tag;
    let asset = release
        .asset(name)
        .ok_or_else(|| anyhow!("no release asset for this platform: {tag} has no {name}"))?;
    let sums = release
        .asset("checksums.txt")
        .ok_or_else(|| anyhow!("{tag} has no checksums.txt; refusing an unverified download"))?;
    let sums = download(agent, &sums.url)?;
    let want = checksum_for(&String::from_utf8_lossy(&sums), name)
        .ok_or_else(|| anyhow!("checksums.txt has no entry for {name}"))?;
    let archive = download_counted(agent, &asset.url, progress)?;
    let got: String = Sha256::digest(&archive)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if got != want {
        bail!("checksum mismatch for {name}");
    }
    extract_binary(&archive)
}

fn create_temp(dir: &Path) -> std::io::Result<(PathBuf, fs::File)> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let path = dir.join(format!(".sup-update-{}-{nanos}", std::process::id()));
    // create_new so a planted file or symlink is never written through.
    let file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?;
    Ok((path, file))
}

/// Swaps `path` for `bin` atomically: temp file in the same directory, then rename.
fn replace_binary(path: &Path, bin: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let dir = path.parent().unwrap_or(Path::new("."));
    let (tmp, mut file) = create_temp(dir)?;
    let swapped = file
        .write_all(bin)
        .and_then(|()| file.set_permissions(fs::Permissions::from_mode(0o755)))
        .and_then(|()| {
            drop(file);
            fs::rename(&tmp, path)
        });
    if swapped.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    swapped
}

fn same_path(a: &Path, b: &Path) -> bool {
    let resolve = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    resolve(a) == resolve(b)
}

/// Where `cargo install` puts binaries: `$CARGO_HOME/bin`, or any `.cargo/bin`.
fn in_cargo_bin(dir: &Path, cargo_home: Option<&Path>) -> bool {
    dir.ends_with(".cargo/bin") || cargo_home.is_some_and(|h| same_path(dir, &h.join("bin")))
}

#[derive(Serialize, Deserialize)]
struct UpdateCheck {
    checked: DateTime<Utc>,
    #[serde(default)]
    latest: String,
    /// The release the user chose to skip; the Go app ignores this.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    skipped: String,
}

fn load_update_check(path: &Path) -> Option<UpdateCheck> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn save_update_check(path: &Path, checked: DateTime<Utc>, latest: &str) {
    write_update_check(
        path,
        &UpdateCheck {
            checked,
            latest: latest.to_string(),
            skipped: load_update_check(path).map_or(String::new(), |c| c.skipped),
        },
    );
}

fn write_update_check(path: &Path, check: &UpdateCheck) {
    if let Ok(data) = serde_json::to_vec(check) {
        let _ = fs::write(path, data);
    }
}

/// Returns the cached tag while it is under a day old, else asks GitHub.
fn latest_known_release(
    path: &Path,
    now: DateTime<Utc>,
    fetch: impl FnOnce() -> Result<String>,
) -> String {
    if let Some(c) = load_update_check(path)
        && now > c.checked
        && now - c.checked < TimeDelta::hours(UPDATE_CHECK_HOURS)
    {
        return c.latest;
    }
    let tag = fetch().unwrap_or_default();
    // Failures are recorded too, so being offline doesn't mean a request every launch.
    save_update_check(path, now, &tag);
    tag
}

fn newer_release(
    current: &str,
    path: &Path,
    now: DateTime<Utc>,
    fetch: impl FnOnce() -> Result<String>,
) -> Option<String> {
    if current == "dev" {
        return None;
    }
    let tag = latest_known_release(path, now, fetch);
    if load_update_check(path).is_some_and(|c| !tag.is_empty() && c.skipped == tag) {
        return None;
    }
    // The cache file is shared, so what it holds is checked like an API reply.
    (!tag.chars().any(char::is_control) && newer_version(&tag, current)).then_some(tag)
}

fn update_check_path() -> PathBuf {
    cache_dir().join("update-check.json")
}

/// The newer release tag, if any. Blocks on the network, and never installs anything.
pub fn check_for_update() -> Option<String> {
    if std::env::var("SUP_NO_UPDATE_CHECK").is_ok_and(|v| v == "1") {
        return None;
    }
    newer_release(current_version(), &update_check_path(), Utc::now(), || {
        let agent = http_agent(Duration::from_secs(10));
        let token = cached_gh_token_optional();
        Ok(fetch_latest_release(&agent, DEFAULT_GITHUB_API, token.as_deref())?.tag)
    })
}

struct Updater<'a> {
    api: &'a str,
    token: Option<&'a str>,
    current: &'a str,
    exe: &'a Path,
    check_path: &'a Path,
}

impl Updater<'_> {
    /// The latest release, if it's newer than this build.
    fn check(&self) -> Result<Option<Release>> {
        let agent = http_agent(Duration::from_secs(30));
        let release = fetch_latest_release(&agent, self.api, self.token)
            .map_err(|e| anyhow!("checking the latest release: {e:#}"))?;
        save_update_check(self.check_path, Utc::now(), &release.tag);
        Ok(newer_version(&release.tag, self.current).then_some(release))
    }

    fn run(&self) -> Result<()> {
        let Updater { current, exe, .. } = *self;
        let Some(release) = self.check()? else {
            println!("sup {current} is already the latest version.");
            return Ok(());
        };
        let tag = &release.tag;
        // Fail on permissions before downloading anything.
        check_writable(exe)?;
        println!("Updating sup {current} → {tag}...");
        install(&release, exe, &Progress::default())?;
        println!("Updated {} to {tag}.", exe.display());
        Ok(())
    }
}

fn check_writable(exe: &Path) -> Result<()> {
    let dir = exe.parent().unwrap_or(Path::new("."));
    match create_temp(dir) {
        Ok((probe, _)) => {
            let _ = fs::remove_file(probe);
            Ok(())
        }
        Err(e) if e.kind() == ErrorKind::PermissionDenied => bail!(
            "no write permission to {}.\nReinstall to ~/.local/bin (no sudo needed):\n  curl -sSL https://raw.githubusercontent.com/{RELEASE_REPO}/main/install.sh | bash",
            dir.display()
        ),
        Err(e) => Err(e.into()),
    }
}

/// Downloads a release, verifies it and puts it in place of `exe`.
fn install(release: &Release, exe: &Path, progress: &Progress) -> Result<()> {
    let agent = http_agent(Duration::from_secs(120));
    let name = asset_name(std::env::consts::OS, std::env::consts::ARCH);
    let bin = download_release(&agent, release, &name, progress)?;
    if !progress.leave_download(INSTALLING) {
        bail!("cancelled");
    }
    let replaced = replace_binary(exe, &bin);
    progress.state.store(ENDED, Publish);
    replaced.with_context(|| format!("replacing {}", exe.display()))
}

/// This program's file, if `sup update` may replace it.
fn own_binary() -> Result<PathBuf> {
    let exe = fs::canonicalize(std::env::current_exe()?)?;
    let cargo_home = std::env::var_os("CARGO_HOME").map(PathBuf::from);
    if exe
        .parent()
        .is_some_and(|dir| in_cargo_bin(dir, cargo_home.as_deref()))
    {
        bail!(
            "sup was installed with `cargo install`; update it with:\n  cargo install --git https://github.com/{RELEASE_REPO} sup --locked"
        );
    }
    Ok(exe)
}

/// A newer release, and why it can't be installed from here, if it can't.
pub type Found = Option<(Release, Option<String>)>;

/// Asks GitHub now, whatever the daily check last said.
pub fn check_now() -> Result<Found> {
    let token = cached_gh_token_optional();
    let found = Updater {
        api: DEFAULT_GITHUB_API,
        token: token.as_deref(),
        current: current_version(),
        exe: Path::new(""),
        check_path: &update_check_path(),
    }
    .check()?;
    Ok(found.map(|release| {
        let blocked = own_binary().and_then(|exe| check_writable(&exe));
        (release, blocked.err().map(|e| format!("{e:#}")))
    }))
}

/// Installs over this program and returns its path, to restart from.
pub fn install_now(release: &Release, progress: &Progress) -> Result<PathBuf> {
    let exe = own_binary()?;
    install(release, &exe, progress)?;
    Ok(exe)
}

/// Stops the footer hint for one release.
pub fn skip_release(tag: &str) {
    skip_release_in(&update_check_path(), tag);
}

fn skip_release_in(path: &Path, tag: &str) {
    let mut check = load_update_check(path).unwrap_or(UpdateCheck {
        checked: Utc::now(),
        latest: tag.to_string(),
        skipped: String::new(),
    });
    check.skipped = tag.to_string();
    write_update_check(path, &check);
}

/// `sup update`.
pub fn run_update() -> Result<()> {
    let exe = own_binary()?;
    // The token is optional; it only raises the rate limit.
    let token = load_gh_token().ok();
    Updater {
        api: DEFAULT_GITHUB_API,
        token: token.as_deref(),
        current: current_version(),
        exe: &exe,
        check_path: &update_check_path(),
    }
    .run()
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::{Arc, Mutex};

    type Requests = Arc<Mutex<Vec<String>>>;

    /// Serves `route(path, request_head, base_url)` and records each request head.
    fn serve(
        route: impl Fn(&str, &str, &str) -> (u16, String, Vec<u8>) + Send + 'static,
    ) -> (String, Requests) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let seen: Requests = Requests::default();
        let (url, log) = (base.clone(), seen.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut head = String::new();
                while reader.read_line(&mut head).unwrap_or(0) > 2 {}
                let path = head.split_whitespace().nth(1).unwrap_or("").to_string();
                log.lock().unwrap().push(head.clone());
                let (status, headers, body) = route(&path, &head, &url);
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n",
                    body.len()
                );
                let _ = stream.write_all(&body);
            }
        });
        (base, seen)
    }

    fn ok(body: impl Into<Vec<u8>>) -> (u16, String, Vec<u8>) {
        (200, String::new(), body.into())
    }

    fn release_json(tag: &str, base: &str, name: &str) -> String {
        serde_json::json!({"tag_name": tag, "assets": [
            {"name": name, "browser_download_url": format!("{base}/a")},
            {"name": "checksums.txt", "browser_download_url": format!("{base}/sums")},
        ]})
        .to_string()
    }

    fn tar_gz(entries: &[(&str, tar::EntryType, &[u8])]) -> Vec<u8> {
        let mut tar = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::default()));
        for (name, kind, body) in entries {
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(*kind);
            h.set_mode(0o755);
            h.set_size(body.len() as u64);
            tar.append_data(&mut h, name, *body).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap()
    }

    fn sums_line(archive: &[u8], name: &str) -> String {
        let hex: String = Sha256::digest(archive)
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect();
        format!("{hex}  {name}\n")
    }

    fn agent() -> ureq::Agent {
        ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(5))
            .redirect_auth_headers(ureq::RedirectAuthHeaders::Never)
            .build()
    }

    #[test]
    fn newer_version_compares_releases_numerically() {
        for (latest, current, want) in [
            ("v0.5.9", "0.5.8", true),
            ("v0.5.9", "v0.5.9", false),
            ("v0.5.10", "v0.5.9", true),
            ("v0.6.0", "v0.5.99", true),
            ("v1.0.0", "v0.9.9", true),
            ("v0.5.8", "v0.5.9", false),
            ("v0.5.9", "v0.5.9-3-gabc123", false),
            ("v0.5.9", "dev", true),
            ("1.2.0", "v1.1.0", true),
            ("garbage", "v0.5.9", false),
            ("v1.2", "v0.5.9", false),
            ("v1.2.3.4", "v0.5.9", false),
            ("", "v0.5.9", false),
        ] {
            assert_eq!(
                newer_version(latest, current),
                want,
                "{latest} vs {current}"
            );
        }
    }

    #[test]
    fn asset_names_keep_go_platform_names() {
        assert_eq!(asset_name("macos", "aarch64"), "sup_darwin_arm64.tar.gz");
        assert_eq!(asset_name("macos", "x86_64"), "sup_darwin_amd64.tar.gz");
        assert_eq!(asset_name("linux", "x86_64"), "sup_linux_amd64.tar.gz");
        assert_eq!(asset_name("linux", "aarch64"), "sup_linux_arm64.tar.gz");
    }

    #[test]
    fn missing_asset_or_checksums_is_refused() {
        let release = |names: &[&str]| Release {
            tag: "v1.0.0".into(),
            notes: String::new(),
            assets: names
                .iter()
                .map(|n| Asset {
                    name: n.to_string(),
                    url: String::new(),
                })
                .collect(),
        };
        let err = |r: Release| {
            download_release(&agent(), &r, "sup_linux_amd64.tar.gz", &Progress::default())
                .unwrap_err()
                .to_string()
        };
        assert!(err(release(&["checksums.txt"])).contains("no release asset"));
        assert!(err(release(&["sup_linux_amd64.tar.gz"])).contains("refusing an unverified"));
    }

    #[test]
    fn download_verifies_the_checksum() {
        let name = "sup_linux_arm64.tar.gz";
        let archive = tar_gz(&[("sup", tar::EntryType::Regular, b"binary")]);
        let sums = Arc::new(Mutex::new(sums_line(&archive, name)));
        let served = sums.clone();
        let (base, _) = serve(move |path, _, base| match path {
            "/a" => ok(archive.clone()),
            "/sums" => ok(served.lock().unwrap().clone()),
            _ => ok(release_json("v1.2.3", base, name)),
        });
        let release = fetch_latest_release(&agent(), &base, None).unwrap();
        assert_eq!(release.tag, "v1.2.3");
        assert_eq!(
            download_release(&agent(), &release, name, &Progress::default()).unwrap(),
            b"binary"
        );

        *sums.lock().unwrap() = format!("{}  {name}\n", "0".repeat(64));
        let err = download_release(&agent(), &release, name, &Progress::default()).unwrap_err();
        assert!(err.to_string().contains("checksum mismatch"), "{err}");

        *sums.lock().unwrap() = "abc  other.tar.gz\n".into();
        let err = download_release(&agent(), &release, name, &Progress::default()).unwrap_err();
        assert!(err.to_string().contains("no entry"), "{err}");
    }

    #[test]
    fn only_a_regular_entry_named_sup_is_extracted() {
        use tar::EntryType::{Directory, Regular, Symlink};
        let archive = tar_gz(&[
            ("sup", Symlink, b""),
            ("dir/sup", Directory, b""),
            ("README.md", Regular, b"readme"),
            ("sup", Regular, b"real"),
        ]);
        assert_eq!(extract_binary(&archive).unwrap(), b"real");
        let none = tar_gz(&[("sup", Symlink, b""), ("superb", Regular, b"no")]);
        assert!(extract_binary(&none).is_err());
        assert!(extract_binary(b"not a gzip").is_err());
    }

    #[test]
    fn extracts_from_a_system_tar_archive() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["LICENSE", "README.md", "sup"] {
            fs::write(dir.path().join(name), name).unwrap();
        }
        let status = std::process::Command::new("tar")
            .env("COPYFILE_DISABLE", "1")
            .args(["-czf", "a.tar.gz", "LICENSE", "README.md", "sup"])
            .current_dir(dir.path())
            .status()
            .unwrap();
        assert!(status.success());
        let archive = fs::read(dir.path().join("a.tar.gz")).unwrap();
        assert_eq!(extract_binary(&archive).unwrap(), b"sup");
    }

    #[test]
    fn replace_binary_is_atomic_and_leaves_no_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sup");
        fs::write(&path, "old").unwrap();
        replace_binary(&path, b"new").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);

        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o555)).unwrap();
        let result = replace_binary(&path, b"newer");
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
        assert!(result.is_err());
        assert_eq!(fs::read(&path).unwrap(), b"new");
    }

    #[test]
    fn update_check_asks_at_most_once_a_day() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("update-check.json");
        let mut calls = 0;
        let now = Utc::now();
        for (hours, want_calls) in [(0, 1), (23, 1), (25, 2)] {
            let got = latest_known_release(&path, now + TimeDelta::hours(hours), || {
                calls += 1;
                Ok("v9.9.9".into())
            });
            assert_eq!((got.as_str(), calls), ("v9.9.9", want_calls), "+{hours}h");
        }

        let path = dir.path().join("failed.json");
        let mut fails = 0;
        for hours in [0, 1] {
            latest_known_release(&path, now + TimeDelta::hours(hours), || {
                fails += 1;
                bail!("offline")
            });
        }
        assert_eq!(fails, 1);
    }

    #[test]
    fn update_check_file_is_shared_with_go() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("update-check.json");
        // As Go's json.Marshal writes it: nanoseconds and a local offset.
        fs::write(
            &path,
            r#"{"checked":"2026-12-22T09:00:00.123456789-05:00","latest":"v2.0.0"}"#,
        )
        .unwrap();
        let now = "2026-12-22T15:00:00Z".parse().unwrap();
        let got = newer_release("1.0.0", &path, now, || bail!("must use the cache"));
        assert_eq!(got.as_deref(), Some("v2.0.0"));

        save_update_check(&path, now, "v2.1.0");
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            r#"{"checked":"2026-12-22T15:00:00Z","latest":"v2.1.0"}"#
        );
    }

    #[test]
    fn dev_builds_and_hostile_tags_get_no_hint() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("update-check.json");
        let now = Utc::now();
        assert_eq!(newer_release("dev", &path, now, || panic!("fetched")), None);
        let got = newer_release("1.0.0", &path, now, || Ok("v2.0.0-\u{1b}[2J".into()));
        assert_eq!(got, None);

        let (base, _) = serve(|_, _, _| ok(r#"{"tag_name":"v2.0.0-\u001b[2J"}"#));
        assert!(fetch_latest_release(&agent(), &base, None).is_err());
    }

    #[test]
    fn rejected_token_is_retried_without_it() {
        let (base, seen) = serve(|_, head, _| {
            if head.contains("Authorization:") {
                (
                    401,
                    String::new(),
                    br#"{"message":"Bad credentials"}"#.to_vec(),
                )
            } else {
                ok(r#"{"tag_name":"v1.0.0"}"#)
            }
        });
        let release = fetch_latest_release(&agent(), &base, Some("fake")).unwrap();
        assert_eq!(release.tag, "v1.0.0");
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert!(seen[0].contains("Authorization: Bearer fake"));
    }

    #[test]
    fn api_errors_carry_githubs_message() {
        let (base, _) = serve(|_, _, _| {
            (
                403,
                String::new(),
                br#"{"message":"rate limited"}"#.to_vec(),
            )
        });
        let err = fetch_latest_release(&agent(), &base, None).err().unwrap();
        assert_eq!(err.to_string(), "rate limited");
    }

    #[test]
    fn redirects_never_carry_the_token() {
        let (other, seen) = serve(|_, _, _| ok(r#"{"tag_name":"v1.0.0"}"#));
        // localhost vs 127.0.0.1 makes the target a different host.
        let target = other.replace("127.0.0.1", "localhost");
        let (base, _) =
            serve(move |_, _, _| (302, format!("Location: {target}/x\r\n"), Vec::new()));
        let agent = http_agent(Duration::from_secs(5));
        fetch_latest_release(&agent, &base, Some("fake")).unwrap();
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert!(
            !seen[0].to_lowercase().contains("authorization"),
            "{}",
            seen[0]
        );
    }

    #[test]
    fn update_replaces_the_binary_only_when_newer() {
        let name = asset_name(std::env::consts::OS, std::env::consts::ARCH);
        let archive = tar_gz(&[("sup", tar::EntryType::Regular, b"new")]);
        let sums = sums_line(&archive, &name);
        let (base, seen) = serve(move |path, _, base| match path {
            "/a" => ok(archive.clone()),
            "/sums" => ok(sums.clone()),
            _ => ok(release_json("v1.2.3", base, &name)),
        });
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("sup");
        let check_path = dir.path().join("update-check.json");
        fs::write(&exe, "old").unwrap();
        let mut updater = Updater {
            api: &base,
            token: None,
            current: "1.2.3",
            exe: &exe,
            check_path: &check_path,
        };
        updater.run().unwrap();
        assert_eq!(fs::read(&exe).unwrap(), b"old");
        assert_eq!(seen.lock().unwrap().len(), 1);

        updater.current = "1.2.2";
        updater.run().unwrap();
        assert_eq!(fs::read(&exe).unwrap(), b"new");
        assert_eq!(load_update_check(&check_path).unwrap().latest, "v1.2.3");
    }

    #[test]
    fn downloads_report_progress_and_can_be_cancelled() {
        let name = asset_name(std::env::consts::OS, std::env::consts::ARCH);
        let archive = tar_gz(&[("sup", tar::EntryType::Regular, b"new")]);
        let (size, sums) = (archive.len() as u64, sums_line(&archive, &name));
        let (base, _) = serve(move |path, _, base| match path {
            "/a" => ok(archive.clone()),
            "/sums" => ok(sums.clone()),
            _ => ok(release_json("v1.2.3", base, &name)),
        });
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("sup");
        fs::write(&exe, "old").unwrap();
        let release = fetch_latest_release(&agent(), &base, None).unwrap();

        let progress = Progress::default();
        assert!(progress.cancel());
        let err = install(&release, &exe, &progress).unwrap_err();
        assert_eq!(err.to_string(), "cancelled");
        assert_eq!(fs::read(&exe).unwrap(), b"old");

        let progress = Progress::default();
        install(&release, &exe, &progress).unwrap();
        assert_eq!(fs::read(&exe).unwrap(), b"new");
        assert_eq!(progress.done.load(Relaxed), size);
        assert_eq!(progress.total.load(Relaxed), size);
        assert!(!progress.cancel(), "too late to cancel");
    }

    #[test]
    fn a_skipped_release_gives_no_hint_until_the_next_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("update-check.json");
        let now = Utc::now();
        let hint = |hours, tag: &str| {
            newer_release("1.0.0", &path, now + TimeDelta::hours(hours), || {
                Ok(tag.to_string())
            })
        };
        assert_eq!(hint(0, "v1.1.0").as_deref(), Some("v1.1.0"));
        skip_release_in(&path, "v1.1.0");
        assert_eq!(hint(1, "unused"), None);
        assert_eq!(hint(25, "v1.1.0"), None, "still skipped after a new check");
        assert_eq!(hint(50, "v1.2.0").as_deref(), Some("v1.2.0"));
    }

    #[test]
    fn cargo_installs_are_recognised() {
        let home = Path::new("/opt/cargo");
        assert!(in_cargo_bin(Path::new("/home/u/.cargo/bin"), None));
        assert!(in_cargo_bin(Path::new("/opt/cargo/bin"), Some(home)));
        assert!(!in_cargo_bin(Path::new("/home/u/.local/bin"), Some(home)));
    }
}
