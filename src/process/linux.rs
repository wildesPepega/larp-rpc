//! Linux: larp.exe runs under Wine/Proton, so it is an ordinary Linux process whose memory is
//! readable through `/proc/<pid>/mem`.
//!
//! With `kernel.yama.ptrace_scope = 1` (the default on most distributions) only an ancestor of the
//! game, or a program with `CAP_SYS_PTRACE`, may open that file. `larp-rpc run` is such an
//! ancestor (it starts the launcher as a child subreaper, so Wine's orphaned processes stay its
//! descendants); the systemd service needs the capability.

use super::{reader, Candidate, Memory, Region};
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// `/proc/<pid>/mem`, opened once, and the pid for `/proc/<pid>/maps`.
struct Proc {
    pid: String,
    mem: File,
}

impl Memory for Proc {
    fn read_some(&self, addr: u64, buf: &mut [u8]) -> io::Result<usize> {
        match self.mem.read_at(buf, addr) {
            // EIO: the first page is not mapped
            Err(e) if e.raw_os_error() == Some(libc::EIO) => Ok(0),
            r => r,
        }
    }

    fn regions(&self) -> io::Result<Vec<Region>> {
        Ok(parse_maps(&fs::read_to_string(format!(
            "/proc/{}/maps",
            self.pid
        ))?))
    }
}

pub(crate) fn parse_maps(maps: &str) -> Vec<Region> {
    let mut out = Vec::new();
    for line in maps.lines() {
        let mut f = line.split_ascii_whitespace();
        let (Some(range), Some(perms), Some(offset), Some(_dev), Some(_inode)) =
            (f.next(), f.next(), f.next(), f.next(), f.next())
        else {
            continue;
        };
        let path = f.collect::<Vec<_>>().join(" ");
        // device memory (GPU buffers) and kernel pseudo-mappings are never of interest
        if !perms.starts_with('r') || path.starts_with("/dev/") || path.starts_with('[') {
            continue;
        }
        let Some((a, b)) = range.split_once('-') else {
            continue;
        };
        let (Ok(start), Ok(end)) = (u64::from_str_radix(a, 16), u64::from_str_radix(b, 16)) else {
            continue;
        };
        let image_start = u64::from_str_radix(offset, 16) == Ok(0);
        out.push(Region {
            start,
            end,
            perms: perms[..3].to_string(),
            path,
            image_start,
        });
    }
    out
}

pub fn find_candidates(ancestor: Option<u32>) -> Vec<Candidate> {
    let me = std::process::id();
    let mut out = Vec::new();
    let Ok(dir) = fs::read_dir("/proc") else {
        return out;
    };
    for entry in dir.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|s| s.parse::<u32>().ok())
        else {
            continue;
        };
        if pid == me {
            continue;
        }
        let Ok(cmdline) = fs::read(format!("/proc/{pid}/cmdline")) else {
            continue;
        };
        if !contains_ci(&cmdline, b"larp.exe") || !is_users_game(pid) {
            continue;
        }
        if ancestor.is_some_and(|a| !descends_from(pid, a)) {
            continue;
        }
        let comm = fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
        let argv0 = cmdline.split(|&b| b == 0).next().unwrap_or_default();
        let likely = comm.trim_end().eq_ignore_ascii_case("larp.exe")
            || argv0.len() >= 8 && argv0[argv0.len() - 8..].eq_ignore_ascii_case(b"larp.exe");
        let Some(started) = start_time(pid) else {
            continue;
        };
        let mut mem = File::open(format!("/proc/{pid}/mem")).map(|mem| {
            Arc::new(Proc {
                pid: pid.to_string(),
                mem,
            }) as Arc<dyn Memory>
        });
        // not allowed directly: through the reading helper, if it is installed
        if likely && matches!(&mem, Err(e) if e.kind() == io::ErrorKind::PermissionDenied) {
            if let Some(m) = helper().and_then(|c| c.open(pid).ok()) {
                mem = Ok(m);
            }
        }
        out.push(Candidate {
            pid,
            started,
            likely,
            mem,
            data_dir: data_dir(pid),
        });
    }
    out
}

