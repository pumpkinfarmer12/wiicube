# Horizon's crates

These crates are from [Horizon](https://playhorizon.dev), Minecraft: Java Edition rewritten in Rust. Copyright (c) 2026
Ludovic Marie and the Horizon contributors, under the MIT license in [LICENSE](LICENSE). They were taken from
<https://github.com/shopifygav222/horizon-pocket-edition-ios>, a port of Horizon to iOS, at commit
`602de37c215ea2c0d20cd8e5c0ca0a84f65d89f4`. Only what the app and the pack tool need is here, and `Cargo.toml` is cut
down to it. `crates/horizon-prepare`, the Java files it compiles (`mods/`) and `research-lock.json` are unchanged. The crates' examples and
test programs are left out. Horizon isn't responsible for this copy: report problems with it to this repository.

## Changes for the Wii U

New:

- `crates/horizon-atomic`: 64-bit atomics for a processor that has none
- `crates/horizon-atomic/src/local.rs`: thread-local variables for a system with room for 16
- `crates/horizon-cafe`: the system's random numbers for `getrandom`, and what its standard library leaves open
- `crates/horizon-mobs`: how mobs move, taken from `horizon-client/src/mobs/` with only what a client of a server needs
- `crates/horizon-protocol/src/crypto/tables.rs`: AES/CFB8 with tables, for processors without AES instructions

In every file that has some, `thread_local!` became `horizon_atomic::thread_local!`. Other changes, mostly to use `horizon-atomic` and to leave out what the console lacks:

- `crates/horizon-assets/Cargo.toml`
- `crates/horizon-assets/src/resource_source.rs`
- `crates/horizon-assets/src/zip.rs`
- `crates/horizon-core/Cargo.toml`
- `crates/horizon-core/src/density/graph/compiler.rs`
- `crates/horizon-core/src/java_hash_map.rs`
- `crates/horizon-core/src/jmath.rs`
- `crates/horizon-core/src/lib.rs`
- `crates/horizon-mod-runtime/Cargo.toml`
- `crates/horizon-mod-runtime/src/attachments/index.rs`
- `crates/horizon-mod-runtime/src/block_entities.rs`
- `crates/horizon-mod-runtime/src/water_tickets.rs`
- `crates/horizon-protocol/Cargo.toml`
- `crates/horizon-protocol/src/connection.rs`
- `crates/horizon-protocol/src/crypto.rs`
- `crates/horizon-threads/Cargo.toml`
- `crates/horizon-threads/src/alloc_count.rs`
- `crates/horizon-threads/src/allocator_stats.rs`
- `crates/horizon-threads/src/capped.rs`
- `crates/horizon-threads/src/heap_census.rs`
- `crates/horizon-threads/src/jobs.rs`
- `crates/horizon-threads/src/lib.rs`
- `crates/horizon-threads/src/profile.rs`
- `crates/horizon-threads/src/profile/tests.rs`
- `crates/horizon-threads/src/sampler.rs`
- `crates/horizon-world/Cargo.toml`
- `crates/horizon-world/src/damage_source/resources/tests.rs`
- `crates/horizon-world/src/item_defaults.rs`
- `crates/horizon-world/src/loot_fill_tests.rs`
- `crates/horizon-world/src/native_load_context.rs`
- `crates/horizon-world/src/level/data.rs`, `level/data/cache.rs`, `level/mod.rs`: `Behaviours::snapshot` and
  `from_snapshot`, so single player can load block behaviours from a small file instead of a 55 MB JSON one
- `crates/horizon-world/src/worldgen/generator/data.rs`: `GeneratorData::load_given`, which takes those behaviours
- `crates/horizon-guest-stack/src/lib.rs`: one test is ignored, because it reads crates that are not here
