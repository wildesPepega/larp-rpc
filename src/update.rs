//! Updates from the GitHub releases: look for a newer release, download its binary, check it
//! against the release's SHA256SUMS, put it in place of this executable and start it. The swap
//! waits until no game is running, so Discord is never interrupted mid-session.
//!
//! A stable version only moves to stable releases; a prerelease (beta) also takes newer betas.

use crate::http;
use crate::version::Version;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub const REPO: &str = "wildesPepega/larp-rpc";
#[cfg(target_os = "linux")]
pub const ASSET: &str = "larp-rpc-x86_64-linux";
#[cfg(windows)]
pub const ASSET: &str = "larp-rpc-x86_64-windows.exe";
const SUMS: &str = "SHA256SUMS";
/// Passed to the new version, which then waits for this one to end.
pub const AFTER_UPDATE: &str = "--after-update";

const FIRST_CHECK: Duration = Duration::from_secs(60);
const CHECK_EVERY: Duration = Duration::from_secs(6 * 3600);
const RETRY_AFTER: Duration = Duration::from_secs(3600);

#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    pub version: Version,
    pub tag: String,
    pub binary_url: String,
    pub sums_url: String,
}

fn api_url() -> String {
    std::env::var("LARP_RPC_UPDATE_API")
        .ok()
        .filter(|u| !u.is_empty())
        .unwrap_or_else(|| format!("https://api.github.com/repos/{REPO}/releases?per_page=30"))
}

/// Asks GitHub for the newest applicable release above this version.
pub fn latest() -> Result<Option<Release>, String> {
    let list = http::get(&api_url()).map_err(|e| e.to_string())?;
    let list: Value = serde_json::from_slice(&list).map_err(|e| format!("release list: {e}"))?;
    Ok(pick(&list, &Version::current()))
}

/// The newest release above `current` that carries this platform's binary and SHA256SUMS.
pub fn pick(releases: &Value, current: &Version) -> Option<Release> {
    let mut best: Option<Release> = None;
    for r in releases.as_array()? {
        if r["draft"].as_bool() == Some(true) {
            continue;
        }
        let Some(tag) = r["tag_name"].as_str() else {
            continue;
        };
        let Some(version) = Version::parse(tag) else {
            continue;
        };
        if version <= *current || (version.is_prerelease() && !current.is_prerelease()) {
            continue;
        }
        let url = |name: &str| {
            r["assets"].as_array()?.iter().find_map(|a| {
                (a["name"].as_str() == Some(name))
                    .then(|| a["browser_download_url"].as_str().map(str::to_string))
                    .flatten()
            })
        };
        let (Some(binary_url), Some(sums_url)) = (url(ASSET), url(SUMS)) else {
            continue;
        };
        if best.as_ref().is_none_or(|b| version > b.version) {
            best = Some(Release {
                version,
                tag: tag.to_string(),
                binary_url,
                sums_url,
            });
        }
    }
    best
}

/// The hash for `name` in a `sha256sum` listing (`<hex>  <name>` or `<hex> *<name>`).
pub fn expected_sum(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|l| {
        let (hash, file) = l.trim().split_once(char::is_whitespace)?;
        (file.trim().trim_start_matches('*') == name && hash.len() == 64)
            .then(|| hash.to_ascii_lowercase())
    })
}

pub fn sha256_hex(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// This executable, if this user may replace it (not in a package-managed or read-only place,
/// not a development build).
pub fn replaceable() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let shown = exe.display().to_string();
    let parts: Vec<_> = exe
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    if parts
        .windows(2)
        .any(|w| w[0] == "target" && (w[1] == "debug" || w[1] == "release"))
    {
        return Err(format!("{shown} is a development build"));
    }
    let dir = exe.parent().ok_or("no folder")?;
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::MetadataExt;
        let owner = std::fs::metadata(&exe).map_err(|e| e.to_string())?.uid();
        let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
        let writable = unsafe { libc::access(c.as_ptr(), libc::W_OK) } == 0;
        if owner != unsafe { libc::getuid() } || !writable {
            return Err(format!(
                "{shown} belongs to another user or its folder is read-only"
            ));
        }
    }
    #[cfg(windows)]
    {
        let probe = dir.join(".larp-rpc-write-test");
        std::fs::write(&probe, b"")
            .and_then(|()| std::fs::remove_file(&probe))
            .map_err(|_| format!("{} is read-only for this user", dir.display()))?;
    }
    Ok(exe)
}

