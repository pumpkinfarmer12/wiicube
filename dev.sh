#!/bin/sh
# The steps of build.sh one by one, and what helps with working on the app (docs/development.md).
# Settings come from the environment or from .env (docs/configuration.md).
#   dev.sh setup            fetch the tools for building into .tools/
#   dev.sh packs            make blocks.pack, sounds.pack and world/ from your own Minecraft
#   dev.sh build [demo]     build the app and its RPX
#   dev.sh package          all of that, and an SD card's contents in sdcard/ (this is build.sh)
#   dev.sh package bare     without the packs, in release/: the only kind to give to others
#   dev.sh installer        the installer, with that app in it, in release/ (after package bare)
#   dev.sh installer windows|linux   the same for Windows or Linux, made on this computer
#   dev.sh release          all three installers zipped in release/, with checksums (on a Mac)
#   dev.sh shaders          compile shaders/ again (only after changing them)
#   dev.sh run [fast]       (re)start the app in Cemu; fast: with its recompiler
#   dev.sh pad [ms] x ly=1  hold GamePad buttons and sticks in a demo build
#   dev.sh log [pattern]    the app's own output
#   dev.sh stop             close Cemu
W=$(cd "$(dirname "$0")" && pwd)

# The environment wins over .env.
if [ -f "$W/.env" ]; then
  while IFS='=' read -r name value || [ -n "$name" ]; do
    case "$name" in ''|\#*) continue ;; *[!A-Z0-9_]*) echo ".env: can't read the line starting \"$name\"" >&2; exit 1 ;; esac
    eval "set_already=\${$name+yes}"
    [ "$set_already" = yes ] || { eval "$name=\$value"; export "$name"; }
  done < "$W/.env"
fi
# The app looks at whether these are there at all, when it is compiled.
[ -n "$WIICUBE_MSA_CLIENT_ID" ] || unset WIICUBE_MSA_CLIENT_ID
unset WIICUBE_DEMO WIICUBE_SINGLE_PLAYER

if [ "$(uname)" = Darwin ]; then
  : "${CEMU:=/Applications/Cemu.app/Contents/MacOS/Cemu}" "${CEMU_DATA:=$HOME/Library/Application Support/Cemu}"
else
  : "${CEMU:=cemu}" "${CEMU_DATA:=${XDG_DATA_HOME:-$HOME/.local/share}/Cemu}"
fi
: "${GLSLCOMPILER:=glslcompiler}" "${PACKS:=$W/packs}"
# Where rustup is when it isn't on the PATH.
PATH="$PATH:${CARGO_HOME:-$HOME/.cargo}/bin:/opt/homebrew/opt/rustup/bin:/usr/local/opt/rustup/bin"
CARD="$CEMU_DATA/sdcard/wiiu/wiicube"
LOG="$CEMU_DATA/log.txt"
REL="$W/wiicube/target/powerpc-nintendo-cafe/release/wiicube"


# What building takes besides rustup, git and Python, each at the version that is known to work. The compiler is the
# usual Rust. Only the standard library is special: rust-wiiu's, as it is, with the crate in vendor/unwinding.
T="$W/.tools"
RUST=$(sed -n 's/^channel = "\(.*\)"/\1/p' "$W/rust-toolchain.toml")
STD=https://github.com/rust-wiiu/rust.git STD_AT=62606b70e351edb297db1fdd4b99c8b8ca440d38
BACKTRACE=https://github.com/rust-lang/backtrace-rs.git BACKTRACE_AT=d902726a1dcdc1e1c66f73d1162181b5423c645b
CARGO_WIIU=0.4.1
JARS=https://piston-data.mojang.com/v1/objects

