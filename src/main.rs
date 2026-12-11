//! larp-rpc: Discord Rich Presence for GTA VI (Xbox Series build) running under the larp
//! compatibility layer, on Linux (Wine/Proton) and Windows. It reads the game's memory, read-only,
//! and shows the current mission, the protagonist, the wanted level and the in-game time. By
//! default it sits in the tray and waits for larp.exe.

// a tray program: no console window (the CLI commands attach to the one they are started from)
#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

#[macro_use]
mod log;
mod autostart;
mod config;
mod debug;
mod discord;
mod game;
mod http;
mod icon;
mod platform;
mod presence;
mod process;
mod saves;
mod status;
mod store;
mod tray;
mod update;
mod version;
mod watch;

use config::Config;
use status::Shared;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

const USAGE: &str = "\
Usage:
  larp-rpc [--config FILE]              sit in the tray, wait for the game, keep Discord current
  larp-rpc [--config FILE] --no-tray    the same without a tray icon (for a service)
  larp-rpc [--config FILE] run CMD...   start CMD (the game's launcher) and watch while it runs
  larp-rpc [--config FILE] status       read the running game once and print what it shows
  larp-rpc autostart on|off             start with the desktop session (or stop doing so)
  larp-rpc update                       install the newest release now
  larp-rpc --version | --help";

/// EX_CONFIG: systemd does not restart the service for it (RestartPreventExitStatus).
const EXIT_CONFIG: u8 = 78;

enum Command {
    Watch,
    Run(Vec<OsString>),
    Status,
    Autostart(bool),
    Update,
}

fn main() -> ExitCode {
    // started from a console without redirected output: print into that console
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Console::{
            AttachConsole, GetStdHandle, ATTACH_PARENT_PROCESS, STD_OUTPUT_HANDLE,
        };
        if GetStdHandle(STD_OUTPUT_HANDLE).is_null() {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
    let mut args = std::env::args_os().skip(1);
    let mut config_path = None;
    let mut no_tray = false;
    let mut after_update = false;
    let command = loop {
        let Some(arg) = args.next() else {
            break Command::Watch;
        };
        match arg.to_str() {
            Some("--config") => {
                let Some(p) = args.next() else {
                    return usage_error("--config needs a file");
                };
                config_path = Some(PathBuf::from(p));
            }
            Some("--no-tray") => no_tray = true,
            Some(update::AFTER_UPDATE) => after_update = true,
            // the reading helper (Linux), started by the main program
            #[cfg(target_os = "linux")]
            Some(process::reader::READER_FLAG) => {
                let allow = process::is_users_game;
                return match process::reader::serve(
                    std::io::stdin().lock(),
                    std::io::stdout(),
                    allow,
                ) {
                    Ok(()) => ExitCode::SUCCESS,
                    Err(_) => ExitCode::FAILURE,
                };
            }
            // the icon as a PNG, for menu entries (install.sh)
            Some("--write-icon") => {
                let Some(p) = args.next() else {
                    return usage_error("--write-icon needs a file");
                };
                return match std::fs::write(&p, icon::png(256, icon::Level::None)) {
                    Ok(()) => ExitCode::SUCCESS,
                    Err(e) => {
                        eprintln!("larp-rpc: {e}");
                        ExitCode::FAILURE
                    }
                };
            }
            Some("-h" | "--help" | "help") => {
                println!(
                    "larp-rpc {}: {}\n\n{USAGE}",
                    env!("CARGO_PKG_VERSION"),
                    env!("CARGO_PKG_DESCRIPTION")
                );
                println!("\nConfig file:   {}", default_config_path().display());
                println!("Log and trace: {}", config::state_dir().display());
                return ExitCode::SUCCESS;
            }
            Some("-V" | "--version" | "version") => {
                println!("larp-rpc {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            Some("watch") => break Command::Watch,
            Some("status") => break Command::Status,
            Some("update") => break Command::Update,
            Some("run" | "--") => {
                let mut cmd: Vec<OsString> = args.by_ref().collect();
                if cmd.first().is_some_and(|a| a == "--") {
                    cmd.remove(0);
                }
                if cmd.is_empty() {
                    return usage_error("run needs a command");
                }
                break Command::Run(cmd);
            }
            Some("autostart") => match args.next().as_ref().and_then(|a| a.to_str()) {
                Some("on") => break Command::Autostart(true),
                Some("off") => break Command::Autostart(false),
                _ => return usage_error("autostart takes on or off"),
            },
            _ => return usage_error(&format!("unknown argument {arg:?}")),
        }
    };
    let config_path = config_path.unwrap_or_else(default_config_path);

    match command {
        Command::Watch => watch(&config_path, no_tray, after_update),
        Command::Run(cmd) => run(&config_path, &cmd),
        Command::Status => status(&config_path),
        Command::Autostart(on) => autostart(on),
        Command::Update => update_now(),
    }
}

fn usage_error(msg: &str) -> ExitCode {
    eprintln!("larp-rpc: {msg}\n\n{USAGE}");
    ExitCode::from(2)
}

fn default_config_path() -> PathBuf {
    config::config_dir().join("config.toml")
}

/// Creates the state folder and starts logging into it.
fn state_dir() -> PathBuf {
    let dir = config::state_dir();
    if let Err(e) = std::fs::create_dir_all(&dir) {
        eprintln!("larp-rpc: cannot create {}: {e}", dir.display());
    }
    log::to_file(&dir.join("larp-rpc.log"));
    dir
}

fn watch(config_path: &std::path::Path, no_tray: bool, after_update: bool) -> ExitCode {
    let cfg = match Config::load(config_path) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("larp-rpc: {e}");
            return ExitCode::from(EXIT_CONFIG);
        }
    };
    // after an update the old version may still be clearing Discord: wait for it
    let mut lock = platform::InstanceLock::acquire();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while lock.is_none() && after_update && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(250));
        lock = platform::InstanceLock::acquire();
    }
    let Some(_lock) = lock else {
        eprintln!("larp-rpc is already running");
        return ExitCode::SUCCESS;
    };
    let dir = state_dir();
    if after_update {
        update::cleanup();
        log!("updated to {}", env!("CARGO_PKG_VERSION"));
    }
    log!(
        "larp-rpc {} waiting for larp.exe",
        env!("CARGO_PKG_VERSION")
    );
    // only a hint: a game in Steam's or umu's container (a user namespace of this user) can be
    // read anyway; the tray offers the helper when a game turns out unreadable
    if let Some(problem) = process::access_problem().filter(|_| no_tray) {
        log!("{problem}");
    }
    let shared = Arc::new(Shared::default());
    let (w_shared, w_dir) = (shared.clone(), dir.clone());
    let watch = move || {
        watch::run(cfg, w_dir, None, w_shared);
    };
    if no_tray {
        watch();
    } else {
        tray::run(shared, dir, watch);
    }
    ExitCode::SUCCESS
}

