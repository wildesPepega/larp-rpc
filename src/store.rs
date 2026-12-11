//! Files in the state folder: `missions.json` (ids and titles learned per mission hash) and
//! `trace.jsonl` (one line per change of what the game reports, for diagnosing problems).

use serde_json::{Map, Value};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

pub struct Store {
    missions_path: PathBuf,
    missions: Map<String, Value>,
    trace: Option<File>,
}

impl Store {
    pub fn open(dir: &Path, trace: bool) -> Store {
        let missions_path = dir.join("missions.json");
        let missions = fs::read(&missions_path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Map<String, Value>>(&b).ok())
            .unwrap_or_default();
        let trace = trace
            .then(|| {
                let path = dir.join("trace.jsonl");
                crate::log::rotate(&path, 8 << 20);
                OpenOptions::new().create(true).append(true).open(path).ok()
            })
            .flatten();
        Store {
            missions_path,
            missions,
            trace,
        }
    }

    pub fn get(&self, hash: u32, key: &str) -> Option<&str> {
        self.missions
            .get(&format!("{hash:08x}"))?
            .get(key)?
            .as_str()
    }

    /// Records `key = value` for a mission and saves the file.
    pub fn remember(&mut self, hash: u32, key: &str, value: &str) {
        if self.get(hash, key) == Some(value) {
            return;
        }
        let entry = self
            .missions
            .entry(format!("{hash:08x}"))
            .or_insert_with(|| Value::Object(Map::new()));
        if let Value::Object(m) = entry {
            m.insert(key.into(), value.into());
        }
        log!("learned {hash:08x} {key} = {value:?}");
        let tmp = self.missions_path.with_extension("json.tmp");
        let saved = serde_json::to_vec_pretty(&self.missions)
            .map_err(std::io::Error::from)
            .and_then(|b| fs::write(&tmp, b))
            .and_then(|()| fs::rename(&tmp, &self.missions_path));
        if let Err(e) = saved {
            log!("cannot write {}: {e}", self.missions_path.display());
        }
    }

    pub fn trace(&mut self, line: &Value) {
        if let Some(f) = self.trace.as_mut() {
            let _ = writeln!(f, "{line}");
        }
    }
}
