//! What the watcher tells the tray, and what the tray asks of the watcher.

use crate::icon::Level;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Status {
    pub level: Level,
    /// "Waiting for larp.exe", "Mission: Island Dreams · Lucia", ...
    pub game: String,
    /// "Discord: connected", "Discord: not running", ...
    pub discord: String,
    /// Linux: larp.exe runs but this program may not read it; the tray offers to fix that.
    pub need_permission: bool,
    /// "Update v0.3.0 installs when the game is closed", or "".
    pub update: String,
}

type Notify = Box<dyn Fn() + Send + Sync>;

#[derive(Default)]
pub struct Shared {
    status: Mutex<Status>,
    notify: Mutex<Option<Notify>>,
    /// Discord shows nothing while set.
    pub paused: AtomicBool,
    /// The watcher ends (after clearing Discord) when set.
    pub quit: AtomicBool,
    /// The user asked to look for an update now.
    pub check_updates: AtomicBool,
}

impl Shared {
    pub fn status(&self) -> Status {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Stores `s`; on a change, tells the tray. Never call it from a tray callback.
    pub fn publish(&self, s: Status) {
        {
            let mut cur = self.status.lock().unwrap_or_else(|e| e.into_inner());
            if *cur == s {
                return;
            }
            *cur = s;
        }
        if let Some(n) = self
            .notify
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            n();
        }
    }

    pub fn on_change(&self, f: Notify) {
        *self.notify.lock().unwrap_or_else(|e| e.into_inner()) = Some(f);
    }

    pub fn paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }

    pub fn quitting(&self) -> bool {
        self.quit.load(Ordering::SeqCst)
    }
}