/// Whether `pid` is a child, grandchild, ... of `ancestor`.
fn descends_from(mut pid: u32, ancestor: u32) -> bool {
    for _ in 0..64 {
        let Some(parent) = fs::read_to_string(format!("/proc/{pid}/stat"))
            .ok()
            .and_then(|s| {
                s.rsplit_once(')')?
                    .1
                    .split_whitespace()
                    .nth(1)?
                    .parse::<u32>()
                    .ok()
            })
        else {
            return false;
        };
        if parent == ancestor {
            return true;
        }
        if parent <= 1 {
            return false;
        }
        pid = parent;
    }
    false
}

/// The reading helper, started on first use and again after it ended.
fn helper() -> Option<Arc<reader::Client>> {
    static HELPER: Mutex<Option<Arc<reader::Client>>> = Mutex::new(None);
    let mut h = HELPER.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(c) = h.as_ref() {
        if c.alive() {
            return Some(c.clone());
        }
    }
    *h = reader::Client::spawn().ok();
    h.clone()
}

/// Whether `pid` belongs wholly to this user: every uid and gid is ours, and the kernel has not
/// marked it non-dumpable (then `/proc/<pid>` belongs to root). The same rules as ptrace's own, so
/// CAP_SYS_PTRACE (ours or the helper's) never reaches a set-id or protected process.
pub fn is_users_game(pid: u32) -> bool {
    use std::os::unix::fs::MetadataExt;
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
    if fs::metadata(format!("/proc/{pid}")).map(|m| m.uid()).ok() != Some(uid) {
        return false;
    }
    let Ok(status) = fs::read_to_string(format!("/proc/{pid}/status")) else {
        return false;
    };
    let all = |key: &str, want: u32| {
        status
            .lines()
            .find_map(|l| l.strip_prefix(key))
            .is_some_and(|ids| {
                let ids: Vec<_> = ids
                    .split_whitespace()
                    .map(|i| i.parse::<u32>().ok())
                    .collect();
                ids.len() == 4 && ids.iter().all(|i| *i == Some(want))
            })
    };
    let cmdline = fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    all("Uid:", uid) && all("Gid:", gid) && contains_ci(&cmdline, b"larp.exe")
}

/// Whether the process `pid` that started at `started` still runs.
pub fn alive(pid: u32, started: u64) -> bool {
    start_time(pid) == Some(started)
}

/// This process's own memory (for the tests).
#[cfg(test)]
pub fn open_self() -> io::Result<Arc<dyn Memory>> {
    let mem = File::open("/proc/self/mem")?;
    Ok(Arc::new(Proc {
        pid: std::process::id().to_string(),
        mem,
    }))
}

/// None if this process may read other processes' memory, else why not and what to do.
pub fn access_problem() -> Option<String> {
    let scope = fs::read_to_string("/proc/sys/kernel/yama/ptrace_scope")
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .unwrap_or(0);
    if scope == 0 || (scope <= 2 && (has_cap_sys_ptrace() || reader::installed())) {
        return None;
    }
    let exe = std::env::current_exe().map(|p| p.display().to_string());
    let exe = exe.as_deref().unwrap_or("larp-rpc");
    Some(if scope >= 3 {
        "kernel.yama.ptrace_scope is 3: no program may read another one's memory".to_string()
    } else {
        format!(
            "kernel.yama.ptrace_scope is {scope}, so reading the game needs CAP_SYS_PTRACE: \
             choose \"Allow reading the game\" in the tray menu, or run `sudo install -Dm755 \
             {exe} {r} && sudo setcap cap_sys_ptrace=ep {r}` (or start the game through \
             `larp-rpc run`)",
            r = reader::READER_PATH
        )
    })
}

fn has_cap_sys_ptrace() -> bool {
    const CAP_SYS_PTRACE: u32 = 19;
    fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            let hex = s
                .lines()
                .find_map(|l| l.strip_prefix("CapEff:"))?
                .trim()
                .to_string();
            u64::from_str_radix(&hex, 16).ok()
        })
        .is_some_and(|caps| caps >> CAP_SYS_PTRACE & 1 == 1)
}

