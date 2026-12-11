//! The poll loop: find the game, read it, keep Discord, the trace and the learned missions current.

use crate::config::Config;
use crate::discord::Discord;
use crate::game::{self, Game, Locate, State};
use crate::platform::Launch;
use crate::presence::{activity, Snapshot};
use crate::process;
use crate::saves;
use crate::store::Store;
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime};

const POLL: Duration = Duration::from_secs(3);
/// While larp.exe runs but its title image is not mapped yet: look again this often (seconds),
/// for the first two minutes of the process, then every 30 s.
const LOCATE_EARLY: u64 = 3;
const LOCATE_LATE: u64 = 30;
const FIND_EVERY: u64 = 5;

enum Phase {
    /// Reading the game.
    Live(Game),
    /// larp.exe runs, but its title image is not mapped yet.
    Waiting,
    /// larp.exe runs, but cannot be read (the reason was logged).
    Blind,
}

/// The larp process being followed.
struct Session {
    pid: u32,
    started: u64,
    phase: Phase,
    titles: HashMap<u32, String>,
    title_retry: HashMap<u32, u64>,
}

pub struct Watcher {
    cfg: Config,
    dbg_dir: PathBuf,
    discord: Option<Discord>,
    store: Store,
    session: Option<Session>,
    next_find: u64,
    told: HashSet<String>,
    saves: Option<PathBuf>,
    save_seen: Option<SystemTime>,
    save_title: Option<String>,
    prev: Option<State>,
    heartbeat: u64,
    debug: Option<JoinHandle<()>>,
    seen_game: bool,
}

/// Watches until the game and (in `run` mode) the launcher have ended; returns the launcher's
/// exit code. In service mode it runs until stopped.
pub fn run(cfg: Config, state_dir: PathBuf, mut launch: Option<Launch>) -> i32 {
    let mut w = Watcher::new(cfg, state_dir);
    loop {
        let exit = launch.as_mut().and_then(Launch::poll);
        let launched = launch.as_ref().map(|l| l.started);
        let step = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| w.poll(launched)));
        if step.is_err() {
            log!("internal error in this poll (see above); going on");
        }
        if let Some(code) = exit {
            if w.session.is_none() {
                w.shutdown();
                log!("launcher ended (exit code {code})");
                return code;
            }
        }
        match launch.as_mut() {
            Some(l) => l.nap(POLL),
            None => std::thread::sleep(POLL),
        }
    }
}

impl Watcher {
    fn new(cfg: Config, state_dir: PathBuf) -> Watcher {
        let dbg_dir = state_dir.join("dbg");
        let _ = std::fs::create_dir_all(&dbg_dir);
        let discord = cfg.app_id.clone().map(Discord::new);
        if discord.is_none() {
            log!("no Discord application id: writing the trace only");
        }
        let store = Store::open(&state_dir, cfg.trace);
        let mut w = Watcher {
            cfg,
            dbg_dir,
            discord,
            store,
            session: None,
            next_find: 0,
            told: HashSet::new(),
            saves: None,
            save_seen: None,
            save_title: None,
            prev: None,
            heartbeat: 0,
            debug: None,
            seen_game: false,
        };
        w.pick_saves(None);
        w
    }

    /// Logs `msg` once per session of this program.
    fn tell(&mut self, msg: String) {
        if self.told.insert(msg.clone()) {
            log!("{msg}");
        }
    }

    fn shutdown(&mut self) {
        if let Some(d) = self.discord.as_mut() {
            d.clear();
        }
    }

