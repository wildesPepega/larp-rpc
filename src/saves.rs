//! The game's saves: `<larp data>/7952987A/saves/<user>/<title>/SARC*/v*/1`. The header holds the
//! save's name in UTF-16 at 0x24, e.g. "(Autosave) Island Dreams".

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub fn saves_dir(larp_data: &Path) -> PathBuf {
    larp_data.join("7952987A").join("saves")
}

/// The newest save: its modification time and name.
pub fn latest(saves: &Path) -> Option<(SystemTime, String)> {
    let mut best: Option<(SystemTime, PathBuf)> = None;
    for user in dirs(saves) {
        for title in dirs(&user) {
            for slot in dirs(&title).filter(|d| name_starts(d, "SARC")) {
                for version in dirs(&slot).filter(|d| name_starts(d, "v")) {
                    let file = version.join("1");
                    let Ok(mtime) = fs::metadata(&file).and_then(|m| m.modified()) else {
                        continue;
                    };
                    if best.as_ref().is_none_or(|(t, _)| mtime > *t) {
                        best = Some((mtime, file));
                    }
                }
            }
        }
    }
    let (mtime, file) = best?;
    Some((mtime, save_name(&fs::read(file).ok()?)))
}

fn save_name(data: &[u8]) -> String {
    let raw = data.get(0x24..0x128.min(data.len())).unwrap_or_default();
    let units: Vec<u16> = raw
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|&u| u != 0)
        .collect();
    String::from_utf16_lossy(&units)
}

fn dirs(path: &Path) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
}

fn name_starts(path: &Path, prefix: &str) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with(prefix))
}

/// "(Autosave) Island Dreams" -> "Island Dreams". Names without a "(...)" prefix stay as they are.
pub fn plain_title(name: &str) -> &str {
    let t = name.trim_start();
    if let Some(rest) = t.strip_prefix('(') {
        if let Some(end) = rest.find(')') {
            return rest[end + 1..].trim_start();
        }
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles() {
        assert_eq!(plain_title("(Autom. Speichern) Buck mich"), "Buck mich");
        assert_eq!(plain_title("(Autosave)Island Dreams"), "Island Dreams");
        assert_eq!(plain_title("Don ist weg"), "Don ist weg");
        assert_eq!(plain_title("(open"), "(open");
    }

    #[test]
    fn finds_newest_save() {
        let root = std::env::temp_dir().join(format!("larp-rpc-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let saves = saves_dir(&root);
        let write = |slot: &str, name: &str| {
            let dir = saves.join("u").join("t").join(slot).join("v34");
            fs::create_dir_all(&dir).unwrap();
            let mut data = vec![0u8; 0x200];
            for (i, u) in name.encode_utf16().enumerate() {
                data[0x24 + 2 * i..0x26 + 2 * i].copy_from_slice(&u.to_le_bytes());
            }
            fs::write(dir.join("1"), data).unwrap();
        };
        write("SARC0", "(Autosave) Old");
        std::thread::sleep(std::time::Duration::from_millis(20));
        write("SARC1", "(Autosave) New");
        write("Player~1", "not a slot");
        assert_eq!(
            latest(&saves).map(|(_, n)| n).as_deref(),
            Some("(Autosave) New")
        );
        fs::remove_dir_all(&root).unwrap();
    }
}
