//! Linux: a StatusNotifierItem over D-Bus (KDE Plasma, GNOME with the AppIndicator extension,
//! XFCE, Cinnamon, MATE, LXQt, Budgie, waybar and others). Without a tray host the watcher keeps
//! running and says so in the log.

use super::{open_folder, TITLE};
use crate::autostart;
use crate::icon::{self, Level};
use crate::status::Shared;
use ksni::blocking::TrayMethods;
use ksni::menu::{CheckmarkItem, StandardItem};
use ksni::{Category, Icon, MenuItem, ToolTip, Tray};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;

struct LarpTray {
    shared: Arc<Shared>,
    state_dir: PathBuf,
}

impl Tray for LarpTray {
    const MENU_ON_ACTIVATE: bool = true;

    fn id(&self) -> String {
        "larp-rpc".into()
    }

    fn title(&self) -> String {
        "larp-rpc".into()
    }

    fn category(&self) -> Category {
        Category::ApplicationStatus
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        let level = self.shared.status().level;
        [22, 32, 48, 64]
            .into_iter()
            .map(|s| argb(s, level))
            .collect()
    }

    fn tool_tip(&self) -> ToolTip {
        let s = self.shared.status();
        ToolTip {
            title: "larp-rpc".into(),
            description: format!("{}\n{}", s.game, s.discord),
            ..Default::default()
        }
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let s = self.shared.status();
        let info = |label: String| -> MenuItem<Self> {
            StandardItem {
                label,
                enabled: false,
                ..Default::default()
            }
            .into()
        };
        let mut items = vec![info(TITLE.into()), info(s.game), info(s.discord)];
        if s.need_permission {
            items.push(
                StandardItem {
                    label: "Allow reading the game…".into(),
                    icon_name: "dialog-password".into(),
                    activate: Box::new(|_: &mut Self| {
                        std::thread::spawn(grant_permission);
                    }),
                    ..Default::default()
                }
                .into(),
            );
        }
        items.push(MenuItem::Separator);
        items.push(
            CheckmarkItem {
                label: "Show in Discord".into(),
                checked: !self.shared.paused(),
                activate: Box::new(|t: &mut Self| {
                    t.shared.paused.fetch_xor(true, Ordering::SeqCst);
                }),
                ..Default::default()
            }
            .into(),
        );
        items.push(
            CheckmarkItem {
                label: "Start on login".into(),
                checked: autostart::enabled(),
                activate: Box::new(|_: &mut Self| match autostart::set(!autostart::enabled()) {
                    Ok(msg) => log!("{msg}"),
                    Err(e) => log!("autostart: {e}"),
                }),
                ..Default::default()
            }
            .into(),
        );
        items.push(
            StandardItem {
                label: "Open log folder".into(),
                icon_name: "folder-open".into(),
                activate: Box::new(|t: &mut Self| open_folder(&t.state_dir)),
                ..Default::default()
            }
            .into(),
        );
        items.push(MenuItem::Separator);
        items.push(
            StandardItem {
                label: "Quit".into(),
                icon_name: "application-exit".into(),
                activate: Box::new(|t: &mut Self| t.shared.quit.store(true, Ordering::SeqCst)),
                ..Default::default()
            }
            .into(),
        );
        items
    }
}

/// ARGB32 in network byte order, as StatusNotifierItem wants it.
fn argb(size: u32, level: Level) -> Icon {
    let data = icon::rgba(size, level)
        .chunks_exact(4)
        .flat_map(|p| [p[3], p[0], p[1], p[2]])
        .collect();
    Icon {
        width: size as i32,
        height: size as i32,
        data,
    }
}

/// Gives this executable CAP_SYS_PTRACE through a graphical password prompt (pkexec), then
/// starts it again so the capability takes effect.
fn grant_permission() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let setcap = ["/usr/bin/setcap", "/usr/sbin/setcap", "/sbin/setcap"]
        .into_iter()
        .find(|p| std::path::Path::new(p).is_file())
        .unwrap_or("setcap");
    log!(
        "asking for permission: pkexec {setcap} cap_sys_ptrace=ep {}",
        exe.display()
    );
    let status = std::process::Command::new("pkexec")
        .args([setcap, "cap_sys_ptrace=ep"])
        .arg(&exe)
        .status();
    match status {
        Ok(s) if s.success() => {
            log!("permission granted; restarting");
            use std::os::unix::process::CommandExt;
            let err = std::process::Command::new(&exe)
                .args(std::env::args_os().skip(1))
                .exec();
            log!("cannot restart: {err}");
        }
        Ok(s) => log!(
            "permission not granted ({s}); in a terminal: sudo setcap cap_sys_ptrace=ep {}",
            exe.display()
        ),
        Err(e) => log!(
            "cannot run pkexec ({e}); in a terminal: sudo setcap cap_sys_ptrace=ep {}",
            exe.display()
        ),
    }
}

/// Shows the tray and runs `watch` on this thread until it returns.
pub fn run(shared: Arc<Shared>, state_dir: PathBuf, watch: impl FnOnce()) {
    let tray = LarpTray {
        shared: shared.clone(),
        state_dir,
    };
    let handle = match tray.spawn() {
        Ok(h) => Some(Arc::new(h)),
        Err(e) => {
            log!("no tray icon ({e}); running without one");
            None
        }
    };
    if let Some(h) = &handle {
        let h = h.clone();
        // a no-op update makes ksni send the new icon, tooltip and menu
        shared.on_change(Box::new(move || {
            h.update(|_: &mut LarpTray| {});
        }));
    }
    watch();
    if let Some(h) = handle {
        h.shutdown().wait();
    }
}
