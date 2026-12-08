# Development

| Folder | What it is |
| --- | --- |
| `wiicube/` | The app: GX2 renderer, GamePad, sound, menus, network thread, sign-in |
| `wiicube-prepare/` | Runs on the computer; makes the packs |
| `vendor/horizon/` | Horizon's crates, with the changes the Wii U needs ([list](../vendor/horizon/README.md)) |
| `vendor/unwinding/` | For panics: the unwinding crate, with support for the Wii U's processor |
| `shaders/` | GLSL sources; `./dev.sh shaders` compiles them to the `.gsh` files in `wiicube/src`, with [CafeGLSL](https://github.com/Exzap/CafeGLSL) |
| `package/` | Texts for the SD card, and `art.py`, which draws the icon and start-up pictures |
| `tools/` | Steps of the build, and a stand-in for Microsoft's services |

Each file in `wiicube/src` starts with what it is for; begin with `main.rs`. The console is big-endian, has three
cores, 32-bit atomics only and no memory protection below a stack. `horizon-atomic` stands in for 64-bit atomics and
for `thread_local!`. Start threads with `sys::thread`, which gives them a stack that is large enough.

## Running in Cemu

```sh
./dev.sh packs
./dev.sh build
./dev.sh run      # with Cemu's interpreter: slow, but right
./dev.sh log
```

`run` also puts the packs on Cemu's SD card. `run fast` uses Cemu's recompiler, which gets some of this code wrong. Use it for timing and for looking around, and
check anything strange with the interpreter. Some things show only on a console: atomics, real speed, and how the
system takes sound and screens. `./dev.sh pad minus stickr` in a demo build goes through what HOME does (`zl minus stickr`: closing
the game from there).
The interpreter runs all three cores as one: when it is slow, as with the window hidden, the world may not appear.
For `dev.sh log` turn on all categories in Cemu's logging settings.

Single player (`wiicube/src/server.rs`) is only in builds made with `WIICUBE_SINGLE_PLAYER=1` and demo builds. It reads `packs/world/`. The recompiler can't read its generator data, so test it
with the interpreter, which takes about two minutes to load and is slow to make chunks: a `view_distance` of 2 on
Cemu's card helps. A demo build joins the first server by itself, so leave `server =` empty on the card to test it.
Once read, the world data is kept: a world opened again opens in seconds.

## Demo builds

`./dev.sh build demo` makes a build that can be driven from the computer. It joins the first server in `config.txt` by
itself, writes chat, names and addresses to `log.txt`, and presses what `dev.sh pad` says:

```sh
./dev.sh pad 500 ly=1     # walk for half a second
./dev.sh pad a            # press A
```

`main.rs` (at `DEMO`) has all the names. Never give a demo build to others.

## A server

Use a server of your own on the computer, for example Paper for 26.3 with `server-ip=127.0.0.1`. Don't test on
other people's servers. The app plays only signed in: on Cemu, sign in through the stand-in below once (the sign-in
stays on Cemu's card), and the server may then be in either mode.

## Sign-in without an account

`tools/services.py` stands in for Microsoft, Xbox and Mojang, with keys it makes itself. No real account or app ID is
involved.

1. `python3 tools/services.py test-online/services` (it needs `openssl`).
2. Start a server with `online-mode=true` and
   `java -Dminecraft.api.discovery.host=http://127.0.0.1:8099/discovery -jar server.jar`.
3. On Cemu's card put `http://127.0.0.1:8099` into `wiiu/wiicube/services.txt` and `microsoft_app = test-app` into
   `config.txt`. Only demo builds look at `services.txt`.
4. Sign in in the app, and `curl 127.0.0.1:8099/approve` in place of typing the code. The start of the script lists
   how to make things fail.

## Tests

```sh
cd vendor/horizon
cargo +stable test --locked --workspace --exclude horizon-protocol --exclude horizon-prepare
cargo +stable test --locked --release -p horizon-protocol
```

The protocol crate's tests need an optimized build: some run on a small stack on purpose. One of `horizon-core`'s
compares NaN bits and needs an unoptimized one. Those of `horizon-prepare` need the rest of Horizon.
Ignored tests need prepared game data or are measurements.
The app has no automatic tests; check changes in Cemu, and on a console if you can.
