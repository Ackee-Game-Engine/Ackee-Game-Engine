# ADR 0124: WESL is the engine's shader language, and the WGSL it compiles to is the contract

- **Status:** Accepted
- **Date:** 2026-11-01
- **Phase:** 92 ("Shader Modules")

## Context

The renderer's shaders were WGSL run through a preprocessor of the engine's own
(`crates/ackee_render/src/shader.rs`): `#include` pasted a file once per shader,
`#define`/`#ifdef`/`#ifndef`/`#else` chose lines on the renderer's capability names
(`TIER_FULL`, `DEPTH_PACKED`, `RAY_QUERY`, ...), and `enable` lines were hoisted to the top. It
worked, but every included file shared one namespace, naga's errors pointed at lines of the
pasted-together text, no editor understood the directives, and a game's shader had no safe way
to use the engine's library.

[WESL](https://wesl-lang.dev) extends WGSL with `import` of modules by path, visibility, and
`@if`/`@elif`/`@else` conditional translation on declarations, statements, members and
parameters. It has a specification and two implementations; the Rust one is the `wesl` crate
(`wesl-rs`, MIT OR Apache-2.0), 0.6.0 when the phase started.

The phase's rule: **the WGSL the GPU receives is the contract.** Every parity sample,
screenshot and report stays byte-identical on Vulkan, Direct3D 12 and GL while the shaders move.

## Decision

### WESL through `wesl`, written out by the engine
`wesl` 0.6.0 (without its experimental `naga-ext`, `generics`, `eval` and `package` features)
parses every module, resolves its imports, applies `@if` for the renderer's features (a feature
not set is off) and checks names and visibility. It runs through a `CompilerDriver` of the
engine's (`src/shader/modules.rs`) rather than `wesl::Compiler`, for three reasons:

- **Text, not a printer.** `wesl` prints the WGSL it produces from its syntax tree. That output
  is correct but formatted anew: comments gone, numbers rewritten, every span moved. The engine
  writes each module's own text instead, with its imports, its directives and what its features
  leave out taken away; a line a removal leaves blank goes, as a directive's line did. So a
  shader whose includes stood at the top of its files gives naga exactly the text it gave it
  before, and naga's spans point at real lines of real files. The `@if` removal is lexical (the
  engine's own scanner, a few hundred lines over WGSL's brackets), and `wesl`'s condcomp of the
  same features is what the imports are resolved against.
- **The include order.** Modules are written in the order `#include` pasted them: a module's
  imports before the module, depth first in the order of its `import` statements, each module
  once. An import cycle has no such order and is refused at the `import` that closes it.
- **Everything is kept.** `#include` kept every line, so nothing is stripped as unused, and a
  module imported for nothing (`import package::common::surface_state;`) is still loaded and
  written: its place in the output is why it is imported.

Names are not mangled. In the engine's package, modules are namespaces in source and one scope
in the output: two engine modules may not declare the same name (the compile names both files),
an import may not rename (`as`), and code may not name an item by its path; all three would reach
naga as written. Games' own modules (92e) are where mangling will matter, and are not built yet.

### Where modules come from, features, and the cache
`package::common::lighting` is `common/lighting.wesl`, served from wherever shaders come from:
the built-in table (`BUILTIN_SHADERS`) or, in development, `ACKEE_SHADER_DIR` (`r.shader_dir`),
where a file of either extension wins over a built-in one. A shader is still named as callers
always named it (`forward.wgsl`); it is built from `forward.wesl` when there is one, else
through the preprocessor. The renderer's defines become features of the same names. What a
shader's own `#define`s set for the files it included is `SHADER_FEATURES`, by shader.

A compile is cached by sources, shader, feature set and the build's own files (a graph
material's generated code), and kept while every module it read still reads the same: an edit in
the shader directory rebuilds the shaders that import that module, and only those.

### The built-in shaders are compiled when the engine is built (2026-11-07)
Compiling at run time put `wesl` on every start-up: 640 ms for the 86 shaders, against 53 ms
through the preprocessor. So `ackee_render`'s `build.rs` compiles the built-in WESL shaders
when the crate is built, with the run-time compiler itself (`src/shader/modules.rs`, included
by path), and the renderer reads what it wrote (`src/shader/precompiled.rs`).

- **Which feature sets.** A shader's WGSL depends only on the features named by the `@if`
  conditions of the modules it can reach (its imports followed whatever their conditions), so
  each shader is compiled once per distinct set of those among every define list the renderer
  can ask for. The lists are data in `src/shader/features.rs`: the capability defines
  (`CAPABILITY_FEATURES`), the passes' own (`PASS_FEATURES`: the atmosphere's tables, water
  refraction, the wide software raster, the guides and object ids, the deferred G-buffer), the
  rules between them (`can_ask_for`) and `SHADER_FEATURES`. Every combination is 11,512 lists
  over 79 shaders; seen through what each shader tests they are 248 compiles, which take 3.5 s
  in the build. Too many to compile without that reduction, few enough with it that the
  module-parse alternative (keeping `wesl`'s parse of each module across shaders, which its
  shared names make unsafe anyway) was not needed.
- **What is kept.** Each compile is taken apart into the module texts it wrote, each kept
  once however many compiles wrote it (159 texts, 2.36 MB), and per compile its hoisted
  directives, the files it read with their hashes, and its texts in order with their line
  numbers. Put back together it is the `Compiled` the run-time compiler returns: the same WGSL
  byte for byte, so naga reads the same module, and the same line map, so errors still land on
  the module's line.
- **When it is used.** Only for the built-in sources and only without a build's own files. A
  shader directory (`ACKEE_SHADER_DIR`, hot reload) and a graph material's builds compile at run
  time as before, as does a feature set outside the lists, which then also reports its error
  the way it always did.
