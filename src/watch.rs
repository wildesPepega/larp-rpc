//! The poll loop: find the game, read it, keep Discord, the trace and the learned missions current.

use crate::config::Config;
use crate::discord::Discord;
use crate::game::{self, Game, Locate, State};
use crate::icon::Level;
use crate::platform::Launch;
use crate::presence::{activity, Snapshot};
use crate::process;
use crate::saves;
use crate::status::{Shared, Status};
use crate::store::Store;
use crate::update::{Tick, Updater};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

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
    /// larp.exe runs, but cannot be read (the details were logged).
    Blind(Blind),
}

enum Blind {
    NoAccess,
    OtherBuild,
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
    save_progress: Option<u32>,
    prev: Option<State>,
    heartbeat: u64,
    debug: Option<JoinHandle<()>>,
    seen_game: bool,
    shared: Arc<Shared>,
    update_notice: String,
    /// `run` mode: only the launcher's own descendants count as the game.
    only_descendants: Option<u32>,
}

/// Watches until the game and (in `run` mode) the launcher have ended, or until `shared.quit` is
/// set; returns the launcher's exit code (0 without one).
pub fn run(
    cfg: Config,
    state_dir: PathBuf,
    mut launch: Option<Launch>,
    shared: Arc<Shared>,
) -> i32 {
    // the long-running watcher keeps itself up to date; `run` only lives as long as the game
    let mut updater = launch.is_none().then(|| Updater::new(cfg.auto_update));
    let mut w = Watcher::new(cfg, state_dir, shared.clone());
    if launch.is_some() && cfg!(target_os = "linux") {
        w.only_descendants = Some(std::process::id());
    }
    loop {
        if shared.quitting() {
            w.shutdown();
            log!("quit");
            return 0;
        }
        let exit = launch.as_mut().and_then(Launch::poll);
        let launched = launch.as_ref().map(|l| l.started);
        let step = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| w.poll(launched)));
        if step.is_err() {
            log!("internal error in this poll (see above); going on");
        }
        if let Some(u) = updater.as_mut() {
            let check_now = shared.check_updates.swap(false, Ordering::SeqCst);
            if let Tick::Quit = u.tick(w.session.is_none(), check_now) {
                w.shutdown();
                log!("the new version has started; quitting");
                return 0;
            }
            w.update_notice = u.notice().to_string();
        }
        if let Some(code) = exit {
            if w.session.is_none() {
                w.shutdown();
                log!("launcher ended (exit code {code})");
                return code;
            }
        }
        let wake = Instant::now() + POLL;
        while Instant::now() < wake && !shared.quitting() {
            match launch.as_mut() {
                Some(l) => l.nap(Duration::from_millis(100)),
                None => std::thread::sleep(Duration::from_millis(100)),
            }
        }
    }
}

impl Watcher {
    fn new(cfg: Config, state_dir: PathBuf, shared: Arc<Shared>) -> Watcher {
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
            save_progress: None,
            prev: None,
            heartbeat: 0,
            debug: None,
            seen_game: false,
            shared,
            update_notice: String::new(),
            only_descendants: None,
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
        // look again while the game is starting, or while it cannot be read (the permission may
        // come meanwhile)
        let waiting = matches!(
            self.session,
            Some(Session {
                phase: Phase::Waiting | Phase::Blind(Blind::NoAccess),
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
        let shown = self.present(st.as_ref(), title.as_deref(), launched, now);
        self.publish(st.is_some(), shown.as_ref());
        self.serve_debug();
    }

    /// Tells the tray what is going on.
    fn publish(&self, readable: bool, shown: Option<&Value>) {
        let (level, game, need_permission) = match &self.session {
            None => (Level::Waiting, "Waiting for larp.exe".to_string(), false),
            Some(s) => match &s.phase {
                Phase::Waiting => (Level::Waiting, "larp.exe is starting".to_string(), false),
                Phase::Blind(Blind::NoAccess) => (
                    Level::Problem,
                    "No permission to read larp.exe".to_string(),
                    process::access_problem().is_some(),
                ),
                Phase::Blind(Blind::OtherBuild) => {
                    (Level::Problem, "Unsupported game build".to_string(), false)
                }
                Phase::Live(_) if !readable => (Level::Live, "Reading the game".to_string(), false),
                Phase::Live(_) => {
                    let mut line = String::from("In the game");
                    if let Some(a) = shown {
                        if let Some(d) = a["details"].as_str() {
                            line = d.to_string();
                        }
                        if let Some(who) = a["assets"]["small_text"].as_str() {
                            line = format!("{line} · {who}");
                        }
                    }
                    (Level::Live, line, false)
                }
            },
        };
        let discord = match &self.discord {
            None => "Discord: off",
            Some(_) if self.shared.paused() => "Discord: paused",
            Some(d) if d.connected() => "Discord: connected",
            Some(_) if self.session.is_some() => "Discord: not running",
            Some(_) => "Discord: idle",
        };
        self.shared.publish(Status {
            level,
            game,
            discord: discord.to_string(),
            need_permission,
            update: self.update_notice.clone(),
        });
    }

    fn find(&mut self, now: u64) {
        self.next_find = now + FIND_EVERY;
        let mut live = None;
        let mut other = None;
        let mut blind = None;
        let mut waiting = None;
        for c in process::find(self.only_descendants) {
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
            (pid, started, dir, Phase::Blind(Blind::OtherBuild))
        } else if let Some((pid, started, dir, err)) = blind {
            self.tell(format!("cannot read larp.exe (pid {pid}): {err}"));
            if let Some(hint) = process::access_problem() {
                self.tell(hint);
            }
            (pid, started, dir, Phase::Blind(Blind::NoAccess))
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
            self.save_seen = latest.as_ref().map(|s| s.mtime);
            self.save_progress = latest.as_ref().and_then(|s| s.progress);
            self.save_title = latest.map(|s| saves::plain_title(&s.name).to_string());
            log!("saves: {}", saves.as_deref().unwrap().display());
            self.saves = saves;
        }
    }

    fn check_saves(&mut self, now: u64) {
        let Some(dir) = &self.saves else { return };
        let Some(save) = saves::latest(dir) else {
            return;
        };
        if self.save_seen.is_some_and(|seen| save.mtime <= seen) {
            return;
        }
        self.save_seen = Some(save.mtime);
        self.store
            .trace(&json!({ "t": now, "save": save.name, "progress": save.progress }));
        self.save_progress = save.progress;
        self.save_title = Some(saves::plain_title(&save.name).to_string());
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

    /// Builds the activity and hands it to Discord (unless paused); returns it.
    fn present(
        &mut self,
        st: Option<&State>,
        title: Option<&str>,
        launched: Option<u64>,
        now: u64,
    ) -> Option<Value> {
        let started = match (&self.session, launched) {
            (Some(s), _) => Some(s.started),
            // run mode, before the game appears: the launch counts as the start
            (None, Some(t)) if !self.seen_game => Some(t),
            _ => None,
        };
        let act = started.map(|started| {
            activity(&Snapshot {
                state: st,
                title,
                save_title: self.save_title.as_deref(),
                progress: self.save_progress,
                started,
                now,
                large_image: &self.cfg.large_image,
                large_text: &self.cfg.large_text,
            })
        });
        if let Some(d) = self.discord.as_mut() {
            match &act {
                Some(a) if !self.shared.paused() => d.set(a.clone()),
                _ => d.clear(),
            }
        }
        act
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