    fn poll(&mut self, launched: Option<u64>) {
        let now = crate::log::now();
        if let Some(s) = &self.session {
            if !process::alive(s.pid, s.started) {
                log!("game ended (pid {})", s.pid);
                self.session = None;
                self.prev = None;
                if let Some(d) = self.discord.as_mut() {
                    d.clear();
                }
            }
        }
        let waiting = matches!(
            self.session,
            Some(Session {
                phase: Phase::Waiting,
                ..
            })
        );
        if (self.session.is_none() || waiting) && now >= self.next_find {
            self.find(now);
        }

        let st = match &self.session {
            Some(Session {
                phase: Phase::Live(game),
                pid,
                ..
            }) => match game.state() {
                Ok(st) => Some(st),
                Err(e) => {
                    self.tell(format!("cannot read the game (pid {pid}) right now: {e}"));
                    None
                }
            },
            _ => None,
        };
        let title = st
            .as_ref()
            .and_then(|st| self.mission_title(st.mission, now));
        self.check_saves(now);
        if let Some(st) = &st {
            self.learn_id(st);
            self.trace(st, title.as_deref(), now);
        }
        self.present(st.as_ref(), title.as_deref(), launched, now);
        self.serve_debug();
    }

    fn find(&mut self, now: u64) {
        self.next_find = now + FIND_EVERY;
        let mut live = None;
        let mut other = None;
        let mut blind = None;
        let mut waiting = None;
        for c in process::find() {
            match &c.mem {
                Ok(mem) => match game::locate(&**mem, c.likely) {
                    Ok(Locate::Found(base)) => {
                        live = Some((c.pid, c.started, c.data_dir.clone(), mem.clone(), base));
                        break;
                    }
                    Ok(Locate::OtherBuild(stamp)) => {
                        other.get_or_insert((c.pid, c.started, c.data_dir.clone(), stamp));
                    }
                    Ok(Locate::Missing) | Err(_) if c.likely => {
                        waiting.get_or_insert((c.pid, c.started, c.data_dir.clone()));
                    }
                    _ => {}
                },
                Err(e) if c.likely => {
                    blind.get_or_insert((c.pid, c.started, c.data_dir.clone(), e.to_string()));
                }
                Err(_) => {}
            }
        }

        let (pid, started, data_dir, phase) = if let Some((pid, started, dir, mem, base)) = live {
            log!("game found: pid {pid}, title image at {base:#x}");
            (pid, started, dir, Phase::Live(Game { mem, base }))
        } else if let Some((pid, started, dir, stamp)) = other {
            self.tell(format!(
                "pid {pid} runs a game build this version does not know (TimeDateStamp {stamp:#x}, \
                 supported {:#x}): showing the game without live details",
                game::BUILD_STAMP
            ));
            (pid, started, dir, Phase::Blind)
        } else if let Some((pid, started, dir, err)) = blind {
            self.tell(format!("cannot read larp.exe (pid {pid}): {err}"));
            if let Some(hint) = process::access_problem() {
                self.tell(hint);
            }
            (pid, started, dir, Phase::Blind)
        } else if let Some((pid, started, dir)) = waiting {
            let age = now.saturating_sub(started);
            self.next_find = now + if age < 120 { LOCATE_EARLY } else { LOCATE_LATE };
            if age >= 120 {
                self.tell(format!(
                    "larp.exe (pid {pid}) runs, but its title image was not found"
                ));
            }
            (pid, started, dir, Phase::Waiting)
        } else {
            self.session = None;
            return;
        };
        if !matches!(phase, Phase::Waiting) {
            self.seen_game = true;
        }
        self.pick_saves(data_dir);
        let keep = self.session.take().filter(|s| s.pid == pid);
        let (titles, title_retry) = keep.map(|s| (s.titles, s.title_retry)).unwrap_or_default();
        self.session = Some(Session {
            pid,
            started,
            phase,
            titles,
            title_retry,
        });
    }

    /// The saves folder: from the config, else from the game, else larp's Linux default.
    fn pick_saves(&mut self, from_game: Option<PathBuf>) {
        let data = self
            .cfg
            .larp_data_dir
            .clone()
            .or(from_game)
            .or_else(default_larp_data);
        let saves = data.map(|d| saves::saves_dir(&d)).filter(|d| d.is_dir());
        if saves.is_some() && saves != self.saves {
            let latest = saves.as_deref().and_then(saves::latest);
            self.save_seen = latest.as_ref().map(|(t, _)| *t);
            self.save_title = latest.map(|(_, n)| saves::plain_title(&n).to_string());
            log!("saves: {}", saves.as_deref().unwrap().display());
            self.saves = saves;
        }
    }

