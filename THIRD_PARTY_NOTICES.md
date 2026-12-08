# Third-party notices

The project itself is under the MIT license in [LICENSE](LICENSE). This is what it has from others.

## In this repository

- **Horizon**, in `vendor/horizon`: MIT, copyright (c) 2026 Ludovic Marie and the Horizon contributors
  ([license](vendor/horizon/LICENSE), [where it is from and what was changed](vendor/horizon/README.md)). The table in
  `wiicube-prepare/src/species.rs` is adapted from Horizon's `horizon-client/src/mobs/species.rs`, under the same
  license, and parts of the app follow Horizon's client.
- **unwinding**, in `vendor/unwinding`: version 0.2.11 of <https://github.com/nbdd0121/unwinding> by Gary Guo, MIT or
  Apache-2.0 ([MIT](vendor/unwinding/LICENSE-MIT), [Apache](vendor/unwinding/LICENSE-APACHE)). Changed: support for
  32-bit PowerPC (`src/arch.rs`, `src/unwinder/arch/`, `src/unwinder/frame.rs`), and `Cargo.toml` is cut down.
- **The target description** `wiicube/powerpc-nintendo-cafe.json`, from [rust-wiiu](https://github.com/rust-wiiu/rust)'s
  Rust, MIT or Apache-2.0.
- **fdlibm**, Sun's math library, in Rust: `horizon-core`'s `src/jmath/fdlibm.rs`, `src/jmath/fdlibm/` and
  `src/geometry/trig.rs` in there. Copyright (C) 1993, 2004 by Sun Microsystems, Inc. All rights reserved. Each file
  starts with its notice, which has to stay.
- The icon, the start-up pictures (`package/art.py` draws them), the splash texts and the shaders were made for this
  project. No texture, sound, font or model of Minecraft is here.

## Linked into the app

Cargo downloads these; they aren't in the repository. `tools/licenses.py` writes all of their notices to
`LICENSES.txt`, which has to go with every build that is given to others. In short:

| License | What |
| --- | --- |
| MIT, or MIT at choice | most crates, among them `cafe-sys`, `serde`, `rustls`, the RustCrypto crates, `png`, `qrcodegen` |
| MPL-2.0 | the `symphonia` crates (Ogg Vorbis), unmodified. Anybody who changes their files has to publish those files |
| BSD-3-Clause | `curve25519-dalek`, `ed25519-dalek`, `x25519-dalek`, `subtle`; a part of `encoding_rs` |
| ISC, Apache-2.0 | `rustls-webpki`, `untrusted`, `ring`, `zopfli` |
| Others | `webpki-roots` (CDLA-Permissive-2.0), `xxhash-rust` (BSL-1.0), `zlib-rs` (Zlib), `unicode-ident` (a part under Unicode-3.0) |

The Rust standard library, also linked in, is under MIT or Apache-2.0.

## The installer

The installer links the crates of `wiicube-prepare` and `horizon-prepare` and also `eframe`/`egui`, `rfd` and `ureq`
(MIT or Apache-2.0); `LICENSES.txt` covers it too. While it runs it downloads Mojang's `server.jar` for 26.3 from
Mojang and uses it on the player's own computer to make the game files; nothing of it is shipped.

## Used for building only

`cargo-wiiu` (GPL-3.0) packs the program and CafeGLSL, which is based on Mesa, compiles the shaders. Neither is
included or linked.
