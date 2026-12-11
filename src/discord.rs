//! Discord Rich Presence over the desktop client's local IPC: a Unix socket
//! (`$XDG_RUNTIME_DIR/discord-ipc-N`) on Linux, a named pipe (`\\.\pipe\discord-ipc-N`) on Windows.
//! Every frame is `u32 op, u32 length` (little endian) and JSON.

use serde_json::{json, Value};
use std::collections::HashSet;
use std::io::{self, Read, Write};
use std::time::{Duration, Instant};

const HANDSHAKE: u32 = 0;
const FRAME: u32 = 1;
const CLOSE: u32 = 2;
const RETRY: Duration = Duration::from_secs(30);

trait Stream: Read + Write + Send {}
impl<T: Read + Write + Send> Stream for T {}

pub struct Discord {
    app_id: String,
    conn: Option<Box<dyn Stream>>,
    /// The activity Discord shows now (Null: none).
    shown: Option<Value>,
    retry_at: Option<Instant>,
    nonce: u64,
    warned: HashSet<String>,
}

impl Discord {
    pub fn new(app_id: String) -> Discord {
        Discord {
            app_id,
            conn: None,
            shown: None,
            retry_at: None,
            nonce: 0,
            warned: HashSet::new(),
        }
    }

    /// Shows `activity` (Null clears it). Connects on demand and retries every 30 s.
    pub fn set(&mut self, activity: Value) {
        if self.conn.is_some() && self.shown.as_ref() == Some(&activity) {
            return;
        }
        if self.conn.is_none() {
            if activity.is_null() || self.retry_at.is_some_and(|t| Instant::now() < t) {
                return;
            }
            if !self.connect() {
                self.retry_at = Some(Instant::now() + RETRY);
                return;
            }
        }
        self.nonce += 1;
        let msg = json!({
            "cmd": "SET_ACTIVITY",
            "args": { "pid": std::process::id(), "activity": activity },
            "nonce": format!("{}-{}", std::process::id(), self.nonce),
        });
        match self.send(FRAME, &msg) {
            Ok(reply) => {
                if reply["evt"] == "ERROR" {
                    log!("discord: activity refused: {}", reply["data"]);
                }
                self.check_assets(&activity, &reply);
                self.shown = Some(activity);
            }
            Err(e) => {
                log!("discord: lost connection: {e}");
                self.close();
            }
        }
    }

    pub fn connected(&self) -> bool {
        self.conn.is_some()
    }

    /// Clears the activity and disconnects, so Discord stops showing the game at once.
    pub fn clear(&mut self) {
        if self.conn.is_some() {
            self.set(Value::Null);
            self.close();
        }
    }

    fn connect(&mut self) -> bool {
        for path in endpoints() {
            let Ok(conn) = open(&path) else { continue };
            self.conn = Some(conn);
            match self.send(HANDSHAKE, &json!({ "v": 1, "client_id": self.app_id })) {
                Ok(r) if r["evt"] == "READY" => {
                    log!("discord: connected ({path})");
                    self.shown = None;
                    self.retry_at = None;
                    return true;
                }
                Ok(r) => log!("discord: handshake refused: {r}"),
                Err(e) => log!("discord: {path}: {e}"),
            }
            self.close();
        }
        false
    }

    fn close(&mut self) {
        self.conn = None;
        self.shown = None;
    }

    fn send(&mut self, op: u32, msg: &Value) -> io::Result<Value> {
        let conn = self.conn.as_mut().ok_or(io::ErrorKind::NotConnected)?;
        let body = serde_json::to_vec(msg)?;
        let mut frame = Vec::with_capacity(8 + body.len());
        frame.extend_from_slice(&op.to_le_bytes());
        frame.extend_from_slice(&(body.len() as u32).to_le_bytes());
        frame.extend_from_slice(&body);
        conn.write_all(&frame)?;
        conn.flush()?;
        let mut head = [0u8; 8];
        conn.read_exact(&mut head)?;
        let rop = u32::from_le_bytes(head[..4].try_into().unwrap());
        let len = u32::from_le_bytes(head[4..].try_into().unwrap()) as usize;
        if len > 1 << 20 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "oversized frame",
            ));
        }
        let mut body = vec![0; len];
        conn.read_exact(&mut body)?;
        let reply: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        if rop == CLOSE {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                reply.to_string(),
            ));
        }
        Ok(reply)
    }

    /// Discord silently drops an image name the application has no asset for. Says so once.
    fn check_assets(&mut self, sent: &Value, reply: &Value) {
        let got = &reply["data"]["assets"];
        for key in ["large_image", "small_image"] {
            let Some(name) = sent["assets"][key].as_str() else {
                continue;
            };
            if got.get(key).is_none()
                && !name.starts_with("http")
                && self.warned.insert(name.into())
            {
                log!(
                    "discord: image {name:?} not shown: application {} has no such asset, or \
                     Discord still has an older asset list (restart Discord)",
                    self.app_id
                );
            }
        }
    }
}

#[cfg(unix)]
fn endpoints() -> Vec<String> {
    let mut dirs: Vec<String> = Vec::new();
    match std::env::var("XDG_RUNTIME_DIR") {
        Ok(d) if !d.is_empty() => dirs.push(d),
        _ => dirs.push(format!("/run/user/{}", unsafe { libc::getuid() })),
    }
    for var in ["TMPDIR", "TMP", "TEMP"] {
        if let Ok(d) = std::env::var(var) {
            if !d.is_empty() {
                dirs.push(d);
            }
        }
    }
    dirs.push("/tmp".into());
    let subdirs = [
        "",
        "/app/com.discordapp.Discord",
        "/app/com.discordapp.DiscordCanary",
        "/app/dev.vencord.Vesktop",
        "/snap.discord",
        "/snap.discord-canary",
    ];
    let mut out = Vec::new();
    for d in &dirs {
        for s in subdirs {
            for i in 0..10 {
                let p = format!("{d}{s}/discord-ipc-{i}");
                if std::path::Path::new(&p).exists() && !out.contains(&p) {
                    out.push(p);
                }
            }
        }
    }
    out
}

#[cfg(unix)]
fn open(path: &str) -> io::Result<Box<dyn Stream>> {
    let s = std::os::unix::net::UnixStream::connect(path)?;
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    s.set_write_timeout(Some(Duration::from_secs(5)))?;
    Ok(Box::new(s))
}

#[cfg(windows)]
fn endpoints() -> Vec<String> {
    (0..10)
        .map(|i| format!(r"\\.\pipe\discord-ipc-{i}"))
        .collect()
}

#[cfg(windows)]
fn open(path: &str) -> io::Result<Box<dyn Stream>> {
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)?;
    Ok(Box::new(f))
}
