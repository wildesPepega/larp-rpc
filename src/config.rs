//! Settings: a small `key = "value"` file (a subset of TOML), overridden by environment variables.

use std::collections::HashMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// The project's Discord application. It has the art assets `logo`, `jason` and `lucia`.
pub const DEFAULT_APP_ID: &str = "1580452327444447264";
/// Large image for an application without a `logo` asset.
pub const FALLBACK_IMAGE: &str =
    "https://cdn2.steamgriddb.com/icon/aead86c5449b254bc7a7e2730b66d757.png";

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// None: Discord is off, only the trace is written.
    pub app_id: Option<String>,
    pub large_image: String,
    pub large_text: String,
    /// larp's data folder (the one holding `7952987A`). None: taken from the running game.
    pub larp_data_dir: Option<PathBuf>,
    pub trace: bool,
    /// Look for updates every few hours and install them while no game runs.
    pub auto_update: bool,
}

impl Config {
    pub fn load(path: &Path) -> Result<Config, String> {
        let file = match std::fs::read_to_string(path) {
            Ok(text) => parse(&text).map_err(|e| format!("{}: {e}", path.display()))?,
            Err(e) if e.kind() == ErrorKind::NotFound => HashMap::new(),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        let env = |name: &str| std::env::var(name).ok();
        Config::from_sources(&file, env)
    }

    fn from_sources(
        file: &HashMap<String, String>,
        env: impl Fn(&str) -> Option<String>,
    ) -> Result<Config, String> {
        let get = |key: &str, var: &str| env(var).or_else(|| file.get(key).cloned());

        let app_id = match get("discord_app_id", "LARP_RPC_APP_ID") {
            None => Some(DEFAULT_APP_ID.to_string()),
            Some(id) if id.is_empty() => None,
            Some(id) if id.bytes().all(|b| b.is_ascii_digit()) => Some(id),
            Some(id) => return Err(format!("discord_app_id: not a number: {id:?}")),
        };
        let large_image = get("large_image", "LARP_RPC_IMAGE")
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                if app_id.as_deref() == Some(DEFAULT_APP_ID) {
                    "logo"
                } else {
                    FALLBACK_IMAGE
                }
                .to_string()
            });
        let large_text = get("large_text", "LARP_RPC_LARGE_TEXT")
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Grand Theft Auto VI".to_string());
        let larp_data_dir = get("larp_data_dir", "LARP_RPC_DATA_DIR")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        let flag = |key: &str, var: &str| match get(key, var).as_deref() {
            None | Some("true" | "1" | "yes" | "on") => Ok(true),
            Some("false" | "0" | "no" | "off") => Ok(false),
            Some(v) => Err(format!("{key}: expected true or false, not {v:?}")),
        };
        Ok(Config {
            app_id,
            large_image,
            large_text,
            larp_data_dir,
            trace: flag("trace", "LARP_RPC_TRACE")?,
            auto_update: flag("auto_update", "LARP_RPC_AUTO_UPDATE")?,
        })
    }
}

/// `key = "value"`, `key = 'value'` or `key = value` lines; `#` starts a comment, `[tables]` are
/// ignored. Double-quoted values take the TOML escapes `\\`, `\"`, `\n` and `\t`.
pub fn parse(text: &str) -> Result<HashMap<String, String>, String> {
    let mut map = HashMap::new();
    for (no, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('[') {
            continue;
        }
        let err = |what: &str| format!("line {}: {what}", no + 1);
        let (key, value) = line
            .split_once('=')
            .ok_or_else(|| err("expected key = value"))?;
        let key = key.trim();
        let value = value.trim();
        let value = if let Some(rest) = value.strip_prefix('"') {
            let mut out = String::new();
            let mut chars = rest.chars();
            loop {
                match chars.next() {
                    None => return Err(err("unterminated string")),
                    Some('"') => break,
                    Some('\\') => match chars.next() {
                        Some('\\') => out.push('\\'),
                        Some('"') => out.push('"'),
                        Some('n') => out.push('\n'),
                        Some('t') => out.push('\t'),
                        _ => return Err(err("unknown escape (write \\\\ for a backslash)")),
                    },
                    Some(c) => out.push(c),
                }
            }
            check_rest(chars.as_str()).map_err(err)?;
            out
        } else if let Some(rest) = value.strip_prefix('\'') {
            let end = rest.find('\'').ok_or_else(|| err("unterminated string"))?;
            check_rest(&rest[end + 1..]).map_err(err)?;
            rest[..end].to_string()
        } else {
            value.split('#').next().unwrap_or("").trim().to_string()
        };
        map.insert(key.to_string(), value);
    }
    Ok(map)
}

fn check_rest(rest: &str) -> Result<(), &'static str> {
    let rest = rest.trim();
    if rest.is_empty() || rest.starts_with('#') {
        Ok(())
    } else {
        Err("text after the closing quote")
    }
}

/// Where the config file lives: `~/.config/larp-rpc` or `%APPDATA%\larp-rpc`.
pub fn config_dir() -> PathBuf {
    #[cfg(windows)]
    let dir = std::env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(not(windows))]
    let dir = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| home().map(|h| h.join(".config")));
    dir.unwrap_or_else(|| PathBuf::from(".")).join("larp-rpc")
}

/// Where the log, trace and learned missions live: `~/.local/share/larp-rpc` or
/// `%LOCALAPPDATA%\larp-rpc`.
pub fn state_dir() -> PathBuf {
    #[cfg(windows)]
    let dir = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(not(windows))]
    let dir = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| home().map(|h| h.join(".local/share")));
    dir.unwrap_or_else(|| PathBuf::from(".")).join("larp-rpc")
}

#[cfg(not(windows))]
pub fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(file: &str, env: &[(&str, &str)]) -> Result<Config, String> {
        let file = parse(file).unwrap();
        Config::from_sources(&file, |k| {
            env.iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| v.to_string())
        })
    }

    #[test]
    fn parses_values() {
        let m = parse(
            "# comment\n[section]\na = \"x # y\" # c\nb = 'C:\\larp\\data'\nc = 12 # n\nd = \"C:\\\\x\"\n",
        )
        .unwrap();
        assert_eq!(m["a"], "x # y");
        assert_eq!(m["b"], "C:\\larp\\data");
        assert_eq!(m["c"], "12");
        assert_eq!(m["d"], "C:\\x");
        assert!(parse("a = \"open").is_err());
        assert!(parse("a = \"x\" y").is_err());
        assert!(parse("just text").is_err());
    }

    #[test]
    fn defaults() {
        let c = config("", &[]).unwrap();
        assert_eq!(c.app_id.as_deref(), Some(DEFAULT_APP_ID));
        assert_eq!(c.large_image, "logo");
        assert_eq!(c.large_text, "Grand Theft Auto VI");
        assert_eq!(c.larp_data_dir, None);
        assert!(c.trace && c.auto_update);
    }

    #[test]
    fn own_app_gets_fallback_image_and_env_wins() {
        let c = config("discord_app_id = \"123\"\ntrace = false", &[]).unwrap();
        assert_eq!(c.large_image, FALLBACK_IMAGE);
        assert!(!c.trace);
        let c = config("discord_app_id = \"123\"", &[("LARP_RPC_APP_ID", "456")]).unwrap();
        assert_eq!(c.app_id.as_deref(), Some("456"));
        assert_eq!(config("discord_app_id = ''", &[]).unwrap().app_id, None);
        assert!(config("discord_app_id = 'abc'", &[]).is_err());
        assert!(config("trace = maybe", &[]).is_err());
    }
}
