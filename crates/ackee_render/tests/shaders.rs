//! Every built-in shader, preprocessed for every capability it can be built with and compiled
//! by the same front end wgpu uses.
//!
//! The renderer's other tests need a GPU, and the ones that have one only reach the shaders a
//! frame happens to use: a pipeline nobody drew is a pipeline nobody compiled. A WGSL mistake
//! in, say, the shadow variant of the meshlet path would then survive the whole suite and show
//! up the first time someone turned shadows on. This test compiles all of them, on any machine,
//! in a fraction of a second.

use ackee_render::shader::{BUILTIN_SHADERS, ShaderSources};

/// The define sets the renderer builds shaders with. `RAY_QUERY` and the meshlet shaders are
/// capability axes on top of Full, so a shader that uses either is checked with it on.
const DEFINE_SETS: &[&[&str]] = &[
    &["TIER_FULL"],
    &["TIER_FULL", "MESH_SHADERS"],
    &["TIER_FULL", "DEPTH_PACKED"],
    &["TIER_FULL", "RAY_QUERY"],
    // The pre-pass's permutation for DLSS Ray Reconstruction's guides.
    &["TIER_FULL", "RR_GUIDES"],
    &["TIER_DOWNLEVEL"],
    &["TIER_DOWNLEVEL", "DEPTH_PACKED"],
];

/// Shaders that only exist on a device with ray queries: they ask for `enable wgpu_ray_query;`,
/// which the renderer never builds without the capability.
const NEEDS_RAY_QUERY: &[&str] = &[
    "ray_reflections.wgsl",
    "ray_denoise.wgsl",
    "ray_skin.wgsl",
    "ray_terrain.wgsl",
    "probe_rays_traced.wgsl",
];

/// Shaders the renderer only builds on a device that drives itself, which is the Full tier.
const NEEDS_FULL: &[&str] = &[
    "meshlet_cull.wgsl",
    "meshlet_draw.wgsl",
    "meshlet_motion.wgsl",
    "meshlet_shadow.wgsl",
    "hzb.wgsl",
    // Hair's own compute passes: the Downlevel tier draws cards and steps nothing.
    "hair_expand.wgsl",
    "hair_sim.wgsl",
    // Cloth solves in one workgroup a garment, which a tier with no compute pass has none of.
    "cloth_sim.wgsl",
];

/// Shaders the renderer only builds where the adapter has task and mesh shaders: they ask for
/// `enable wgpu_mesh_shader;`, which a device without the feature refuses to compile.
const NEEDS_MESH_SHADERS: &[&str] = &["meshlet_mesh.wgsl"];

fn compiles(source: &str) -> Result<naga::Module, String> {
    let module = naga::front::wgsl::parse_str(source).map_err(|e| e.emit_to_string(source))?;
    let mut validator = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        // What the renderer's own devices offer. The validator refuses a shader that uses a
        // capability not listed here, which is the point: a shader that needs one has to be
        // built only where the renderer has checked for it.
        naga::valid::Capabilities::all(),
    );
    validator
        .validate(&module)
        .map_err(|e| e.emit_to_string(source))?;
    Ok(module)
}

#[test]
fn every_built_in_shader_compiles_for_every_tier_it_is_built_for() {
    let sources = ShaderSources::Builtin;
    let mut checked = 0;
    for (name, _) in BUILTIN_SHADERS {
        // Included libraries are compiled through the shaders that include them; on their own
        // they name bindings and structs the includer declares.
        if name.starts_with("common/") || name.starts_with("clustered/common") {
            continue;
        }
        for defines in DEFINE_SETS {
            let full = defines.contains(&"TIER_FULL");
            if NEEDS_RAY_QUERY.contains(name) && !defines.contains(&"RAY_QUERY") {
                continue;
            }
            if (NEEDS_FULL.contains(name) || NEEDS_MESH_SHADERS.contains(name)) && !full {
                continue;
            }
            if NEEDS_MESH_SHADERS.contains(name) && !defines.contains(&"MESH_SHADERS") {
                continue;
            }
            let source = sources
                .build(name, defines)
                .unwrap_or_else(|e| panic!("{name} does not preprocess for {defines:?}: {e}"));
            if let Err(error) = compiles(&source) {
                panic!("{name} does not compile for {defines:?}:\n{error}");
            }
            checked += 1;
        }
    }
    assert!(checked > 40, "only {checked} shader builds were checked");
}

/// The GPU-driven path's entry points, by the names the renderer asks for them by. A typo in
/// one is a pipeline that fails to create at run time, on the machines that have the feature.
#[test]
fn the_meshlet_shaders_have_the_entry_points_the_renderer_asks_for() {
    let sources = ShaderSources::Builtin;
    let defines = &["TIER_FULL", "MESH_SHADERS"];
    let entries = |name: &str| {
        let source = sources.build(name, defines).expect("preprocesses");
        let module = compiles(&source).unwrap_or_else(|e| panic!("{name}:\n{e}"));
        module
            .entry_points
            .iter()
            .map(|entry| entry.name.clone())
            .collect::<Vec<_>>()
    };
    let cull = entries("meshlet_cull.wgsl");
    for wanted in [
        "cs_instance_cull",
        "cs_meshlet_cull",
        "cs_meshlet_deferred",
        "cs_meshlet_compact",
    ] {
        assert!(cull.contains(&wanted.to_string()), "{wanted} in {cull:?}");
    }
    let mesh = entries("meshlet_mesh.wgsl");
    for wanted in ["ms_meshlet", "fs_main", "fs_unlit", "fs_masked"] {
        assert!(mesh.contains(&wanted.to_string()), "{wanted} in {mesh:?}");
    }
    let motion = entries("meshlet_motion.wgsl");
    for wanted in [
        "vs_meshlet_motion",
        "ms_meshlet_motion",
        "fs_meshlet_motion",
        "fs_meshlet_motion_masked",
    ] {
        assert!(
            motion.contains(&wanted.to_string()),
            "{wanted} in {motion:?}"
        );
    }
    let shadow = entries("meshlet_shadow.wgsl");
    for wanted in [
        "vs_meshlet_shadow",
        "ms_meshlet_shadow",
        "fs_meshlet_shadow_masked",
    ] {
        assert!(
            shadow.contains(&wanted.to_string()),
            "{wanted} in {shadow:?}"
        );
    }
    let draw = entries("meshlet_draw.wgsl");
    // The vertex stage is the meshlet path's own; the fragment stages are the forward
    // shader's, which is the whole point of emitting the same `VertexOut`.
    for wanted in ["vs_meshlet", "fs_main", "fs_unlit", "fs_masked"] {
        assert!(draw.contains(&wanted.to_string()), "{wanted} in {draw:?}");
    }
}
