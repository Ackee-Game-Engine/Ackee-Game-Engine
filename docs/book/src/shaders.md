# Shaders

The renderer's shaders are [WESL](https://wesl-lang.dev): WGSL with `import` of modules by
path and `@if` conditional translation. They live in `crates/ackee_render/src/shaders`, are
compiled into the engine (`BUILTIN_SHADERS`), and compile to the WGSL wgpu hands to naga when
the engine is built (`build.rs`, for every feature set the renderer can ask for; a shader
directory compiles at run time), so nothing after the compiler changes: both tiers, Vulkan, Direct3D 12 with DXC, and GL
see plain WGSL. This chapter is for people working on the engine's shaders; why the engine
chose WESL, and how the move kept every frame the same, is
[ADR 0124](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0124-wesl-shader-modules.md).

## Modules

A file is a module, named by its path under `shaders/`: `common/lighting.wesl` is
`package::common::lighting`. A shader imports what it uses, item by item:

```wgsl
import package::common::frame::{frame, environment_sampler};
import package::common::lighting::{light_contribution, shadow_factor};
@if(TIER_FULL) import package::common::probes::ProbeFrame;
```

The shader the renderer builds as `forward.wgsl` is the module in `forward.wesl`; callers keep
using the `.wgsl` name. The library in `common/` is what most shaders import:

| Module | What it holds |
|---|---|
| `common/frame` | The frame bind group (group 0): the frame uniform, the light clusters, shadow maps, image-based lighting, probes, reflections, the sky's table |
| `common/lighting` | The BRDF terms, shadows, fog, sky ambient, decals and the light functions, and reading the dynamic probes |
| `common/surface_state` | Wet, puddled, snowy and tracked ground (needs the frame bind group) |
| `common/object`, `common/material`, `common/parameters` | A drawn object, its material and the global material parameters |
| `common/forward_shading` | The forward pass's vertex output and fragment entry points, shared by every lit geometry path |
| `common/depth`, `common/octahedral`, `common/gbuffer` | Depth packing, normal encoding, the deferred G-buffer |

Three rules come from the engine writing each module's own text for naga (rather than WESL's
printer, which would reformat every shader):

- **One scope in the output.** Two modules the same shader imports may not declare the same
  name; the compile names both files. Give library items distinct names.
- **No renaming and no qualified names.** `import a::b as c` and `package::a::b()` in code are
  refused: the name would reach naga as written.
- **Order is import order.** A module's imports are written before it, depth first in the order
  of its `import` lines. That order is naga's declaration order, so it only matters when you
  compare output byte for byte; an import cycle is refused at the `import` that closes it.

A module imported for nothing (`import package::common::surface_state;`) is still written into
the shader, which is how a library makes sure something comes before it.

## Features

`@if(NAME)`, `@elif(NAME)` and `@else` go on a declaration, a statement, a struct member, a
function parameter or an `import`, with `!`, `&&`, `||` and parentheses. The names are the
renderer's capability defines, set from `RenderCaps` (`shader_defines` in `renderer.rs`); a name
that is not set is false:

| Feature | When |
|---|---|
| `TIER_FULL` / `TIER_DOWNLEVEL` | The tier |
| `DEPTH_PACKED` | No renderable 32-bit float textures |
| `RAY_QUERY`, `MEGA_GEOMETRY`, `OPACITY_MICROMAPS` | Ray queries, and the ray scene's cluster and micromap variants |
| `MESH_SHADERS` | Task and mesh shaders |
| `EXPOSURE_COMPUTE`, `TEXTURE_FEEDBACK`, `EARLY_FEEDBACK` | Compute metering, texture streaming's feedback and its early entry points |

Single passes add their own (`DEFERRED`, `MATERIAL_GRAPH`, `RR_GUIDES`, `ATMOSPHERE_SKY_VIEW`,
`WATER_REFRACTION`, `SOFTWARE_WIDE`, ...). What a shader sets for everything it imports — what
an `#define` before an `#include` used to do — is `SHADER_FEATURES` in `shader.rs`: `forward`
skins, the shadow passes take `NO_MIP_BIAS`, the terrain's shaders read the parameters as the
terrain binds them. These lists live in `src/shader/features.rs`, which the build reads to
compile every shader at every feature set the renderer can ask for: a new define a pass adds
goes there too (`PASS_FEATURES`), or that pass compiles its shader at run time.

## Hot reload

In development the renderer reads shaders from `ACKEE_SHADER_DIR` (the console variable
`r.shader_dir`; a debug build in a checkout uses `crates/ackee_render/src/shaders` without it),
and a file there wins over the built-in one of either extension. Editing a module reloads: a
compile is cached by shader, feature set and the text of every module it read, so only the
shaders that import what you changed are compiled again. A reload that fails keeps the previous
shaders and logs the error.

A headless run (`--screenshot`, `ackee perf`) reads `ACKEE_SHADER_DIR` too, when it is given, without
watching it: that is how to photograph or time a changed shader.

## Errors

Errors name the file and line where the mistake is, not a line of pasted-together text; for
example:

```text
forward.wesl:11: no module `common/missing.wesl` (no shader named `common/missing.wesl`)
lib/y.wesl:2: an import cycle: lib/x.wesl -> lib/y.wesl -> lib/x.wesl
common/lighting.wesl:1047:17: unexpected token `;`, expected an expression
```

Since each module's text reaches naga as written, naga's own errors map back too: a span in the
generated WGSL is a line of one module (`Compiled::locate`). `ShaderSources::check` builds a
shader and validates it with naga, reporting the mistake at its module's file, line and column;
a hot reload that wgpu refuses is checked the same way, so the log (and the editor's Problems
panel, which lists the log's errors) says where the mistake is, followed by wgpu's own message.
From the command line, `ackee shaders check` does it for every shader at every feature set the
renderer builds it with ([Command-line tool](reference/cli.md#ackee-shaders)).

## The shaders still on the preprocessor

`wesl` 0.6.0 does not read the mesh stages' `@builtin(triangle_indices)` or `binding_array`, so
eight files stay WGSL with the old preprocessor (`#include`, `#define`, `#ifdef`), each listed
with its reason in `LEGACY_SHADERS`: the four mesh shaders, `common/ray_scene` and the three
shaders that include it. They include the library's modules all the same — the preprocessor
pastes a `.wesl` module where its `.wgsl` used to be, imports first, its `@if`s decided by the
defines so far — so the library has one copy. A test fails if any other file uses the
preprocessor.

## Checking a change

`ackee shaders check`, or `cargo test -p ackee_render --test shaders`, compiles every shader
at every feature set the renderer asks for and validates it with naga, no GPU needed. `--test wesl` holds the WESL path
to its rules (imports, cycles, errors, hot reload), and with `ACKEE_WESL_REFERENCE` pointing at
another copy of `src/shaders` it compares every shader with it, build by build: the same text,
the same SPIR-V and HLSL, or the same declarations in another order; and on a GPU, the same
frames.
