//! The tray icon: its colour and tooltip show the state, its menu pauses Discord, toggles the
//! autostart, opens the log folder and quits. The watcher runs beside it.

use std::path::Path;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::run;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use self::windows::run;

pub const TITLE: &str = concat!("larp-rpc ", env!("CARGO_PKG_VERSION"));

/// Opens `path` in the file manager.
pub fn open_folder(path: &Path) {
    #[cfg(target_os = "linux")]
    let cmd = "xdg-open";
    #[cfg(windows)]
    let cmd = "explorer";
    match std::process::Command::new(cmd).arg(path).spawn() {
        // reap it, so it does not linger as a zombie
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
        }
        Err(e) => log!("cannot open {}: {e}", path.display()),
    }
}
