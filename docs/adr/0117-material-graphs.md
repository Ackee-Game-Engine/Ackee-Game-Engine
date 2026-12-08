# ADR 0117: Material graphs fill a fixed surface interface

- **Status:** Accepted; its rule that virtual geometry's resolve shades with the templates' shaders superseded by [ADR 0122](0122-virtual-geometry-breadth.md)
- **Date:** 2026-10-27
- **Phase:** 74 ("Surface")
- **Amends:** [ADR 0039](0039-post-and-material-extensions.md)

## Context

Materials were fixed templates edited as fields (`MaterialTemplate`, `MaterialDesc`): maps
multiplied by factors, a normal map, parallax, a detail normal, and the glTF layers. The
comparison with Unreal 5.8 found this the largest content gap. Technical artists build dissolves,
panning layers, world-aligned blends and stylised looks as node graphs. *Reviewed against Bevy and
not planned* had already rejected user-written WGSL shaders. It named this design as the way
back: a surface-inputs function feeding the engine's own lighting.

Phase 72 had already split the template shading in two (72b). `material_surface` resolves a
template material at a fragment into a `MaterialSurface`, and `shade_lit` lights that in
forward while the G-buffer pass packs it in deferred. A graph needed one place to plug in, and
that was it.

## Decision

### A graph fills `SurfaceInputs`; the engine lights it
`ackee_material` compiles a material graph (`*.matgraph.ron`, `GraphKind::Material` on the shared
graph canvas) into WGSL. The output is one function, `graph_surface(c: GraphContext) ->
SurfaceInputs`, over a fixed struct:

- base colour, normal (tangent space), roughness, metallic and occlusion;
- emissive, opacity and opacity mask;
- subsurface colour, clear coat, clear coat roughness and anisotropy;
- a world-position offset bounded at 1 m. *(Update 2026-12-08: generated, but no draw path
  applies it yet, [ADR 0122](0122-virtual-geometry-breadth.md).)*

That struct is the surface interface. In the renderer, `material_surface` under
`MATERIAL_GRAPH` is an adapter. It builds the graph's context from the vertex stage's output,
calls the graph, and turns the result into the same `MaterialSurface` a template resolves to. A
normal leaves tangent space the way a template's normal map does. An unwired normal stays the
geometry's own, untouched. Roughness keeps the template's 0.04 floor. Because of this, forward
(`shade_lit`) and deferred (`surface_inputs`, which packs the G-buffer) light a graph exactly as
they light a template, and nothing in a graph is a lighting model. The struct of the same name
that 72b packed for the G-buffer was renamed `GBufferInputs`.

### What the uniform says still applies
A graph material is a material like any other. It uses the same bind group, puts its textures in
the template's ten slots, and appends its parameter block (32 vec4s, plus 8 global-parameter
slots) to the template's uniform. Lighting still reads some fields from that uniform:

- the occlusion strength;
- the emissive factor and strength;
- the index of refraction;
- the porosity and the alpha cutoff.

These multiply the graph's values the way they multiply a template's maps. The engine sets them
to one for an authored graph. A template converted to a graph keeps its own values. That is what
lets a template drawn through its graph render byte for byte as the template.

### The template's own recipe is a graph
`ackee_material::template` writes a template as a graph, node for node, in the order
`material_surface` computes it:

- base colour is map × factor × global parameter;
- metallic and roughness are factor × map;
- the normal map is unpacked and scaled, then the detail normal, after parallax.

The generated arithmetic is the template's: a scalar beside a vector stays a scalar, and a lerp is
`a + (b - a) * t`. The texture nodes call the template's own `material_map`, so the UV set,
texture transform and mip choice are the template's too.

`templates_drawn_as_their_graphs_render_byte_identically` draws six templates through their
graphs, covering every map, global parameters, parallax and the detail normal, and each
template kind (lit, unlit, masked and transparent). It renders forward on both tiers and deferred
on the Full tier, and all 18 images are byte-identical. Faces (skin, eyes and teeth) stay
templates, because they are shading models and per-material lighting models are not in this
phase. Layered (glTF-extension) materials also stay templates, because their maps use slots a
graph's textures use.