fn run(config_path: &std::path::Path, cmd: &[OsString]) -> ExitCode {
    let code = |c: i32| ExitCode::from(u8::try_from(c).unwrap_or(1));
    // whatever goes wrong here, the game still starts
    let cfg = Config::load(config_path)
        .map_err(|e| eprintln!("larp-rpc: {e}"))
        .ok();
    let lock = cfg.as_ref().and_then(|_| platform::InstanceLock::acquire());
    let (Some(cfg), Some(_lock)) = (cfg, lock) else {
        return match platform::run_plain(cmd) {
            Ok(c) => code(c),
            Err(e) => {
                eprintln!("larp-rpc: cannot start {:?}: {e}", cmd[0]);
                ExitCode::from(127)
            }
        };
    };
    let dir = state_dir();
    let launch = match platform::Launch::spawn(cmd) {
        Ok(l) => l,
        Err(e) => {
            log!("cannot start {:?}: {e}", cmd[0]);
            return ExitCode::from(127);
        }
    };
    log!("larp-rpc {} started {cmd:?}", env!("CARGO_PKG_VERSION"));
    code(watch::run(
        cfg,
        dir,
        Some(launch),
        Arc::new(Shared::default()),
    ))
}

fn status(config_path: &std::path::Path) -> ExitCode {
    let cfg = match Config::load(config_path) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("larp-rpc: {e}");
            return ExitCode::from(EXIT_CONFIG);
        }
    };
    let candidates = process::find(None);
    if !candidates.iter().any(|c| c.likely) {
        eprintln!("larp.exe is not running");
        return ExitCode::FAILURE;
    }
    for c in candidates {
        let mem = match c.mem {
            Ok(m) => m,
            Err(e) => {
                if c.likely {
                    eprintln!("cannot read larp.exe (pid {}): {e}", c.pid);
                    if let Some(hint) = process::access_problem() {
                        eprintln!("{hint}");
                    }
                }
                continue;
            }
        };
        let base = match game::locate(&*mem, c.likely) {
            Ok(game::Locate::Found(b)) => b,
            Ok(game::Locate::OtherBuild(stamp)) => {
                eprintln!(
                    "pid {}: unsupported game build (TimeDateStamp {stamp:#x})",
                    c.pid
                );
                continue;
            }
            _ => continue,
        };
        let g = game::Game { mem, base };
        let st = match g.state() {
            Ok(s) => s,
            Err(e) => {
                eprintln!("pid {}: cannot read the game: {e}", c.pid);
                return ExitCode::FAILURE;
            }
        };
        let title = (st.mission != 0).then(|| g.text(st.mission)).flatten();
        let data = cfg.larp_data_dir.clone().or(c.data_dir);
        let save = data
            .as_deref()
            .map(saves::saves_dir)
            .and_then(|d| saves::latest(&d));
        let out = serde_json::json!({
            "pid": c.pid,
            "base": format!("{base:#x}"),
            "state": st.to_json(),
            "mission_title": title,
            "character": game::character_name(st.character),
            "larp_data_dir": data,
            "latest_save": save.as_ref().map(|s| &s.name),
            "story_progress": save.as_ref().and_then(|s| s.progress),
        });
        println!("{}", serde_json::to_string_pretty(&out).unwrap_or_default());
        return ExitCode::SUCCESS;
    }
    eprintln!("larp.exe runs, but its title image was not found (yet)");
    ExitCode::FAILURE
}

fn autostart(on: bool) -> ExitCode {
    match autostart::set(on) {
        Ok(msg) => {
            println!("{msg}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("larp-rpc: {e}");
            ExitCode::FAILURE
        }
    }
}

fn update_now() -> ExitCode {
    let exe = match update::replaceable() {
        Ok(e) => e,
        Err(why) => {
            eprintln!("larp-rpc: cannot update in place: {why}");
            return ExitCode::FAILURE;
        }
    };
    let release = match update::latest() {
        Ok(Some(r)) => r,
        Ok(None) => {
            println!("larp-rpc {} is up to date", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("larp-rpc: {e}");
            return ExitCode::FAILURE;
        }
    };
    let done = update::download(&release, &exe).and_then(|new| update::install(&new, &exe));
    match done {
        Ok(()) => {
            println!(
                "larp-rpc updated to {}; a running copy updates itself, or quit and start it again",
                release.tag
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("larp-rpc: {e}");
            ExitCode::FAILURE
        }
    }
}