fail() { echo "dev.sh: $*" >&2; exit 1; }
step() { echo "==> $*"; }
need() { command -v "$1" > /dev/null 2>&1 || fail "$2 not found ($1). Set $3."; }
# This Rust, whatever else is on the PATH.
cargo() { rustup run "$RUST" cargo "$@"; }
fetch() { # folder address commit [only]: one commit of a repository, without its history
  [ "$(git -C "$1" rev-parse HEAD 2> /dev/null)" = "$3" ] && return
  rm -rf "$1.new" "$1" && git init -q "$1.new" && git -C "$1.new" remote add origin "$2" || return 1
  [ -z "$4" ] || git -C "$1.new" sparse-checkout set --no-cone "$4" || return 1
  git -C "$1.new" fetch -q --depth 1 --filter=blob:none origin "$3" \
    && git -C "$1.new" -c advice.detachedHead=false checkout -q FETCH_HEAD && mv "$1.new" "$1"
}
setup() {
  for tool in git curl python3; do command -v $tool > /dev/null 2>&1 || fail "$tool isn't installed."; done
  command -v rustup > /dev/null 2>&1 || fail "Rust isn't installed. Get it from https://rustup.rs, then run this again."
  mkdir -p "$T" || exit 1
  rustup run "$RUST" rustc --version > /dev/null 2>&1 || {
    step "Installing Rust $RUST"; rustup toolchain install "$RUST" --profile minimal --no-self-update || exit 1; }
  [ "$(git -C "$T/rust" rev-parse HEAD 2> /dev/null)" = "$STD_AT" ] || step "Fetching the Wii U's standard library"
  fetch "$T/rust" "$STD" "$STD_AT" /library/ || fail "couldn't fetch $STD"
  # (The commit that one names for this isn't public.)
  fetch "$T/rust/library/backtrace" "$BACKTRACE" "$BACKTRACE_AT" || fail "couldn't fetch $BACKTRACE"
  [ -e "$T/unwinding" ] || ln -s ../vendor/unwinding "$T/unwinding" || exit 1
  [ "$("$T/bin/cargo-wiiu" wiiu --version 2> /dev/null)" = "cargo-wiiu $CARGO_WIIU" ] || {
    step "Installing cargo-wiiu"; cargo install -q cargo-wiiu --version "$CARGO_WIIU" --locked --force --root "$T" || exit 1; }
}
packs() { # unless there are some already, made by this version of the tool
  if [ -f "$PACKS/sounds.pack" ] && [ -f "$PACKS/blocks.pack" ] && [ -f "$PACKS/world/behaviours.bin" ] \
    && [ -z "$(find "$W/wiicube-prepare/src" -newer "$PACKS/blocks.pack")" ]; then return; fi
  mkdir -p "$PACKS" && PACKS=$(cd "$PACKS" && pwd) || exit 1
  H="$W/vendor/horizon"
  # The game's own program tells what the blocks and items are like. Half of that is in the server's.
  sha1=$(sed -n 's/.*"server_sha1": "\(.*\)".*/\1/p' "$H/research-lock.json")
  if [ ! -f "$T/server.jar" ] && [ -z "$HORIZON_SERVER_JAR" ]; then
    step "Fetching Minecraft's server.jar from Mojang"
    curl -fsSL -o "$T/server.jar.new" "$JARS/$sha1/server.jar" && mv "$T/server.jar.new" "$T/server.jar" || fail "couldn't fetch it"
  fi
  step "Reading your Minecraft"
  (cd "$H" && cargo run -q --release --locked -p horizon-prepare -- --prepare --complete --root "$H" \
    --server-jar "${HORIZON_SERVER_JAR:-$T/server.jar}") > "$T/game.txt" 2>&1 || {
    tail -5 "$T/game.txt" >&2
    fail "couldn't read it. Minecraft: Java Edition 26.3 must have been played once from the official launcher. All of it: $T/game.txt"; }
  step "Making the packs"
  (cd "$W/wiicube-prepare" && cargo run -q --release --locked -- "$H/.local/horizon-client/26.3" "$PACKS/blocks.pack") \
    > "$T/packs.txt" 2>&1 || { tail -5 "$T/packs.txt" >&2; fail "couldn't make them. All of it: $T/packs.txt"; }
  rm -rf "$H/.local" # over 1 GB, and quickly made again
}
build() { # [demo | strict]
  setup
  step "Building the app"
  [ "$1" = demo ] && export WIICUBE_DEMO=1
  (cd "$W/wiicube" && __CARGO_TESTS_ONLY_SRC_ROOT="$T/rust/library" cargo build --release --locked) || exit 1
  python3 "$W/tools/espresso-atomics.py" "$REL.elf" && python3 "$W/tools/hide-home.py" "$REL.elf" "$1" \
    && "$T/bin/cargo-wiiu" wiiu rpx "$REL.elf" > /dev/null && python3 "$W/tools/main-stack.py" "$REL.rpx" \
    || fail "the program was built, but not made into an RPX"
}

