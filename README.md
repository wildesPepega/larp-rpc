# larp-rpc

Discord Rich Presence for **GTA VI** (the Xbox Series build) running under the
[larp](https://github.com/larpcity/larp) compatibility layer, on Linux (Proton/Wine) and Windows.

Discord shows:

- the current mission by its title, in the game's language (`Mission: Island Dreams`), otherwise
  `Free roam` or `In the menu`
- your wanted level as stars, otherwise the last mission from your newest save
- the protagonist you play, Jason or Lucia, as the small image
- the in-game time when you hover over the large image, and the time since the game started

## How it works

Every 3 seconds larp-rpc reads a few values from the game's memory: the mission block, the player
block, the clock, the character manager and the game's text tables. It only reads. It never writes
to the game, injects code or attaches a debugger, and it talks to the Discord desktop client over
its local IPC socket or pipe.

The addresses belong to one build of the game: `game_scarlett_master.exe` 930.048.020 (PE
TimeDateStamp `0x6AF783D4`). With any other build larp-rpc only shows that you are playing, and
its log names the build it found.

## Linux

Download `larp-rpc-linux-x86_64.tar.gz` from the
[releases](https://github.com/wildesPepega/larp-rpc/releases) and unpack it.

Most distributions set `kernel.yama.ptrace_scope = 1`. With that setting only a parent of the
game, or a program with `CAP_SYS_PTRACE`, may read the game's memory. That gives two ways to run
larp-rpc.

### As a systemd user service (recommended)

The service runs in the background and picks the game up however you start it. It needs the
capability once:

```sh
sudo install -Dm755 larp-rpc /usr/local/bin/larp-rpc
sudo setcap cap_sys_ptrace=ep /usr/local/bin/larp-rpc
install -Dm644 larp-rpc.service ~/.config/systemd/user/larp-rpc.service
systemctl --user daemon-reload
systemctl --user enable --now larp-rpc.service
```

`CAP_SYS_PTRACE` lets this one program read the memory of other processes. larp-rpc only opens
processes of your own user whose command line names `larp.exe`, and only reads them. Keep the
binary where only root can change it (as `/usr/local/bin` above); replacing the file drops the
capability, so run `setcap` again after every update.

Check it with `systemctl --user status larp-rpc` or `journalctl --user -u larp-rpc -f`.

### As a wrapper (no root)

Start the game through larp-rpc. As the game's parent it may read the game without a
capability. In Steam's launch options for the game:

```
/path/to/larp-rpc run -- %command%
```

or in front of your launcher command, e.g.
`larp-rpc run -- ~/Larp/linux/run.sh --console series-s`. The wrapper ends with the game. If the
service already runs, the wrapper only starts the game and leaves Discord to the service.

## Windows

Download `larp-rpc-windows-x86_64.zip` from the
[releases](https://github.com/wildesPepega/larp-rpc/releases) and unpack it somewhere that stays,
for example `%LOCALAPPDATA%\Programs\larp-rpc`.

- `larp-rpc.exe` runs in a console window; closing the window stops it.
- `larp-rpc.exe autostart on` starts it with Windows, in the background. `larp-rpc.exe --background`
  starts it in the background right away. `autostart off` undoes it.
- To stop the background copy, end `larp-rpc.exe` in the Task Manager.

No administrator rights are needed. Some antivirus programs distrust any program that reads
another process's memory; the source is here, and the release is built by GitHub Actions from it.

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

## Files

In `~/.local/share/larp-rpc` (Linux) or `%LOCALAPPDATA%\larp-rpc` (Windows):

- `larp-rpc.log`: what larp-rpc did, and why it cannot read the game if it cannot.
- `missions.json`: mission ids and titles it has learned.
- `trace.jsonl`: what the game reported, one line per change and one a minute. It helps when you
  look into a crash or a hang: the last lines show the mission, stage and cutscene at the time.

## Troubleshooting

- `larp-rpc status` reads the running game once and prints what it sees.
- Nothing shows in Discord: the Discord desktop app must run (the browser version has no IPC),
  and "Share your activity" must be on (User Settings, Activity Privacy).
- An image is missing: the log says which. Discord keeps an application's asset list until it
  restarts, so newly uploaded assets show after a Discord restart.
- `kernel.yama.ptrace_scope is 2`: only the service with `CAP_SYS_PTRACE` works. With 3, nothing
  can read the game.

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

builds for the system you are on. For Windows, build on Windows, or cross-compile with
`cargo build --release --target x86_64-pc-windows-gnu` (needs MinGW-w64).

## Disclaimer

Not affiliated with Rockstar Games, Take-Two Interactive, Discord, or the larp project. GTA VI and
its characters are trademarks of their owners; this project contains none of the game's files.

## License

[MIT](LICENSE)