- **What holds it.** `tests/wesl.rs` compares every precompiled build with the run-time
  compiler (all 248), checks that every one of the 11,512 lists is precompiled or does not
  compile at all, compares the built-in sources with the run-time compiler given every feature
  at each shader's checked feature sets (752 builds), and draws a lit scene on both tiers from
  the precompiled shaders and from the same files compiled at run time, byte for byte the
  same frame, with no `wesl` run for the former.

It costs the build `wesl` and its parser a second time, for the build script (cargo keeps
host and target builds apart when their features differ), and 3.5 s to run it; see
`docs/perf.md`. Start-up's shader text fell from 477 ms to 11.6 ms on the same machine.

### The preprocessor stays for eight files, and pastes modules for them
`wesl` 0.6.0 does not read the mesh stages' `@builtin(triangle_indices)` or the ray scene's
`binding_array` (a word its parser reserves). Its `naga-ext` feature reads both, but refuses
`@early_depth_test(force)`, which the forward shading's early entry points need, so it stays
off. `LEGACY_SHADERS` lists what therefore stays on the preprocessor: `meshlet_mesh`,
`meshlet_motion`, `meshlet_shadow` and `virtual_mesh` (mesh stages), `common/ray_scene`
(`binding_array`), and `probe_rays_traced`, `ray_reflections` and `trace_rays` (they include
the ray scene, which a module cannot import). A test fails if any other file uses the
preprocessor. Those files `#include` the library's modules: the preprocessor pastes a `.wesl`
module where its `.wgsl` used to be, its imports first and its `@if`s decided by the defines so
far, so the library has one copy.

### How the move was held to the contract
The shaders were converted by a script (one-off, not kept) that turned `#include` into imports
of what each file uses, in the include order, and `#ifdef` regions into `@if` on each item they
held. Four kinds of hand change came before it, each checked to leave the preprocessor's output
the same module:

- `#ifdef` branches that split a statement (two `if` headers sharing a body, two ways into one
  call) now hold the whole statement each (`ray_scene`, `shadow`, `motion`);
- `common/lighting.wgsl`'s frame bind group became `common/frame.wesl`, which the surface state
  imports: the surface state read the frame uniform and the lighting read the surface state;
- `common/probe_read.wgsl` was pasted into the lighting, the one file that included it, which it
  read from and which read it;
- `a * b ^ c * d` became `(a * b) ^ (c * d)`: WGSL takes unary expressions as `^`'s operands,
  naga reads the unparenthesised form as the parenthesised one, the WESL parser does not.

`tests/wesl.rs` compares every shader with a copy of the shaders from before the move
(`ACKEE_WESL_REFERENCE`), at every feature set the renderer can ask for its files to be built
with, a graph material's lit and masked code included: 689 builds. It classes each build:

| | Builds |
|---|---|
| The WGSL text naga reads is byte-identical | 18 |
| naga's SPIR-V and HLSL are byte-identical | 197 |
| The same declarations, each written the same, in another order | 464 |
| A feature set the renderer never builds the shader with, invalid both ways | 10 |

The third class is what an `#include` halfway down a file costs: the lighting pasted the clouds
after the frame bindings and the probes near its end, and imports come first. Every declaration
is the same; with the new items put back in the old order naga writes the same SPIR-V and HLSL.
Their frames were compared on the GPU: a forward scene with directional, point and spot lights
and lit, masked and transparent materials, drawn with the moved shaders and with the copy from
before, is byte-identical on Vulkan (Full and Downlevel), Direct3D 12 (Full and Downlevel) and
GL (Downlevel). Because the HLSL of a reordered shader is not the same text, the Direct3D 12
shader cache (28e, keyed by the HLSL) compiles those shaders once more after the move; a move
that changes no output recompiles nothing.

## Alternatives

- **Keep the preprocessor.** It works, and costs nothing to keep; but one namespace for the
  whole library, errors in pasted text and no editor support stay, and nothing a game writes
  could ever import the engine's code safely, which 92e and 92f need.
- **naga_oil** (Bevy's `#import`/`#ifdef` composer). It composes naga modules, so it is tied to
  naga's internals and versions, and its syntax has no specification and no other
  implementation.
- **Slang.** A C++ toolchain: it would break the cook's pure-Rust rule and the wasm check, for
  features (generics, interfaces) the engine does not need yet.
- **`wesl::Compiler` as it is.** Its printed output changes every shader's text and spans, so
  nothing could be compared byte for byte, and its stripping drops what `#include` kept.

## Consequences

- `wesl` and its 29 dependencies (all MIT and/or Apache-2.0) are in the build, pure Rust. They
  require Rust 1.97.1: the engine's 1.96 floor has to rise, or `wesl` be vendored with its two
  uses of `Vec::push_mut` replaced, before the MSRV job passes. *Update (2026-11-07):* the floor
  rose; the whole engine's minimum is 1.97.1.
- The library is modules: `common/` is imported by path, and a module says what it uses.
- Errors name the file and line that holds the mistake: a missing module or an import cycle at
  the `import` that names it, a syntax error at its line and column, a duplicate name at its
  declaration with the other file named.
- Building the shaders' text costs more: 640 ms for the 86 at start-up in the dev profile,
  against 53 ms through the preprocessor (`docs/perf.md`), since `wesl` parses each imported
  module again for every shader. Compiling the built-in shaders when the engine is built would
  remove it; a shader directory would still compile at run time, from the cache after the first.
  *Update (2026-11-07):* built (see above): the built-in shaders' text takes 11.6 ms at
  start-up; a shader directory still compiles at run time.
- The mesh shaders and the ray scene wait for a `wesl` that reads them; 92d (retiring the
  preprocessor) waits with them.