# dev.sh installer windows|linux: the installer for another computer, made on this one, zipped in release/.
# Windows needs MinGW-w64 (brew install mingw-w64); Linux needs Zig and cargo-zigbuild (brew install zig;
# cargo install cargo-zigbuild), and runs on glibc 2.17 and later. Some crates name the folder they were
# built in where --remap-path-prefix doesn't reach, so it's built from a copy in a neutral folder.
other_installer() {
  case "$1" in
    windows) T=x86_64-pc-windows-gnu; how=build; glibc=
      need x86_64-w64-mingw32-gcc "MinGW-w64 (brew install mingw-w64)" PATH
      export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc ;;
    linux) T=x86_64-unknown-linux-gnu; how=zigbuild; glibc=.2.17
      need cargo-zigbuild "cargo-zigbuild (brew install zig; cargo install cargo-zigbuild)" PATH ;;
  esac
  step "Building the installer for $1"
  [ -f "$W/package/icon.ico" ] || python3 "$W/package/art.py" "$W/package" || exit 1
  (cd "$W/installer" && rustup target add "$T" > /dev/null) || exit 1
  SRC="${TMPDIR:-/tmp}/wiicube-installer-src"; OUT="${TMPDIR:-/tmp}/wiicube-installer-target"
  rm -rf "$SRC" && mkdir -p "$SRC" || exit 1
  rsync -a --exclude target --exclude .git --exclude .local --exclude .env --exclude .tools --exclude packs \
    --exclude sdcard --exclude '*.app' "$W/" "$SRC/" || exit 1
  REAL=$(cd "$SRC" && pwd -P)
  flags=$(printf '%s\037%s\037%s' "--remap-path-prefix=$HOME=~" "--remap-path-prefix=$REAL=." "--remap-path-prefix=$SRC=.")
  (cd "$SRC/installer" && CARGO_PROFILE_RELEASE_STRIP=symbols CARGO_ENCODED_RUSTFLAGS="$flags" \
    cargo $how --release --locked --target "$T$glibc" --target-dir "$OUT") || exit 1
  rm -rf "$SRC"
  BIN="$OUT/$T/release/wiicube-installer"; [ "$1" = windows ] && BIN="$BIN.exe"
  for word in "$(basename "$HOME")" "$HOME"; do
    ! LC_ALL=C grep -qi -- "$word" "$BIN" || fail "$word is still in $BIN; look before sharing it"
  done
  NAME="WiiCube for $([ "$1" = windows ] && echo Windows || echo Linux)"; DIR="${TMPDIR:-/tmp}/$NAME"
  rm -rf "$DIR" && mkdir -p "$DIR" || exit 1
  cp "$W/package/READ ME.txt" "$W/package/MICROSOFT SIGN-IN.txt" "$DIR/" || exit 1
  python3 "$W/tools/licenses.py" "$DIR/LICENSES.txt" "$RUST" installer --target="$T" || exit 1
  cd "${TMPDIR:-/tmp}" || exit 1
  if [ "$1" = windows ]; then
    cp "$BIN" "$DIR/WiiCube Installer.exe" && rm -f "$W/release/WiiCube-Windows.zip" \
      && zip -9 -qr -X "$W/release/WiiCube-Windows.zip" "$NAME" || exit 1
    echo "Done: $W/release/WiiCube-Windows.zip"
  else
    # An app for the desktop's menu: the program, its icon, and a launcher that Add to menu.sh puts in place.
    cp "$BIN" "$DIR/wiicube-installer" && cp "$W/package/icon.png" "$DIR/wiicube-installer.png" || exit 1
    printf '%s\n' '[Desktop Entry]' 'Type=Application' 'Name=WiiCube Installer' \
      'Comment=Puts WiiCube on a Wii U SD card' 'Exec=wiicube-installer' 'Icon=wiicube-installer' \
      'Categories=Game;Utility;' 'StartupWMClass=wiicube-installer' > "$DIR/wiicube-installer.desktop"
    printf '%s\n' '#!/bin/sh' '# Adds WiiCube Installer to the app menu, run from where it is now.' \
      'here=$(cd "$(dirname "$0")" && pwd)' 'apps="${XDG_DATA_HOME:-$HOME/.local/share}"' \
      'mkdir -p "$apps/applications" "$apps/icons/hicolor/128x128/apps" || exit 1' \
      'cp "$here/wiicube-installer.png" "$apps/icons/hicolor/128x128/apps/" || exit 1' \
      'sed "s|^Exec=.*|Exec=\"$here/wiicube-installer\"|" "$here/wiicube-installer.desktop" > "$apps/applications/wiicube-installer.desktop" || exit 1' \
      'echo "WiiCube Installer is in the app menu."' > "$DIR/Add to menu.sh"
    chmod +x "$DIR/wiicube-installer" "$DIR/Add to menu.sh"
    rm -f "$W/release/WiiCube-Linux.tar.gz" && COPYFILE_DISABLE=1 tar --uid 0 --gid 0 --uname root --gname root --no-xattrs --no-mac-metadata \
      -czf "$W/release/WiiCube-Linux.tar.gz" "$NAME" || exit 1
    echo "Done: $W/release/WiiCube-Linux.tar.gz"
  fi
  rm -rf "$DIR"
}

