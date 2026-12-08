# Configuration

## On the console: `config.txt`

`wiiu/wiicube/config.txt` on the SD card. The app makes it if it is missing, and its own menus change everything in
it except `microsoft_app`. The [file it starts with](../wiicube/src/config.txt) explains each line.

| Name | Meaning | At first |
| --- | --- | --- |
| `server` | A server for the list: an address, or `Name @ address`. One a line, as many as you like | none |
| `microsoft_app` | The app ID to sign in with, instead of the one built in | none |
| `view_distance` | Chunks, 2 to 12 | 8 |
| `fov`, `sensitivity`, `invert_look` | Looking around | 70, 1.0, no |
| `brightness`, `view_bobbing`, `clouds` | As in Java | 50, yes, yes |
| `gamepad` | What the GamePad shows: `same`, `sharp` or `inventory` | `same` |
| `show_fps` | The frame rate in the corner | no |

Other files the app writes to `wiiu/wiicube`: `log.txt`, `log-before.txt` (the run before), `crash.txt` and
`account.dat`, which is the sign-in. **Never share `account.dat`.** It is sealed with a key made from the console's
serial number, but treat it like a password.

## When building: environment variables

`build.sh` and `dev.sh` take these from the environment, or else from `.env`. Make that file yourself, with one `NAME=value` a line and no quotes. Git ignores it.
None is required.

| Name | Meaning | Without it |
| --- | --- | --- |
| `WIICUBE_MSA_CLIENT_ID` | The app ID to build in | none: no sign-in, unless `config.txt` has an ID |
| `HORIZON_MINECRAFT_DIR` | The folder of your Minecraft | the official launcher's usual place |
| `PACKS` | Where the packs are | `packs/` |
| `GLSLCOMPILER` | CafeGLSL's compiler, for changing shaders | looked for on the `PATH` |
| `CEMU`, `CEMU_DATA` | The emulator, and its folder with `log.txt` and `sdcard/` | the usual places |

## Microsoft sign-in

Releases have an approved app ID built in. It isn't in this repository: a build of your own needs an app of your own,
registered in Azure and approved by Mojang ([MICROSOFT SIGN-IN.txt](../package/MICROSOFT%20SIGN-IN.txt) has every step),
in `WIICUBE_MSA_CLIENT_ID` or `microsoft_app`. The app ID isn't a secret, and there is no client secret. But it stands for whoever registered it:

- **Never use the releases' ID, Horizon's, or any other project's.**
- A build with an ID in it plays only with an account that owns the game, on every server. Mojang's rules ask for that.

Passwords are typed on microsoft.com on another device and never reach the app. The tokens stay on the console.
