# Troubleshooting

## Building

| What you see | What it is |
| --- | --- |
| `Rust isn't installed` | Get it from [rustup.rs](https://rustup.rs). A Rust from a package manager isn't enough |
| `couldn't read it. Minecraft …` | Play 26.3 once from the official launcher. If it is in an unusual place, set `HORIZON_MINECRAFT_DIR` ([how](configuration.md#when-building-environment-variables)) |
| `couldn't fetch …` | Check the connection and run `./build.sh` again. It goes on where it stopped |
| `linker 'cc' not found` | Install a C compiler: `xcode-select --install` on a Mac, `build-essential` on Ubuntu |
| `too many atomics: make espresso_stubs larger` | The app has grown: raise the size of `espresso_stubs` in `wiicube/src/sys.rs` |
| `warning: your user name … is still in …` | Look where, before you give the build to anybody |

## On the console

| What you see | What to do |
| --- | --- |
| WiiCube can't find its game data | `blocks.pack` belongs in `wiiu/wiicube/` on the card |
| It stops right after an update | Replace `blocks.pack` too: it belongs to the app's version |
| No sound | `sounds.pack` is missing |
| A server refuses an unverified name | It is in online mode: [sign-in](configuration.md#microsoft-sign-in) |
| "Mojang hasn't approved this app yet" | Your app ID is still waiting for Mojang |
| It is slow | Lower the render distance under Options, Video Settings, and join again |
| It hangs | Hold POWER for four seconds. The next start keeps that run's log as `log-before.txt` |

`wiiu/wiicube/log.txt` and `crash.txt` tell what happened. They go well with a bug report, but read them first: the
reason a server gave for closing the connection can have your name in it. Never attach `account.dat` or `config.txt`.