case "$1" in
setup) setup ;;
packs) setup; packs ;;
build) build "$2"; echo "$REL.rpx" ;;
package)
  # The packs are Mojang's files. A build for others goes into release/ and has none.
  if [ "$2" = bare ]; then OUT="$W/release"; else OUT="$W/sdcard"; setup; packs; fi
  # (One for others mustn't have your name in it.)
  if [ "$2" = bare ]; then build strict; else build; fi
  step "Putting it together"
  SD="$OUT/wiiu"; mkdir -p "$SD/apps/wiicube" "$SD/wiicube"
  python3 "$W/package/art.py" "$W/package" || exit 1
  "$T/bin/cargo-wiiu" wiiu wuhb "$REL.rpx" "$SD/apps/wiicube/wiicube.wuhb" --name WiiCube --icon "$W/package/icon.png" \
    --tv-image "$W/package/tv.png" --drc-image "$W/package/gamepad.png" > /dev/null || exit 1
  cp "$W/wiicube/src/config.txt" "$SD/wiicube/" || exit 1
  [ "$2" = bare ] || { cp "$PACKS/blocks.pack" "$PACKS/sounds.pack" "$SD/wiicube/" && rm -rf "$SD/wiicube/world" \
    && cp -R "$PACKS/world" "$SD/wiicube/"; } || exit 1
  cp "$W/package/READ ME.txt" "$W/package/MICROSOFT SIGN-IN.txt" "$OUT/" || exit 1
  python3 "$W/tools/licenses.py" "$OUT/LICENSES.txt" "$RUST" || exit 1
  if [ "$2" = bare ]; then echo "Done: $OUT"; else
    echo "Done. Copy these two folders onto your SD card:"
    echo "  sdcard/wiiu/apps/wiicube   into the card's wiiu/apps"
    echo "  sdcard/wiiu/wiicube        into the card's wiiu"
    echo "Don't replace the card's whole wiiu folder: Aroma is in it. Don't share the .pack files or world/: they are Mojang's."
  fi ;;