/// Downloads `r`'s binary next to `exe` and checks it. Returns the new file.
pub fn download(r: &Release, exe: &Path) -> Result<PathBuf, String> {
    let bin = http::get(&r.binary_url).map_err(|e| format!("download: {e}"))?;
    let sums = http::get(&r.sums_url).map_err(|e| format!("download {SUMS}: {e}"))?;
    let want = expected_sum(&String::from_utf8_lossy(&sums), ASSET)
        .ok_or_else(|| format!("{SUMS} of {} has no line for {ASSET}", r.tag))?;
    let got = sha256_hex(&bin);
    if got != want {
        return Err(format!(
            "{ASSET} of {}: checksum {got}, expected {want}",
            r.tag
        ));
    }
    let name = exe
        .file_name()
        .ok_or("no file name")?
        .to_string_lossy()
        .into_owned();
    let new = exe.with_file_name(format!(".{name}.new"));
    std::fs::write(&new, &bin).map_err(|e| format!("{}: {e}", new.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| e.to_string())?;
    }
    Ok(new)
}

fn restart_args() -> Vec<std::ffi::OsString> {
    let mut args: Vec<_> = std::env::args_os()
        .skip(1)
        .filter(|a| a != AFTER_UPDATE)
        .collect();
    args.push(AFTER_UPDATE.into());
    args
}

/// Puts `new` in place of `exe`. The running program goes on unchanged.
pub fn install(new: &Path, exe: &Path) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        std::fs::rename(new, exe).map_err(|e| format!("replace {}: {e}", exe.display()))
    }
    #[cfg(windows)]
    {
        // a running .exe cannot be overwritten, but it can be renamed
        let mut old = exe.with_extension("exe.old");
        if old.exists() && std::fs::remove_file(&old).is_err() {
            old = exe.with_extension(format!("exe.old-{}", std::process::id()));
        }
        std::fs::rename(exe, &old).map_err(|e| format!("move {} aside: {e}", exe.display()))?;
        std::fs::rename(new, exe).map_err(|e| {
            let _ = std::fs::rename(&old, exe);
            format!("put the new version in place: {e}")
        })
    }
}

/// Puts `new` in place of `exe` and starts it. On Linux this replaces the running program and
/// only returns on failure; on Windows it starts the new one, and the caller has to quit.
pub fn apply(new: &Path, exe: &Path) -> Result<(), String> {
    install(new, exe)?;
    let mut cmd = std::process::Command::new(exe);
    cmd.args(restart_args());
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        Err(format!("start {}: {}", exe.display(), cmd.exec()))
    }
    #[cfg(windows)]
    {
        cmd.spawn()
            .map(drop)
            .map_err(|e| format!("start {}: {e}", exe.display()))
    }
}

/// Removes what an update left next to the executable (Windows: the renamed old version).
pub fn cleanup() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let (Some(dir), Some(name)) = (exe.parent(), exe.file_name()) else {
        return;
    };
    let name = name.to_string_lossy().into_owned();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let f = entry.file_name().to_string_lossy().into_owned();
        if f.starts_with(&format!("{name}.old")) || f == format!(".{name}.new") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

enum Found {
    UpToDate,
    /// Downloaded and checked, waiting to be put in place.
    Ready(Release, PathBuf),
    /// Newer, but this executable cannot be replaced.
    Manual(Release),
}

pub enum Tick {
    Nothing,
    /// The new version runs; this one has to quit (Windows).
    Quit,
}

/// The updater as the watcher drives it, one tick per poll.
pub struct Updater {
    automatic: bool,
    exe: Result<PathBuf, String>,
    next_check: Instant,
    job: Option<JoinHandle<Result<Found, String>>>,
    ready: Option<(Release, PathBuf)>,
    notice: String,
    last_error: String,
}

impl Updater {
    pub fn new(automatic: bool) -> Updater {
        let exe = replaceable();
        if let Err(why) = &exe {
            log!("updates are not installed automatically: {why}");
        }
        Updater {
            automatic,
            exe,
            next_check: Instant::now() + FIRST_CHECK,
            job: None,
            ready: None,
            notice: String::new(),
            last_error: String::new(),
        }
    }

