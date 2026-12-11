# larp-rpc

Discord Rich Presence for **GTA VI** (the Xbox Series build) running under the
[larp](https://github.com/larpcity/larp) compatibility layer, on Linux (Proton/Wine) and Windows.
It sits in the tray, waits for `larp.exe`, keeps itself up to date, and shows in Discord:

- the current mission by its title, in the game's language (`Mission: Island Dreams`), otherwise
  `Free roam` or `In the menu`
- your wanted level as a party (`Wanted level (2 of 5)`), otherwise your story progress
  (`Story progress: Chapter 2 (20%)`): the chapter from the game's story flags, the percentage as
  the load menu shows it for your newest save
- the protagonist you play, Jason or Lucia, as the small image
- the in-game time when you hover over the large image, and the time since the game started

## Install

**Windows** (PowerShell, no administrator rights needed):

```powershell
irm https://raw.githubusercontent.com/wildesPepega/larp-rpc/main/install.ps1 | iex
```

**Linux** (run it as your user; it asks for your password once, for the reading helper):

```sh
curl -fsSL https://raw.githubusercontent.com/wildesPepega/larp-rpc/main/install.sh | sh
```

Both download the newest release, check it against the release's `SHA256SUMS`, set it to start
with your desktop session and start it. Run them again to switch modes; read them first if you
like ([install.ps1](install.ps1), [install.sh](install.sh)).

To remove it:

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/wildesPepega/larp-rpc/main/install.ps1))) -Uninstall
```

```sh
curl -fsSL https://raw.githubusercontent.com/wildesPepega/larp-rpc/main/install.sh | sh -s -- --uninstall
```

You can also download the program from the [releases](https://github.com/wildesPepega/larp-rpc/releases)
and start it yourself.

## The tray icon

The dot on the icon shows the state: **grey** while it waits for `larp.exe`, **green** while it
reads the game, **amber** when the game runs but cannot be read. The tooltip and the menu say
more. The menu has:

- **Show in Discord**: untick it to hide your activity without quitting
- **Start on login** (Linux) or **Start with Windows**
- **Check for updates**
- **Open log folder**
- **Allow reading the game…** (Linux, only when needed, see below)
- **Quit**

On Windows the icon may sit behind the `^` arrow of the taskbar; drag it onto the taskbar to keep
it in view.

## Updates

larp-rpc looks for a new release a minute after it starts and then every 6 hours. It downloads
the new version, checks it against the release's `SHA256SUMS`, and switches to it as soon as no
game is running, so your presence is never cut off mid-session. A beta also moves to newer betas; a
stable version only to stable releases. `auto_update = false` in the config turns this off;
**Check for updates** in the menu and `larp-rpc update` still work.

It updates itself where it is allowed to write: the install scripts put it in your user folders
(`%LOCALAPPDATA%\Programs\larp-rpc`, `~/.local/bin`). Copies in system folders or installed by a
package manager are left to whoever installed them; the menu then says that an update is
available.

## Linux details

### The reading helper

Most distributions set `kernel.yama.ptrace_scope = 1`. With it, only a parent of the game or a
program with the `CAP_SYS_PTRACE` capability may read the game's memory. A game started through
Steam or umu (larp's `run.sh`) runs in a container whose user namespace belongs to you, and that
is enough: larp-rpc reads it without any help. For other setups, giving larp-rpc itself
the capability would not survive its updates (replacing a file drops its capabilities), so
`install.sh` installs a small reading helper instead:
`/usr/local/libexec/larp-rpc/larp-rpc-reader`, a root-owned copy of larp-rpc with
`CAP_SYS_PTRACE`. larp-rpc starts it when it needs it and asks it for the bytes it wants.

The helper only reads, and only processes that belong wholly to the user who started it (every
user and group id, not set-id, not marked non-dumpable) and whose command line names `larp.exe`.
Its protocol is fixed, so it keeps working across updates of larp-rpc.

Without the helper the icon turns amber when the game runs, and the menu offers **Allow reading
the game…**, which installs it after asking for your password (pkexec). By hand:

```sh
sudo install -Dm755 ~/.local/bin/larp-rpc /usr/local/libexec/larp-rpc/larp-rpc-reader
sudo setcap cap_sys_ptrace=ep /usr/local/libexec/larp-rpc/larp-rpc-reader
```

Or start the game through larp-rpc, which makes it the game's parent; it needs no helper then. In
Steam's launch options for the game: `~/.local/bin/larp-rpc run -- %command%`. If the tray copy
already runs, `run` only starts the game and leaves Discord to it.

### Tray or service

`install.sh` picks the tray in a desktop session. `install.sh --service` installs a service
without a tray instead, for whichever of these runs the system: a systemd user service, a dinit
user or system service, an OpenRC service or a runit service (the system services run as your
user). Other options: `--version TAG`, `--prefix DIR`, `--no-helper`, `--no-start`,
`--uninstall`; `install.sh --help` lists them.

### Tray support

The icon is a StatusNotifierItem (the freedesktop tray standard). It shows in KDE Plasma, XFCE,
Cinnamon, LXQt, waybar and most other panels, and in GNOME with the
[AppIndicator extension](https://extensions.gnome.org/extension/615/appindicator-support/)
(Ubuntu has it on by default). Without a tray, larp-rpc keeps working and says so in its log. For
the old XEmbed trays of some window managers, run a bridge such as
[snixembed](https://git.sr.ht/~steef/snixembed).

## How it works

Every 3 seconds larp-rpc reads a few values from the game's memory: the mission block, the player
block, the clock, the character manager and the game's text tables. It only reads. It never writes
to the game, injects code or attaches a debugger, and it talks to the Discord desktop client over
its local IPC socket or pipe.

The addresses belong to one build of the game: `game_scarlett_master.exe` 930.048.020 (PE
TimeDateStamp `0x6AF783D4`). With any other build larp-rpc only shows that you are playing, and
its log names the build it found.

## Configuration

Everything works without a config file. To change something, copy `config.example.toml` to
`~/.config/larp-rpc/config.toml` (Linux) or `%APPDATA%\larp-rpc\config.toml` (Windows):

| Key | Default | |
|---|---|---|
| `discord_app_id` | the project's application | `""` turns Discord off |
| `large_image` | `logo` | an asset name of the application or an https URL |
| `large_text` | `Grand Theft Auto VI` | the in-game time is appended |
| `larp_data_dir` | from the running game | larp's data folder, the one that holds `7952987A` |
| `trace` | `true` | write `trace.jsonl` |
| `auto_update` | `true` | look for updates and install them while no game runs |

With your own Discord application, upload art assets named `logo`, `jason` and `lucia` (Developer
Portal, Rich Presence, Art Assets), or set `large_image` to a URL.

## Command line

```
larp-rpc                  tray icon, wait for the game (the default)
larp-rpc --no-tray        the same without a tray icon (for a service)
larp-rpc run CMD...       start CMD (the game's launcher) and watch while it runs
larp-rpc status           read the running game once and print what it sees
larp-rpc update           install the newest release now
larp-rpc autostart on|off start with the desktop session, or stop doing so
larp-rpc --config FILE    use another config file
```

On Windows the program has no console window of its own; `status` and the others print to the
console they are started from.

## Files

In `~/.local/share/larp-rpc` (Linux) or `%LOCALAPPDATA%\larp-rpc` (Windows), also reachable
through **Open log folder**:

- `larp-rpc.log`: what larp-rpc did, and why it cannot read the game if it cannot.
- `missions.json`: mission ids and titles it has learned.
- `trace.jsonl`: what the game reported, one line per change and one a minute. It helps when you
  look into a crash or a hang: the last lines show the mission, stage and cutscene at the time.

## Troubleshooting

- `larp-rpc status` reads the running game once and prints what it sees.
- Nothing shows in Discord: the Discord desktop app must run (the browser version has no IPC),
  and activity sharing must be on (User Settings, Activity Privacy).
- An image is missing: the log says which. Discord keeps an application's asset list until it
  restarts, so newly uploaded assets show after a Discord restart.
- `kernel.yama.ptrace_scope is 2`: only the reading helper works, `run` does not. With 3, nothing
  can read the game.
- Some antivirus programs distrust any program that reads another process's memory. The source is
  here, and every release is built from it by GitHub Actions.

## Finding more to show

While the game is readable, a JSON request in `<state folder>/dbg/request.json` makes larp-rpc
search or dump the game's memory, read-only, into `dbg/result.json` and `dbg/dump-<address>.bin`:

```json
{"search": [{"text": "Island Dreams"}, {"u32": 1635391589}], "max": 200, "context": 64,
 "dump": [[123145302310912, 4096]]}
```

The addresses that larp-rpc uses, and where they came from, are documented in `src/game.rs`.

## Building

```sh
cargo build --release
```

builds for the system you are on (on Windows with the MSVC toolchain, which also embeds the
icon). Cross-compiling for Windows from Linux works with
`cargo build --release --target x86_64-pc-windows-gnu` and MinGW-w64, without the icon.

## Disclaimer

Not affiliated with Rockstar Games, Take-Two Interactive, Discord, or the larp project. GTA VI and
its characters are trademarks of their owners; this project contains none of the game's files.

## License

[MIT](LICENSE)
