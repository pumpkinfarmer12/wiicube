# WiiCube

Play Minecraft: Java Edition 26.3 on your Wii U. Join Java servers on the TV or the GamePad.

NOT AN OFFICIAL MINECRAFT PRODUCT. NOT APPROVED BY OR ASSOCIATED WITH MOJANG OR MICROSOFT.

## Download

You need a Wii U with [Aroma](https://aroma.foryour.cafe) and a Microsoft account that owns Java Edition, with 26.3
played once in the launcher.

1. Get the installer for your computer (Mac, Windows or Linux) from
   [Releases](https://github.com/pumpkinfarmer12/wiicube/releases/latest).
2. Open it with the Wii U's SD card plugged in, or over Wi-Fi. It makes the game files from your own Minecraft.
3. Start WiiCube from the Wii U Menu, sign in, and join a server.

Single player isn't in yet. The Windows installer hasn't been fully tested.

## Build it yourself

Needs a Mac or Linux computer with [Rust](https://rustup.rs), Git and Python 3 ([Windows](docs/building.md#windows)),
and your own app ID for signing in ([how](package/MICROSOFT%20SIGN-IN.txt)).

```sh
git clone https://github.com/pumpkinfarmer12/wiicube.git
cd wiicube
./build.sh
```

Then copy `sdcard/wiiu/apps/wiicube` into `wiiu/apps` and `sdcard/wiiu/wiicube` into `wiiu` on the SD card. Don't
replace the card's whole `wiiu` folder: Aroma is in there. [More](docs/building.md).

## More

[Controls](package/READ%20ME.txt) · [Settings](docs/configuration.md) · [Troubleshooting](docs/troubleshooting.md) ·
[Contributing](CONTRIBUTING.md)

## Contact

Bugs: [issues](https://github.com/pumpkinfarmer12/wiicube/issues). Anything else: pumpkinfarmer12@gmail.com

## Credits

Based on [Horizon](https://playhorizon.dev) by Ludovic Marie and contributors. Uses
[rust-wiiu](https://github.com/rust-wiiu). [MIT license](LICENSE), [third-party notices](THIRD_PARTY_NOTICES.md).

Not an official Minecraft product. Not approved by or associated with Mojang, Microsoft or Nintendo. WiiCube is an
independent fan project; its contributors, not Mojang or Microsoft, are responsible for it.
