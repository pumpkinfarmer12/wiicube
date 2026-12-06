# WiiCube

Play Minecraft: Java Edition 26.3 on your Wii U. Join Java servers on the TV or the GamePad.

**Microsoft sign-in does not work right now**, so you can only join servers with `online-mode=false`. There is no
single player yet.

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

## More

[Controls](package/READ%20ME.txt) · [Settings](docs/configuration.md) · [Troubleshooting](docs/troubleshooting.md) ·
[Contributing](CONTRIBUTING.md)

## Credits

Based on [Horizon](https://playhorizon.dev) by Ludovic Marie and contributors. Uses
[rust-wiiu](https://github.com/rust-wiiu). [MIT license](LICENSE), [third-party notices](THIRD_PARTY_NOTICES.md).

Not an official Minecraft product. Not approved by or associated with Mojang, Microsoft or Nintendo.
