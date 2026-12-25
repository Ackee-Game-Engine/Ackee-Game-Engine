# Third-party notices

The Ackee Engine is licensed under MIT OR Apache-2.0, at your option (see [LICENSE-MIT](LICENSE-MIT) and
[LICENSE-APACHE](LICENSE-APACHE)). This file lists everything in this
repository, or fetched into a build of it, that is **not** Ackee's own: what it is, where it is,
the licence it comes under, and where that licence's text is kept. The licence texts themselves
are in the files it points to.

Two generated files hold the full texts for what ships in binaries. Both are generated from
`Cargo.lock` by `scripts/third_party_notices.py`, and CI checks they are up to date:

- [`licenses/game-notices.txt`](licenses/game-notices.txt): what a packaged game contains (the
  player, the server and the Rust SDK). `ackee package` writes it into every game as
  `THIRD-PARTY-NOTICES.txt`.
- [`licenses/engine-notices.txt`](licenses/engine-notices.txt): what the engine's own programs
  contain (the `ackee` command, the editor, the launcher, the player and the server).

## In the engine's source

| What | Where | Licence | Text |
|---|---|---|---|
| Hack, a font | `crates/ackee_render/fonts/` (in-game UI text) | MIT and the Bitstream Vera licence | [Hack-LICENSE.txt](crates/ackee_render/fonts/Hack-LICENSE.txt) |
| Hanken Grotesk, a font | `crates/ackee_ui_kit/fonts/` (the editor and the launcher) | SIL Open Font License 1.1 | [OFL-HankenGrotesk.txt](crates/ackee_ui_kit/fonts/OFL-HankenGrotesk.txt) |
| Azeret Mono, a font | `crates/ackee_ui_kit/fonts/` (the editor and the launcher, and the wordmark in `docs/branding`) | SIL Open Font License 1.1 | [OFL-AzeretMono.txt](crates/ackee_ui_kit/fonts/OFL-AzeretMono.txt) |
| AMD FidelityFX SDK v1.1.4: FSR 1, the FSR 3.1 upscaler and FSR 3 frame generation, ported to WGSL and Rust | `crates/ackee_upscale` | MIT | [crates/ackee_upscale/LICENSES.md](crates/ackee_upscale/LICENSES.md), with every ported file listed, and the header of each ported shader |
| Minimal AgX by Benjamin Wrensch: the AgX tonemapper's constants and curve fit | `crates/ackee_render/src/grading.rs`, `crates/ackee_render/src/shaders/post.wesl` | MIT | [licenses/components/Minimal-AgX.txt](licenses/components/Minimal-AgX.txt), and the comment beside each copy |
| NVAPI's declarations for NVIDIA Reflex: the function ids, parameter structures and marker numbers of its low latency calls, transcribed from `nvapi.h`, `nvapi_lite_common.h` and `nvapi_interface.h` (<https://github.com/NVIDIA/nvapi>). No NVIDIA library is linked or shipped; the calls go to the `nvapi64.dll` the display driver installs | `crates/ackee_render/src/low_latency/nvapi.rs` | MIT | [licenses/components/NVAPI.txt](licenses/components/NVAPI.txt), and the comment at the head of the file |
| wgpu-hal and naga 30.0.1, with the engine's changes | `third_party/` | MIT OR Apache-2.0 | the licence files in each, and [third_party/PATCHES.md](third_party/PATCHES.md) for what changed |
| The Rust crates in `Cargo.lock` | compiled in | their own; none is GPL or AGPL only | the two generated files above |

The Rust crates include some under the Mozilla Public License 2.0 (symphonia, which decodes audio,
and triple_buffer). They are used unmodified, and the generated files say where their source is
published. The editor also compiles in egui's default fonts (Ubuntu Light, under the Ubuntu Font
Licence 1.0; Noto Emoji, under the SIL OFL 1.1; an emoji icon font, under MIT; and Hack). Their
licence texts are in `licenses/engine-notices.txt` under `epaint_default_fonts`.

Some of those crates compile in C and C++ from other projects: ufbx (MIT or Unlicense),
meshoptimizer (MIT), basis_universal (Apache-2.0), libopus (BSD-3-Clause), zstd (BSD) and ring's BoringSSL and fiat-crypto
code. Their notices are in the generated files too. One is a Rust port rather than compiled C:
zvidlib-vorbis-encoder, which encodes sounds to Ogg Vorbis at cook, is ported from libvorbis
1.3.7's encoder (BSD-3-Clause, [licenses/components/libvorbis.txt](licenses/components/libvorbis.txt)).

## Content

| What | Where | Licence | Text |
|---|---|---|---|
| MakeHuman's CC0 asset library: the base human, skins, eyes, brows, lashes, clothes and ARKit expressions, processed here | `content/humans`, and what `samples/portrait_assets` and `samples/seasons_assets` bake from it | CC0 1.0 | [content/humans/LICENSES.md](content/humans/LICENSES.md) |
| Everything else in `samples/*_assets` | the samples | Ackee's own, generated or written for this repository | each folder's `LICENSES.md` where it has one; otherwise the generator named in the file or in `crates/ackee_engine/examples/make_*` |

MakeHuman's application code (AGPL-3.0) and MPFB's (GPL) were not read or ported. Only its CC0
data files are used, as `content/humans/LICENSES.md` explains.

## Fetched by scripts, never committed

