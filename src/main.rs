//! larp-rpc: Discord Rich Presence for GTA VI (Xbox Series build) running under the larp
//! compatibility layer, on Linux (Wine/Proton) and Windows. It reads the game's memory, read-only,
//! and shows the current mission, the protagonist, the wanted level and the in-game time.

#[macro_use]
mod log;
mod config;
mod debug;
mod discord;
mod game;
mod platform;
mod presence;
mod process;
mod saves;
mod store;
mod watch;

use config::Config;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "\
Usage:
  larp-rpc [--config FILE]              watch for the game and keep Discord current
  larp-rpc [--config FILE] run CMD...   start CMD (the game's launcher) and watch while it runs
  larp-rpc [--config FILE] status       read the running game once and print what it shows
  larp-rpc autostart on|off             Windows: start with Windows, without a console window
  larp-rpc --background                 Windows: watch without a console window
  larp-rpc --version | --help";

/// EX_CONFIG: systemd does not restart the service for it (RestartPreventExitStatus).
const EXIT_CONFIG: u8 = 78;

enum Command {
    Watch,
    Run(Vec<OsString>),
    Status,
    Autostart(bool),
}

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let mut config_path = None;
    let mut background = false;
    let mut passed = Vec::new(); // what a background relaunch gets
    let command = loop {
        let Some(arg) = args.next() else {
            break Command::Watch;
        };
        match arg.to_str() {
            Some("--config") => {
                let Some(p) = args.next() else {
                    return usage_error("--config needs a file");
                };
                passed.extend([arg, p.clone()]);
                config_path = Some(PathBuf::from(p));
            }
            Some("--background") => background = true,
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
        Command::Watch => watch(&config_path, background, passed),
        Command::Run(cmd) => run(&config_path, &cmd),
        Command::Status => status(&config_path),
        Command::Autostart(on) => autostart(on),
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

fn watch(config_path: &std::path::Path, background: bool, passed: Vec<OsString>) -> ExitCode {
    if background {
        #[cfg(windows)]
        return match platform::relaunch_in_background(&passed) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("larp-rpc: cannot start in the background: {e}");
                ExitCode::FAILURE
            }
        };
        #[cfg(not(windows))]
        {
            let _ = passed;
            return usage_error("--background is for Windows; on Linux use the systemd service");
        }
    }
    let _ = passed;
    let cfg = match Config::load(config_path) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("larp-rpc: {e}");
            return ExitCode::from(EXIT_CONFIG);
        }
    };
    let Some(_lock) = platform::InstanceLock::acquire() else {
        eprintln!("larp-rpc is already running");
        return ExitCode::SUCCESS;
    };
    let dir = state_dir();
    if let Some(problem) = process::access_problem() {
        log!("{problem}");
        return ExitCode::from(EXIT_CONFIG);
    }
    log!(
        "larp-rpc {} watching for larp.exe",
        env!("CARGO_PKG_VERSION")
    );
    watch::run(cfg, dir, None);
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
    code(watch::run(cfg, dir, Some(launch)))
}

fn status(config_path: &std::path::Path) -> ExitCode {
    let cfg = match Config::load(config_path) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("larp-rpc: {e}");
            return ExitCode::from(EXIT_CONFIG);
        }
    };
    let candidates = process::find();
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
            "latest_save": save.map(|(_, n)| n),
        });
        println!("{}", serde_json::to_string_pretty(&out).unwrap_or_default());
        return ExitCode::SUCCESS;
    }
    eprintln!("larp.exe runs, but its title image was not found (yet)");
    ExitCode::FAILURE
}

fn autostart(on: bool) -> ExitCode {
    #[cfg(windows)]
    return match platform::autostart(on) {
        Ok(msg) => {
            println!("{msg}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("larp-rpc: {e}");
            ExitCode::FAILURE
        }
    };
    #[cfg(not(windows))]
    {
        let _ = on;
        eprintln!(
            "On Linux, larp-rpc starts as a systemd user service:\n  \
             systemctl --user enable --now larp-rpc.service   (or disable --now)"
        );
        ExitCode::from(2)
    }
}
