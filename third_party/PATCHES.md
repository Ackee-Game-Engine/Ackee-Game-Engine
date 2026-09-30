# Vendored and patched third-party crates

Crates here are copies of published crates with the smallest change the engine needs and cannot
wait for, wired in through `[patch.crates-io]` in the workspace `Cargo.toml`. They are excluded
from the workspace (`exclude = ["third_party"]`), so `cargo fmt`, clippy and the engine's tests
leave them as upstream wrote them. Each keeps its upstream licence files; nothing here is the
engine's own code.

The rule for adding to this list: the change exists upstream (merged, or a released version has
it), the copy is of the exact version `Cargo.lock` resolved, and the patch is a backport of that
change and nothing else. Every change is listed below with its upstream reference, and the entry
says when the copy can be dropped.

## wgpu-hal 30.0.1

- **Source:** the crates.io package `wgpu-hal` 30.0.1 (upstream commit
  `40f4a34ebaf56f9a046231f54125ad046239d3f3`, recorded in `.cargo_vcs_info.json`), copied
  unchanged apart from the list below. `Cargo.lock` from the package was left out (a path
  dependency's lock file is not read). Licence: MIT OR Apache-2.0 (`LICENSE.MIT`,
  `LICENSE.APACHE`).
- **Why:** RTX Mega Geometry ([ADR 0063](../docs/adr/0063-rtx-mega-geometry.md)) builds the ray
  scene's TLAS with raw Vulkan, because its instances name cluster BLAS that wgpu cannot build,
  and needs the `VkAccelerationStructureKHR` behind the `wgpu::Tlas` to build into. wgpu 30
  keeps that handle private.
- **Changes:**
  1. `src/vulkan/mod.rs`: `impl AccelerationStructure { pub unsafe fn raw_handle(&self) ->
     vk::AccelerationStructureKHR }`, with its safety notes. Backported from
     [gfx-rs/wgpu#10187](https://github.com/gfx-rs/wgpu/pull/10187) ("add raw_handle to Vulkan
     AccelerationStructure", merged 2026-08-30 for wgpu 31). The line above the `impl` names
     this file.
- **Also carried by:** `ackee package --static`, whose player builds in a workspace of its own and
  so would not see the patch: `crates/ackee_cli/src/static_player.rs` repeats the engine's
  `[patch.crates-io]` in the manifest it writes, with the paths made absolute.
- **Drop when:** the engine moves to wgpu 31 or later, which has the same method: delete this
  directory, the `[patch.crates-io]` entry and the `exclude`.