/// Start time of `pid` in Unix seconds, from `/proc/<pid>/stat` and the boot time.
fn start_time(pid: u32) -> Option<u64> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // fields after the command name (which may hold spaces and parentheses); starttime is field 22
    let ticks: u64 = stat
        .rsplit_once(')')?
        .1
        .split_whitespace()
        .nth(19)?
        .parse()
        .ok()?;
    let hz = u64::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) })
        .ok()
        .filter(|&h| h > 0)?;
    Some(boot_time()? + ticks / hz)
}

fn boot_time() -> Option<u64> {
    fs::read_to_string("/proc/stat")
        .ok()?
        .lines()
        .find_map(|l| l.strip_prefix("btime "))?
        .trim()
        .parse()
        .ok()
}

/// larp's data folder from the game's environment (`LARP_DATA_DIR`, a Wine path).
fn data_dir(pid: u32) -> Option<PathBuf> {
    let env = fs::read(format!("/proc/{pid}/environ")).ok()?;
    let var = |name: &str| {
        env.split(|&b| b == 0).find_map(|kv| {
            let kv = std::str::from_utf8(kv).ok()?;
            kv.strip_prefix(name)?.strip_prefix('=').map(str::to_string)
        })
    };
    let dir = var("LARP_DATA_DIR")?;
    wine_to_unix(&dir, var("WINEPREFIX").as_deref())
}

/// `Z:\home\me\x` -> `/home/me/x`; other drive letters through `<prefix>/dosdevices`.
pub fn wine_to_unix(path: &str, prefix: Option<&str>) -> Option<PathBuf> {
    if path.starts_with('/') {
        return Some(PathBuf::from(path));
    }
    let b = path.as_bytes();
    if b.len() < 2 || b[1] != b':' || !b[0].is_ascii_alphabetic() {
        return None;
    }
    let rest = path[2..].replace('\\', "/");
    let rest = rest.trim_start_matches('/');
    let drive = b[0].to_ascii_lowercase() as char;
    let root = if drive == 'z' {
        PathBuf::from("/")
    } else {
        fs::canonicalize(
            Path::new(prefix?)
                .join("dosdevices")
                .join(format!("{drive}:")),
        )
        .ok()?
    };
    Some(root.join(rest))
}

fn contains_ci(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wine_paths() {
        assert_eq!(
            wine_to_unix("Z:\\home\\me\\.local\\share\\larp\\data", None),
            Some(PathBuf::from("/home/me/.local/share/larp/data"))
        );
        assert_eq!(wine_to_unix("z:\\", None), Some(PathBuf::from("/")));
        assert_eq!(wine_to_unix("/opt/x", None), Some(PathBuf::from("/opt/x")));
        assert_eq!(wine_to_unix("C:\\x", None), None);
        assert_eq!(wine_to_unix("data", None), None);
    }

    #[test]
    fn maps_lines() {
        let maps = "\
6fffeec90000-6fffeec91000 r--p 00000000 00:2c 123 /home/me/.cache/larp/larp-image-ab.dll
6fffeec91000-6fffef000000 r-xp 00001000 00:2c 123 /home/me/.cache/larp/larp-image-ab.dll
7f0000000000-7f0000001000 rw-p 00000000 00:00 0
7f0000001000-7f0000002000 ---p 00000000 00:00 0
7f0000002000-7f0000003000 rw-s 00000000 00:06 9 /dev/dri/renderD128
7ffd00000000-7ffd00001000 r--p 00000000 00:00 0 [vvar]
";
        let r = parse_maps(maps);
        assert_eq!(r.len(), 3);
        assert_eq!(r[0].start, 0x6fffeec90000);
        assert!(r[0].image_start && r[0].path.ends_with("larp-image-ab.dll"));
        assert!(!r[1].image_start);
        assert_eq!((r[2].path.as_str(), r[2].perms.as_str()), ("", "rw-"));
    }

    #[test]
    fn own_start_time() {
        let t = start_time(std::process::id()).unwrap();
        assert!(t <= crate::log::now() && t + 3600 > crate::log::now());
        assert!(alive(std::process::id(), t));
    }
}