### One program, two readers
A graph is compiled to a `Program`: value instructions in run order, at most four floats wide.
Both the WGSL generator and the CPU evaluator read that program, so a node's meaning has one
description. Every node is tested on the GPU against the CPU at 48 sample points on both tiers
(`crates/ackee_material/tests/gpu.rs`). The stated tolerances are relative above one:

- arithmetic: 2e-4 (worst measured 9.5e-7);
- texture sampling: 8e-3 (worst 6.4e-3, an sRGB texture through the filtering hardware's 8-bit
  weights);
- a normal unpacked from a texture: 1.6e-2 (worst 1.5e-2).

Noise hashes integers, so it agrees to the bit apart from the final float conversions. A custom
WGSL node is compiled alone by naga and refused unless the module is exactly its one function, so
it sees its inputs and nothing else. The CPU runs a custom node through naga's IR with an
interpreter.

### Known when cooked, built when registered
Static switches pick their branch when the graph is compiled. Material functions and layers are
inlined. Only what an output reaches is kept.

The renderer never compiles a graph. It is handed the generated code for each tier
(`GraphShader`) and, at `register_material_graph`, builds every pipeline the graph draws with:

- the four forward pipelines and their two depth-reuse permutations;
- the pre-pass's three (static, skinned and posed);
- a masked graph's two shadow pipelines;
- the G-buffer's two, once the deferred pipeline exists.

These are built on the worker pool after the modules have been validated inside an error scope.
The engine registers a scene's graphs as it loads the scene. Instances of one graph with the same
switches share its pipelines, and per-entity values are parameter blocks, not pipelines. More
than `GRAPH_MATERIAL_BUDGET` (256) graphs logs a warning, and every registration logs the running
count and time. Drawing frames builds no pipeline (tested).

### Both tiers
Texture slots are given out as the Full tier's ten are, on both tiers, so a material binds the
same textures wherever it is drawn. On Downlevel, parallax and the detail normal pass through,
and their textures are bound but not sampled. The Downlevel tier refuses the following, each with
its reason:

- a graph that samples more than 7 textures (the material group's share of the 16 sampled
  textures a fragment stage has there; the frame group takes 9);
- a sampled texture in slot 8 or above;
- the nodes that need what only the Full tier has: Scene Color (the frame copy is bound only
  there), Depth Fade (no depth texture slot left), and Dynamic Irradiance (DDGI's probes, which
  compute passes update).

### Draw paths
A graph material's draws take the vertex path, as a swaying material's already do. The GPU-driven
meshlet and mesh-shader paths and virtual geometry's resolve shade with the templates' shaders.
Building graph variants of them is follow-up work. A morphing draw keeps its template's pipeline.
(Phase 86, ADR 0122: virtual geometry now draws a graph material through its graph — its
resolve, its pre-pass, and a masked graph's raster and cascade.)

## Consequences

- A graph is a surface, not a shader: it cannot change how light is computed.
- Template shaders are the text they were. Every graph addition sits under `MATERIAL_GRAPH`, so
  forward images are unchanged.
- The pre-pass's normal and roughness target and a masked graph's shadow run the graph. Their
  view direction is the normal (the pre-pass binds no camera), and a Fresnel in a mask reads it
  head on there.
- Ray Reconstruction's guide pre-pass uses the template pipelines for graph materials.

## Alternatives considered

- **User-written WGSL shaders.** Rejected again: they own the lighting, and every renderer change
  breaks them. The custom node keeps the escape hatch, but limited to the surface interface.
- **A pipeline per material instance.** Many more pipelines for values that belong in a uniform.
- **Compiling graphs in the renderer.** The renderer would then depend on the graph crate. It
  gets the WGSL instead, the same way it gets a cooked texture.
