# WiiCube

Play Minecraft: Java Edition 26.3 on your Wii U. Join Java servers on the TV or the GamePad, or play single player.

NOT AN OFFICIAL MINECRAFT PRODUCT. NOT APPROVED BY OR ASSOCIATED WITH MOJANG OR MICROSOFT.

You play with a Microsoft account that owns Java Edition, on every server. Signing in needs your own app ID that
Mojang approved ([how](package/MICROSOFT%20SIGN-IN.txt)); until then the game can't be played. Single player is
new: one world, survival or creative; no mobs or furnaces yet.

## You need

- A Wii U with [Aroma](https://aroma.foryour.cafe)
- Minecraft: Java Edition, with 26.3 played once
- A Mac or Linux computer with [Rust](https://rustup.rs), Git and Python 3 ([Windows](docs/building.md#windows))

## Build

```sh
git clone https://github.com/pumpkinfarmer12/wiicube.git
cd wiicube
./build.sh
```

## Install

1. Copy `sdcard/wiiu/apps/wiicube` into `wiiu/apps` on the SD card.
2. Copy `sdcard/wiiu/wiicube` into `wiiu` on the SD card.
3. Start WiiCube from the Wii U Menu.

Don't replace the card's whole `wiiu` folder. Aroma is in there.

Or let the installer do it: `./dev.sh package bare && ./dev.sh installer`, then open the installer in `release/`
([more](docs/building.md#giving-a-build-to-others)).

## More

[Controls](package/READ%20ME.txt) · [Settings](docs/configuration.md) · [Troubleshooting](docs/troubleshooting.md) ·
[Contributing](CONTRIBUTING.md)

## Credits

Based on [Horizon](https://playhorizon.dev) by Ludovic Marie and contributors. Uses
[rust-wiiu](https://github.com/rust-wiiu). [MIT license](LICENSE), [third-party notices](THIRD_PARTY_NOTICES.md).

Not an official Minecraft product. Not approved by or associated with Mojang, Microsoft or Nintendo. WiiCube is an
independent fan project; its contributors, not Mojang or Microsoft, are responsible for it.