    fn check_saves(&mut self, now: u64) {
        let Some(dir) = &self.saves else { return };
        let Some((mtime, name)) = saves::latest(dir) else {
            return;
        };
        if self.save_seen.is_some_and(|seen| mtime <= seen) {
            return;
        }
        self.save_seen = Some(mtime);
        self.store.trace(&json!({ "t": now, "save": name }));
        self.save_title = Some(saves::plain_title(&name).to_string());
    }

    /// The mission's title from the game's text (cached for this session and in missions.json).
    fn mission_title(&mut self, hash: u32, now: u64) -> Option<String> {
        if hash == 0 {
            return None;
        }
        let Watcher { session, store, .. } = self;
        let s = session.as_mut()?;
        if let Phase::Live(game) = &s.phase {
            if !s.titles.contains_key(&hash)
                && now >= s.title_retry.get(&hash).copied().unwrap_or(0)
            {
                match game.text(hash) {
                    Some(t) => {
                        store.remember(hash, "title", &t);
                        s.titles.insert(hash, t);
                    }
                    // its text may not be loaded yet
                    None => {
                        s.title_retry.insert(hash, now + 30);
                    }
                }
            }
        }
        s.titles
            .get(&hash)
            .cloned()
            .or_else(|| store.get(hash, "title").map(str::to_string))
    }

    /// The SRL name starts with the mission id: learn it (for the trace and missions.json).
    fn learn_id(&mut self, st: &State) {
        if st.mission == 0 || st.srl.is_empty() {
            return;
        }
        let parts: Vec<&str> = st.srl.split('_').collect();
        for i in 1..=parts.len() {
            let id = parts[..i].join("_").to_lowercase();
            if game::joaat(&id) == st.mission {
                self.store.remember(st.mission, "id", &id);
                return;
            }
        }
    }

    fn trace(&mut self, st: &State, title: Option<&str>, now: u64) {
        let changed = self.prev.as_ref().map(State::key) != Some(st.key());
        if changed || now.saturating_sub(self.heartbeat) >= 60 {
            let mut line = st.to_json();
            line["t"] = now.into();
            line["title"] = title.into();
            self.store.trace(&line);
            self.heartbeat = now;
        }
        self.prev = Some(st.clone());
    }

    fn present(
        &mut self,
        st: Option<&State>,
        title: Option<&str>,
        launched: Option<u64>,
        now: u64,
    ) {
        let Some(discord) = self.discord.as_mut() else {
            return;
        };
        let started = match (&self.session, launched) {
            (Some(s), _) => s.started,
            // run mode, before the game appears: the launch counts as the start
            (None, Some(t)) if !self.seen_game => t,
            _ => {
                discord.clear();
                return;
            }
        };
        discord.set(activity(&Snapshot {
            state: st,
            title,
            save_title: self.save_title.as_deref(),
            started,
            now,
            large_image: &self.cfg.large_image,
            large_text: &self.cfg.large_text,
        }));
    }

    fn serve_debug(&mut self) {
        let Some(Session {
            phase: Phase::Live(game),
            pid,
            ..
        }) = &self.session
        else {
            return;
        };
        if self.debug.as_ref().is_some_and(|h| !h.is_finished())
            || !crate::debug::pending(&self.dbg_dir)
        {
            return;
        }
        let (dir, mem, pid, base) = (self.dbg_dir.clone(), game.mem.clone(), *pid, game.base);
        self.debug = Some(std::thread::spawn(move || {
            crate::debug::serve(&dir, mem, pid, base)
        }));
    }
}

/// larp's default data folder on Linux (`linux/run.sh` without `LARP_LINUX_DATA`).
fn default_larp_data() -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        let base = std::env::var_os("XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| crate::config::home().map(|h| h.join(".local/share")))?;
        Some(base.join("larp").join("data"))
    }
    #[cfg(windows)]
    None
}