| What | Fetched by | Terms | Shipped with |
|---|---|---|---|
| NVIDIA Streamline (`sl.*.dll`) | `scripts/fetch-dlss.ps1`, from a Streamline SDK on disk | MIT | `STREAMLINE-LICENSE.txt` beside them, in the tools and in every package that carries them |
| NVIDIA DLSS libraries (`nvngx_dlss*.dll`), from the same SDK | `scripts/fetch-dlss.ps1` | NVIDIA RTX SDKs License. NVIDIA asks to be told before a game using DLSS is released commercially | `DLSS-LICENSE.txt` and `DLSS-NOTICES.txt` beside them, likewise |
| NVIDIA Reflex's Vulkan library (`NvLowLatencyVk.dll`), from the same SDK | `scripts/fetch-dlss.ps1` | NVIDIA Reflex SDK License | `REFLEX-LICENSE.txt` beside it, likewise |
| DirectX Shader Compiler (`dxcompiler.dll`, `dxil.dll`), from Microsoft's NuGet package or the Windows SDK | `scripts/fetch-dxc.ps1` | from NuGet (the default), the LLVM licence (NCSA) and MIT; with `-Source Sdk`, the Windows SDK licence's redistributable-code terms | `DXC-LICENSE.txt` beside them |
| DirectX 12 Agility SDK (`D3D12Core.dll`) | `scripts/fetch-agility.ps1` | Microsoft Software License Terms for Microsoft DirectX | `AGILITY-LICENSE.txt` beside it |
| MakeHuman's asset packs and MPFB2's `data/` folder, to rebuild `content/humans` | `scripts/fetch-makehuman.ps1`, `scripts/fetch-makehuman.sh` | CC0 1.0 | not shipped: `target/makehuman-src/` only |
| Poly Haven and ambientCG assets, when someone downloads them through the editor's Library tab | the editor | CC0 1.0 for the assets; each site's API terms for the service | the Library tab credits each site |

`tools/face_capture` can use MediaPipe and OpenCV if they are installed. They are not shipped.

### When a game ships them

The engine's own licence does not cover these libraries, and as MIT and Apache-2.0 it cannot pass
their suppliers' terms on to anyone. Each developer fetches them under the supplier's terms, and a
developer who ships a game with them is their distributor. What those terms ask of a distributor,
in short (the licence files beside each library are what apply, and this is not legal advice):

- **Keep the notices:** keep the licence files `ackee package` puts beside each library, and the
  libraries' own copyright notices.
- **Flow-down terms:** the Windows SDK's redistributable-code terms (DXC taken with
  `fetch-dxc.ps1 -Source Sdk`) and the DirectX 12 Agility SDK's terms ask a distributor to bind
  its end users to terms that protect Microsoft at least as much as Microsoft's own. NVIDIA's RTX
  SDKs License asks the same for DLSS. A game's end-user licence is where those terms go.
- **Indemnity:** Microsoft's and NVIDIA's terms ask the distributor to indemnify them against
  claims arising from its program.
- **Notice:** NVIDIA asks to be told before a game using DLSS is released commercially.
- **Names and marks:** no supplier name or trademark used in a way that suggests it endorses the
  game (see [Trademarks](#trademarks)).
- **Platforms:** only the platforms and architectures each supplier's list allows. DXC from the
  Windows SDK is x64 and x86 only.

A game that does not set up the optional libraries (DLSS, the Agility SDK) ships without them.
DXC 1.9 from NuGet, the default since 2026-10-03, comes under the LLVM licence (University of
Illinois/NCSA) and MIT, which ask only that the notices travel with it.

## Under its own licence: the Blender add-on

`tools/blender/` is licensed under the **GNU GPL, version 3 or later** ([LICENSE](tools/blender/LICENSE),
full text in [COPYING](tools/blender/COPYING)). It shares no code with the engine. The two
communicate only through files and a documented socket protocol
([Live link protocol](docs/book/src/reference/live-link.md)).

## Trademarks

NVIDIA, DLSS, RTX and NVIDIA Reflex are trademarks of NVIDIA Corporation. AMD, FidelityFX and FSR are trademarks
of Advanced Micro Devices, Inc. Unreal and Unreal Engine are trademarks of Epic Games, Inc. Unity
is a trademark of Unity Technologies. Blender is a trademark of the Blender Foundation. ARKit is a
trademark of Apple Inc. Autodesk, FBX, Maya and 3ds Max are trademarks of Autodesk, Inc. Substance 3D
is a trademark of Adobe. ZBrush is a trademark of Maxon. Houdini is a trademark of Side Effects
Software Inc. Marmoset Toolbag is a trademark of Marmoset LLC. Other names belong to their owners.

These names appear only to say what the engine works with, or to compare it with other engines.
Ackee is not affiliated with or endorsed by any of these companies. Ackee's own features use
generic names ("virtual geometry", "visual scripting graphs", "live link"), not other products'
names.

## Keeping this true

- **Code from elsewhere** comes only under a permissive licence (MIT, BSD, Apache-2.0, zlib, ISC,
  CC0 or similar). It keeps its notice in the file, is listed above, and is added to
  `COMPONENTS` in `scripts/third_party_notices.py` so its text reaches the generated files.
- **Do not read or port** source under restrictive terms: Unreal Engine's source (Epic's EULA,
  including the `Engine/Source` of an installed editor), Unity's C# reference source, NVIDIA's
  non-public SDK sources, GPL or AGPL code anywhere outside `tools/blender/`, leaked or decompiled
  code. Papers, talks, specifications and documentation are fine. Cite them in the code.
- **Assets** need a documented source, in the folder's `LICENSES.md` or in the generator that
  writes them. Never commit content from Fab/Quixel Megascans, the Unreal Marketplace, the Unity
  Asset Store, Mixamo, or sites whose licence forbids redistribution or limits use to one engine.
- **After changing dependencies**, run `scripts/third_party_notices.py` and commit what it
  writes. CI's `notices` job fails until you do.