    /// One line for the tray ("" when there is nothing to say).
    pub fn notice(&self) -> &str {
        &self.notice
    }

    /// `idle`: no game runs, so the swap may happen. `check_now`: the user asked.
    pub fn tick(&mut self, idle: bool, check_now: bool) -> Tick {
        if self.job.as_ref().is_some_and(JoinHandle::is_finished) {
            let result = self
                .job
                .take()
                .unwrap()
                .join()
                .unwrap_or(Err("update check crashed".into()));
            match result {
                Ok(Found::UpToDate) => {
                    self.notice.clear();
                    self.next_check = Instant::now() + CHECK_EVERY;
                }
                Ok(Found::Ready(r, path)) => {
                    log!("update {} downloaded and verified", r.tag);
                    self.notice = format!("Update {} installs when the game is closed", r.tag);
                    self.ready = Some((r, path));
                }
                Ok(Found::Manual(r)) => {
                    self.notice = format!("Update {} available (install it again)", r.tag);
                    self.next_check = Instant::now() + CHECK_EVERY;
                }
                Err(e) => {
                    if e != self.last_error {
                        log!("update check failed: {e}");
                        self.last_error = e;
                    }
                    self.next_check = Instant::now() + RETRY_AFTER;
                }
            }
        }
        if let (Some((r, path)), true, Ok(exe)) = (&self.ready, idle, &self.exe) {
            log!("updating to {}", r.tag);
            match apply(path, exe) {
                Ok(()) => return Tick::Quit,
                Err(e) => {
                    log!("update failed: {e}");
                    self.notice = format!("Update {} failed (see the log)", r.tag);
                    self.ready = None;
                    self.next_check = Instant::now() + RETRY_AFTER;
                }
            }
        }
        let due = self.automatic && Instant::now() >= self.next_check;
        if self.job.is_none() && self.ready.is_none() && (due || check_now) {
            let exe = self.exe.clone();
            self.next_check = Instant::now() + CHECK_EVERY;
            self.job = Some(std::thread::spawn(move || {
                let Some(r) = latest()? else {
                    return Ok(Found::UpToDate);
                };
                match exe {
                    Ok(exe) => download(&r, &exe).map(|path| Found::Ready(r, path)),
                    Err(_) => Ok(Found::Manual(r)),
                }
            }));
        }
        Tick::Nothing
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rel(tag: &str, pre: bool, assets: &[&str]) -> Value {
        let assets: Vec<Value> = assets
            .iter()
            .map(|n| json!({"name": n, "browser_download_url": format!("https://x/{tag}/{n}")}))
            .collect();
        json!({"tag_name": tag, "prerelease": pre, "draft": false, "assets": assets})
    }

    #[test]
    fn picks_newest_applicable_release() {
        let all = [ASSET, SUMS];
        let list = json!([
            rel("v0.4.0-beta.1", true, &all),
            rel("v0.3.1", false, &[ASSET]), // no SHA256SUMS: skipped
            rel("v0.3.0", false, &all),
            rel("v0.2.0-beta.1", true, &all),
            {"tag_name": "v9.0.0", "draft": true, "assets": []},
        ]);
        let stable = Version::parse("0.2.0").unwrap();
        assert_eq!(pick(&list, &stable).unwrap().tag, "v0.3.0");
        let beta = Version::parse("0.2.0-beta.1").unwrap();
        let r = pick(&list, &beta).unwrap();
        assert_eq!(r.tag, "v0.4.0-beta.1");
        assert_eq!(r.binary_url, format!("https://x/v0.4.0-beta.1/{ASSET}"));
        assert!(pick(&list, &Version::parse("0.4.0").unwrap()).is_none());
    }

    #[test]
    fn checksums() {
        let h = sha256_hex(b"abc");
        assert_eq!(
            h,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let sums = format!("{h}  {ASSET}\n{} *other\n", "0".repeat(64));
        assert_eq!(expected_sum(&sums, ASSET), Some(h));
        assert_eq!(expected_sum(&sums, "other"), Some("0".repeat(64)));
        assert_eq!(expected_sum(&sums, "missing"), None);
    }
}
