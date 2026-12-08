# ADR 0006: Content packs behind a virtual file system; cooked models; `game.toml`

- **Status:** Accepted (`ackee_project::launcher` is `ackee_project::game_file` since [ADR 0150](0150-the-ackee-launcher.md); the file is still `game.toml`)
- **Date:** 2026-09-13

## Context
Phase 5 ships games. Until now the engine read loose files from the asset directory: RON scenes and prefabs, PNG textures, WAV sounds, and glTF models with base64 buffers and embedded PNGs. A shipped game should be one folder that starts with a double-click, load quickly, and fail at build time (not on a player's machine) when an asset is broken or missing. Gameplay code in both languages refers to assets by relative path (`"prefabs/laser.ron"`), and that must not change between development and shipping.

We considered:
1. **Copying the asset directory next to the player.** Simplest, but keeps glTF parsing and PNG decoding at load time, ships editor-only files, and validates nothing.
2. **An archive crate (zip) behind the loaders.** Mature, but zip's per-entry compression choices and directory structures are more than we need, and it doesn't solve cooking.
3. **Our own pack format behind a small virtual file system, plus cooked forms for expensive assets.**

## Decision
Use option 3.
- **`ackee_vfs`** owns the `.ackpak` format and a global mount table. `mount(root, pack)` makes the pack's files appear under `root`, a directory that need not exist. `read(path)` looks in mounted packs (most recent mount first) and falls back to `std::fs`. Every engine loader (`ackee_asset`, `ackee_scene`, `ackee_platform`, `ackee_audio`) reads through it, so gameplay paths and engine code are unchanged, and writes (save games, reports) still go to the disk.
- **The pack format** is a header, an index (name, offset, stored size, size, flags, FNV-1a hash) and the data. Entries are sorted and compressed with LZ4 only when that saves space, so a pack is deterministic. Every read checks the hash. The format carries a version; readers refuse other versions and tell the user to cook again. *Update 2026-12-08: the format is version 2 when a pack lists removed files, and readers take 1 and 2.*
- **Cooked models:** `ackee cook` imports each glTF and stores the resulting `ModelData` (meshes, materials, decoded images, skeleton, clips) in a versioned binary form under the original name. `load_gltf` recognizes the magic, so the renderer and animation code see exactly the data the importer produced; tests compare the two bit for bit. Textures stay PNG (already compressed), and sounds stay WAV.
- **Cooking validates:** the startup scene is parsed with its prefabs resolved, every prefab file is parsed, the input map is parsed, and each model and texture a scene or prefab references must exist inside the asset directory. References that leave the directory fail the cook, which is why the demo's crate model moved into `demo_assets/models`.
- **`game.toml`** (in `ackee_project::launcher`) describes a packaged game: modules, pack, scene, input map and window. `ackee package` writes it next to a copy of the player named after the project, the release-built module and the pack. The player reads it when started without arguments (or with `--game`); command-line options still override it, which is how CI replays input against a packaged build.
- **Saves** of packaged games go to the per-user data directory (`%APPDATA%` / `$XDG_DATA_HOME`), since the game folder may be read-only.

## Consequences
- **Good:** gameplay code, scenes and prefabs are identical in development and in shipped games, and both samples run from packs with byte-identical reports and frames (tested in `crates/ackee_engine/tests/package.rs`, and against a release build in CI).
- **Good:** broken scenes and missing assets fail `ackee cook` with the file and reference named.
- **Good:** models load without glTF, base64 or PNG work.
- **Cost:** any new loader must use `ackee_vfs::read` rather than `std::fs`, and any new expensive asset type needs its cooked form versioned alongside the pack.
- **Cost:** the mount table is process-global. That suits a player running one game; tests mount packs at unique directories.
- **Later (Phase 7):** textures that materials use are cooked too: a versioned `ACKTEXTR` form with the full mip chain in BC7 (color and data maps), BC5 (normal maps) or RGBA8, under the original name. Block compression is lossy, so packaged frames match loose files exactly only with `[cook] compress_textures = false`; simulation reports always match.
- **Not done (later done in Phase 6):** Rust static linking for shipping builds stays deferred; `ackee package --static` now links Rust or C++ modules into a generated player. Packaged games load their module through the C ABI like development builds, which also keeps C++ and Rust games packaged the same way.
