# Building

`./build.sh` does everything and puts the result in `sdcard/`. Run it again after changes: it does only what is new.
So far it has been run on a Mac only. Linux should work the same.

| Part | By itself | What it does |
| --- | --- | --- |
| Tools | `./dev.sh setup` | Installs the right Rust with rustup, and fetches the Wii U's standard library and `cargo-wiiu` into `.tools/` |
| Game data | `./dev.sh packs` | Makes `packs/blocks.pack`, `packs/sounds.pack` and `packs/world/` from your Minecraft |
| App | `./dev.sh build` | Builds the app (`wiicube.rpx`) |

To start over, delete `.tools/` and `packs/`.

## Game data

Your Minecraft has to be there, with 26.3 played once from the official launcher. Is it in an unusual
place? Put `HORIZON_MINECRAFT_DIR=/path/to/minecraft` into a file named `.env`.

The script also downloads Minecraft's `server.jar` from Mojang, for some facts about blocks and items. The
[Minecraft EULA](https://www.minecraft.net/eula) covers it. Java comes with the launcher.

**The packs are made of Mojang's files. Never share them or add them to the repository.**

## Windows

Nobody has tried this yet. Use [WSL](https://learn.microsoft.com/windows/wsl/install) with Ubuntu. In it, install
Rust, Git, a C compiler (`build-essential`) and a Java 25 JDK. Then put this in `.env`, with your Windows user name:

```
HORIZON_MINECRAFT_DIR=/mnt/c/Users/NAME/AppData/Roaming/.minecraft
```

## Giving a build to others

```sh
./dev.sh package bare
./dev.sh installer
```

This makes `release/` without the packs, and `WiiCube Installer` in it with the app inside. `LICENSES.txt` has to
go along with it. Whoever gets it runs the installer: it makes the packs from their own Minecraft (Java comes with
the launcher) and writes the card, keeping saves, sign-in and `config.txt`. The Mac app is signed only ad hoc, so
macOS asks once: System Settings, Privacy & Security, Open Anyway.

For a GitHub release, `./dev.sh release` (on a Mac, with the app ID in `.env`) makes all three installers zipped in
`release/` with `SHA256SUMS.txt`. Tag it with the installer's version, `v` first (`installer/Cargo.toml`): the
installer's update notice compares the two.

Over Wi-Fi it writes to the card in the console through Aroma's FTPiiU plugin (port 21, the card at
`/fs/vol/external01`), and looks for the console on the local network by itself. On opening it asks GitHub
whether a newer release is out, and only says so; offline it says nothing.

The installer is in `installer/`. Without a window: `wiicube-installer --card PATH` or `--wiiu ADDRESS`, with
`--minecraft PATH` if needed, or `--list` to see what it finds. For testing: `WIICUBE_FTP_PORT` (another port),
`WIICUBE_THEME=light|dark`, `WIICUBE_DEST=wifi`.

From a Mac, `./dev.sh installer windows` and `./dev.sh installer linux` make `release/WiiCube-Windows.zip` and
`release/WiiCube-Linux.tar.gz` (x86-64; Linux with glibc 2.17 or later). They need MinGW-w64, and Zig with
cargo-zigbuild (`brew install mingw-w64 zig`, `cargo install cargo-zigbuild`). The Linux one comes with
`Add to menu.sh`, which puts it in the desktop's app menu.

## How it works

The Wii U isn't a target that Rust knows. `wiicube/powerpc-nintendo-cafe.json` describes it, and Cargo builds
[rust-wiiu](https://github.com/rust-wiiu/rust)'s standard library together with the app. Four things differ from a
usual build:

- `vendor/horizon/crates/horizon-cafe` sets up what that library leaves to the program: larger network buffers, exact
  floating point, clean memory for new threads.
- `horizon_atomic::thread_local!` takes the place of `std::thread_local!`. The system has room for 16 of those.
- `tools/espresso-atomics.py` works around a fault of the console's processor. Without it the app hangs now and then
  on a console, but never in Cemu.
- `tools/main-stack.py` gives the main thread a larger stack, and `tools/hide-home.py` takes your folders' names out
  of the program.

The versions of all of it are at the top of `dev.sh` and in `rust-toolchain.toml`. They belong together.
