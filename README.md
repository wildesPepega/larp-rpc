# larp-rpc

Discord Rich Presence for **GTA VI** (the Xbox Series build) running under the
[larp](https://github.com/larpcity/larp) compatibility layer, on Linux (Proton/Wine) and Windows.
It sits in the tray, waits for `larp.exe`, and shows in Discord:

- the current mission by its title, in the game's language (`Mission: Island Dreams`), otherwise
  `Free roam` or `In the menu`
- your wanted level as stars, otherwise the last mission from your newest save
- the protagonist you play, Jason or Lucia, as the small image
- the in-game time when you hover over the large image, and the time since the game started

## The tray icon

The dot on the icon shows the state: **grey** while it waits for `larp.exe`, **green** while it
reads the game, **amber** when the game runs but cannot be read. The tooltip and the menu say
more. The menu has:

- **Show in Discord**: untick it to hide your activity without quitting
- **Start on login** (Linux) or **Start with Windows**
- **Open log folder**
- **Allow reading the game…** (Linux, only when needed, see below)
- **Quit**

## Windows

1. Download `larp-rpc-windows-x86_64.zip` from the
   [releases](https://github.com/wildesPepega/larp-rpc/releases) and unpack it somewhere that
   stays, for example `%LOCALAPPDATA%\Programs\larp-rpc`.
2. Start `larp-rpc.exe`. The icon appears in the notification area (it may sit behind the `^`
   arrow; drag it onto the taskbar to keep it in view).
3. Tick **Start with Windows** in its menu.

No administrator rights are needed. Some antivirus programs distrust any program that reads
another process's memory; the source is here, and the release is built from it by GitHub Actions.

## Linux

1. Download `larp-rpc-linux-x86_64.tar.gz` from the
   [releases](https://github.com/wildesPepega/larp-rpc/releases) and unpack it. The binary is
   static and runs on any x86-64 distribution.
2. Put it where it stays, for example:
   ```sh
   sudo install -Dm755 larp-rpc /usr/local/bin/larp-rpc
   ```
3. Start `larp-rpc` and tick **Start on login** in its menu.

### Permission to read the game

Most distributions set `kernel.yama.ptrace_scope = 1`. With it, only a parent of the game or a
program with the `CAP_SYS_PTRACE` capability may read the game's memory. When the game runs and
larp-rpc cannot read it, the icon turns amber and the menu offers **Allow reading the game…**: it
asks for your password (pkexec) to run `setcap cap_sys_ptrace=ep` on the binary and restarts
larp-rpc. In a terminal it is:

```sh
sudo setcap cap_sys_ptrace=ep /usr/local/bin/larp-rpc
```

`CAP_SYS_PTRACE` lets this one program read the memory of other processes. larp-rpc only opens
processes of your own user whose command line names `larp.exe`, and only reads them. Keep the
binary where only root can change it (as `/usr/local/bin` above). Replacing the file drops the
capability, so allow it again after every update.

Without the capability, start the game through larp-rpc instead, which makes it the game's
parent. In Steam's launch options for the game:

```
/usr/local/bin/larp-rpc run -- %command%
```

or in front of your launcher command, e.g.
`larp-rpc run -- ~/Larp/linux/run.sh --console series-s`. If the tray copy already runs, `run` only
starts the game and leaves Discord to it.

### Tray support

The icon is a StatusNotifierItem (the freedesktop tray standard). It shows in KDE Plasma, XFCE,
Cinnamon, LXQt, waybar and most other panels, and in GNOME with the
[AppIndicator extension](https://extensions.gnome.org/extension/615/appindicator-support/)
(Ubuntu has it on by default). Without a tray, larp-rpc keeps working and says so in its log. For
the old XEmbed trays of some window managers, run a bridge such as
[snixembed](https://git.sr.ht/~steef/snixembed).

### Without a tray: a systemd user service

```sh
sudo setcap cap_sys_ptrace=ep /usr/local/bin/larp-rpc
install -Dm644 larp-rpc.service ~/.config/systemd/user/larp-rpc.service
systemctl --user daemon-reload
systemctl --user enable --now larp-rpc.service
```

It runs `larp-rpc --no-tray`. Check it with `journalctl --user -u larp-rpc -f`.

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

With your own Discord application, upload art assets named `logo`, `jason` and `lucia` (Developer
Portal, Rich Presence, Art Assets), or set `large_image` to a URL.

## Command line

```
larp-rpc                  tray icon, wait for the game (the default)
larp-rpc --no-tray        the same without a tray icon
larp-rpc run CMD...       start CMD (the game's launcher) and watch while it runs
larp-rpc status           read the running game once and print what it sees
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
- `kernel.yama.ptrace_scope is 2`: only the capability works, `run` does not. With 3, nothing can
  read the game.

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