installer)
  # Players run this: it makes the packs from their own Minecraft and writes the card (installer/).
  [ -f "$W/release/wiiu/apps/wiicube/wiicube.wuhb" ] || fail "no app to put in it yet: dev.sh package bare"
  case "$2" in windows|linux) other_installer "$2"; exit ;; ?*) fail "installer for what? windows or linux" ;; esac
  step "Building the installer"
  # (Source paths go into panic messages; a home folder is usually named after somebody.)
  # (The folder may have spaces in it: the flags go one per unit separator.)
  flags=$(printf '%s\037%s' "--remap-path-prefix=$HOME=~" "--remap-path-prefix=$W=.")
  (cd "$W/installer" && CARGO_ENCODED_RUSTFLAGS="$flags" cargo build --release --locked) || exit 1
  BIN="$W/installer/target/release/wiicube-installer"
  ! LC_ALL=C grep -qi -- "$(basename "$HOME")" "$BIN" || fail "your user name is still in $BIN; look before sharing it"
  if [ "$(uname)" = Darwin ]; then
    APP="$W/release/WiiCube Installer.app"; rm -rf "$APP"; mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
    cp "$BIN" "$APP/Contents/MacOS/" && cp "$W/installer/Info.plist" "$APP/Contents/" || exit 1
    ICONS="${TMPDIR:-/tmp}/wiicube.iconset"; rm -rf "$ICONS"; mkdir -p "$ICONS"
    [ -d "$W/package/WiiCube.icon" ] || python3 "$W/package/art.py" "$W/package" || exit 1
    if xcrun --find actool > /dev/null 2>&1; then
      # Xcode's actool makes the icon macOS 26 and later want, and an .icns for older ones.
      xcrun actool "$W/package/WiiCube.icon" --compile "$APP/Contents/Resources" --app-icon WiiCube \
        --platform macosx --target-device mac --minimum-deployment-target 11.0 \
        --output-partial-info-plist "${TMPDIR:-/tmp}/wiicube-icon.plist" > /dev/null || exit 1
    else
      for size in 16 32 128 256 512; do
        sips -z $size $size "$W/package/mac.png" --out "$ICONS/icon_${size}x${size}.png" > /dev/null
        sips -z $((size * 2)) $((size * 2)) "$W/package/mac.png" --out "$ICONS/icon_${size}x${size}@2x.png" > /dev/null
      done
      iconutil -c icns "$ICONS" -o "$APP/Contents/Resources/WiiCube.icns" || exit 1
    fi
    codesign -s - --force "$APP" || exit 1
    python3 "$W/tools/licenses.py" "$W/release/LICENSES.txt" "$RUST" installer || exit 1
    echo "Done: $APP"
  else
    cp "$BIN" "$W/release/" && python3 "$W/tools/licenses.py" "$W/release/LICENSES.txt" "$RUST" installer \
      && echo "Done: $W/release/wiicube-installer"
  fi ;;
