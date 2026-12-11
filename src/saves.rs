//! The game's saves: `<larp data>/7952987A/saves/<user>/<title>/SARC*/v*/1`, a 296-byte header
//! the load menu lists without opening the save itself (that is `0`, compressed):
//!
//! * 0x00 u32 header version (6)
//! * 0x10 u32 Unix time of the save
//! * 0x18 u32 progress: bits 16..24 the story progress in steps of 0.2 % (the load menu shows
//!   it rounded, "Island Dreams (20%)"); the other bits are not known
//! * 0x24 the save's name in UTF-16, e.g. "(Autosave) Island Dreams"

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub fn saves_dir(larp_data: &Path) -> PathBuf {
    larp_data.join("7952987A").join("saves")
}

/// A save as the load menu lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct Save {
    pub mtime: SystemTime,
    pub name: String,
    /// Story progress in whole percent, as the load menu shows it.
    pub progress: Option<u32>,
}

/// The newest save.
pub fn latest(saves: &Path) -> Option<Save> {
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
    let header = fs::read(file).ok()?;
    Some(Save {
        mtime,
        name: save_name(&header),
        progress: progress(&header),
    })
}

/// The story progress in whole percent, rounded as the load menu rounds it.
fn progress(header: &[u8]) -> Option<u32> {
    let word = |off: usize| {
        Some(u32::from_le_bytes(
            header.get(off..off + 4)?.try_into().ok()?,
        ))
    };
    if word(0)? != 6 {
        return None;
    }
    let fifths = (word(0x18)? >> 16) & 0x1FF; // steps of 0.2 %
    (fifths <= 500).then_some((2 * fifths + 5) / 10)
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
    fn progress_as_the_load_menu_shows_it() {
        // header bytes 0x18..0x1c of real saves and the percentages the game lists for them
        let cases = [
            ([0x00, 0x02, 0x10, 0x04], 3),  // Gone Fishing
            ([0x00, 0x77, 0x14, 0x06], 4),  // Gear Up
            ([0x00, 0x06, 0x28, 0x0a], 8),  // Unwanted Attention
            ([0x00, 0x07, 0x2c, 0x0c], 9),  // Hey, Arnold!
            ([0x00, 0x09, 0x34, 0x0e], 10), // Feng Shui
            ([0x00, 0x65, 0x64, 0x1c], 20), // Island Dreams
        ];
        for (bytes, want) in cases {
            let mut h = vec![0u8; 0x128];
            h[0] = 6;
            h[0x18..0x1c].copy_from_slice(&bytes);
            assert_eq!(progress(&h), Some(want), "{bytes:02x?}");
        }
        let mut h = vec![0u8; 0x128];
        h[0] = 5;
        assert_eq!(progress(&h), None);
        assert_eq!(progress(&[6, 0, 0]), None);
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
            data[0] = 6;
            data[0x1a] = 0x64;
            for (i, u) in name.encode_utf16().enumerate() {
                data[0x24 + 2 * i..0x26 + 2 * i].copy_from_slice(&u.to_le_bytes());
            }
            fs::write(dir.join("1"), data).unwrap();
        };
        write("SARC0", "(Autosave) Old");
        std::thread::sleep(std::time::Duration::from_millis(20));
        write("SARC1", "(Autosave) New");
        write("Player~1", "not a slot");
        let save = latest(&saves).unwrap();
        assert_eq!(
            (save.name.as_str(), save.progress),
            ("(Autosave) New", Some(20))
        );
        fs::remove_dir_all(&root).unwrap();
    }
}