release)
  # What goes on a GitHub release: the installer for each computer, zipped, and their checksums. The tag is
  # the installer's version (installer/Cargo.toml), so its update notice works.
  [ "$(uname)" = Darwin ] || fail "a release is made on a Mac (the Mac app can only be made there)"
  [ -n "$WIICUBE_MSA_CLIENT_ID" ] || fail "no WIICUBE_MSA_CLIENT_ID in .env: nobody could sign in, so nobody could play"
  sh "$0" package bare && sh "$0" installer && sh "$0" installer windows && sh "$0" installer linux || exit 1
  step "Zipping the Mac app"
  DIR="${TMPDIR:-/tmp}/WiiCube for Mac"; rm -rf "$DIR" && mkdir -p "$DIR" || exit 1
  ditto "$W/release/WiiCube Installer.app" "$DIR/WiiCube Installer.app" && cp "$W/release/LICENSES.txt" \
    "$W/package/READ ME.txt" "$W/package/MICROSOFT SIGN-IN.txt" "$DIR/" || exit 1
  rm -f "$W/release/WiiCube-Mac.zip" && ditto -c -k --norsrc --keepParent "$DIR" "$W/release/WiiCube-Mac.zip" || exit 1
  rm -rf "$DIR"
  cd "$W/release" && shasum -a 256 WiiCube-Mac.zip WiiCube-Windows.zip WiiCube-Linux.tar.gz > SHA256SUMS.txt || exit 1
  version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$W/installer/Cargo.toml" | head -1)
  echo "Done. For the release tagged v$version, upload from release/:"
  cat SHA256SUMS.txt | sed 's/^[0-9a-f]* */  /'; echo "  SHA256SUMS.txt" ;;
shaders)
  need "$GLSLCOMPILER" "CafeGLSL's glslcompiler" GLSLCOMPILER
  for s in terrain:terrain dynamic:dynamic dynamic:dynamic_blocks hud:hud ui:ui; do
    "$GLSLCOMPILER" -vs "$W/shaders/${s%:*}.vert" -ps "$W/shaders/${s#*:}.frag" -o "$W/wiicube/src/${s#*:}.gsh" || exit 1
  done ;;
run)
  need "$CEMU" Cemu CEMU
  [ -f "$REL.rpx" ] || fail "nothing built yet: dev.sh build"
  pkill -x Cemu; sleep 1; rm -f "$LOG"
  mkdir -p "$CARD" || exit 1
  for f in blocks.pack sounds.pack; do
    [ -f "$PACKS/$f" ] || [ -f "$CARD/$f" ] || fail "no $f yet: dev.sh packs"
    [ ! -f "$PACKS/$f" ] || cmp -s "$PACKS/$f" "$CARD/$f" || cp "$PACKS/$f" "$CARD/" || exit 1
  done
  # Single player's world data.
  [ ! -d "$PACKS/world" ] || diff -rq "$PACKS/world" "$CARD/world" >/dev/null 2>&1 \
    || { rm -rf "$CARD/world" && cp -R "$PACKS/world" "$CARD/"; } || exit 1
  [ -f "$CARD/config.txt" ] || cp "$W/wiicube/src/config.txt" "$CARD/"
  # Cemu 2.6's recompiler gets some of our code wrong (comparisons made of carries), so things
  # break that work on a console; the interpreter is right. "run fast" is for timing only.
  mode=--force-interpreter; [ "$2" = fast ] && mode=
  # (Writing to a socket the other side closed would kill Cemu; a console only says so.)
  nohup python3 -c 'import os,signal,sys; signal.signal(signal.SIGPIPE, signal.SIG_IGN); os.execvp(sys.argv[1], sys.argv[1:])' \
    "$CEMU" $mode -g "$REL.rpx" > "${TMPDIR:-/tmp}/cemu-out.txt" 2>&1 & ;;
pad) # pad [ms] names...: plays the GamePad in a demo build (see main.rs)
  shift; case "$1" in [0-9]*) ;; *) set -- 100 "$@" ;; esac
  echo "$(date +%s)$$ $*" > "$CARD/pad.txt"; sleep 0.3 ;;
log) grep -a -o '\[OSConsole\].*' "$LOG" | sed 's/\[OSConsole\] //' | grep -a -- "${2:-.}" ;;
stop) pkill -x Cemu; echo stopped ;;
*) sed -n 2,16p "$0" ;;
esac
