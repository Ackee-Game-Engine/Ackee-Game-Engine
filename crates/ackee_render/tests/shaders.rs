//! Every built-in shader, preprocessed for every capability it can be built with and compiled
//! by the same front end wgpu uses.
//!
//! The renderer's other tests need a GPU, and the ones that have one only reach the shaders a
//! frame happens to use: a pipeline nobody drew is a pipeline nobody compiled. A WGSL mistake
//! in, say, the shadow variant of the meshlet path would then survive the whole suite and show
//! up the first time someone turned shadows on. This test compiles all of them, on any machine,
//! in a fraction of a second.

use ackee_render::shader::{ShaderSources, shader_names};

/// The define sets the renderer builds shaders with. `RAY_QUERY` and the meshlet shaders are
/// capability axes on top of Full, so a shader that uses either is checked with it on.
const DEFINE_SETS: &[&[&str]] = &[
    &["TIER_FULL"],
    &["TIER_FULL", "MESH_SHADERS"],
    &["TIER_FULL", "DEPTH_PACKED"],
    &["TIER_FULL", "RAY_QUERY"],
    // RTX Mega Geometry's cluster hit lookup in the ray scene, on top of ray queries.
    &["TIER_FULL", "RAY_QUERY", "MEGA_GEOMETRY"],
    // A device made with opacity micromaps (Phase 28h), whose ray-query shaders are modules of
    // their own.
    &["TIER_FULL", "RAY_QUERY", "OPACITY_MICROMAPS"],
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
    "trace_rays.wgsl",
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
    // The deferred pipeline's compute passes (ADR 0069): the Full tier's alone.
    "deferred_surface.wgsl",
    "deferred_lighting.wgsl",
    "deferred_normals.wgsl",
];

/// Shaders the renderer only builds where the adapter has task and mesh shaders: they ask for
/// `enable wgpu_mesh_shader;`, which a device without the feature refuses to compile.
const NEEDS_MESH_SHADERS: &[&str] = &["meshlet_mesh.wgsl", "virtual_mesh.wgsl"];

fn compiles(source: &str) -> Result<naga::Module, String> {
    validated(source).map(|(module, _)| module)
}

fn validated(source: &str) -> Result<(naga::Module, naga::valid::ModuleInfo), String> {
    let module = naga::front::wgsl::parse_str(source).map_err(|e| e.emit_to_string(source))?;
    let mut validator = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        // What the renderer's own devices offer. The validator refuses a shader that uses a
        // capability not listed here, which is the point: a shader that needs one has to be
        // built only where the renderer has checked for it.
        naga::valid::Capabilities::all(),
    );
    let info = validator
        .validate(&module)
        .map_err(|e| e.emit_to_string(source))?;
    Ok((module, info))
}

#[test]
fn every_built_in_shader_compiles_for_every_tier_it_is_built_for() {
    let sources = ShaderSources::Builtin;
    let mut checked = 0;
    for owned in shader_names() {
        let name = &owned.as_str();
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

/// The deferred pipeline's shaders (ADR 0069): the forward and meshlet shaders with their
/// G-buffer entry points (`DEFERRED`), and the surface and lighting passes, validated for every
/// Full-tier capability they are built with -- validated rather than only parsed, because what
/// would go wrong is a compute entry point reaching a function only a fragment stage may call.
#[test]
fn the_deferred_pipelines_shaders_validate() {
    let sources = ShaderSources::Builtin;
    let mut checked = 0;
    for defines in DEFINE_SETS.iter().filter(|d| d.contains(&"TIER_FULL")) {
        let mut with = defines.to_vec();
        with.push("DEFERRED");
        let mut names = vec![
            "forward.wgsl",
            "meshlet_draw.wgsl",
            "deferred_surface.wgsl",
            "deferred_lighting.wgsl",
            "deferred_normals.wgsl",
        ];
        if defines.contains(&"MESH_SHADERS") {
            names.push("meshlet_mesh.wgsl");
        }
        for name in names {
            let source = sources
                .build(name, &with)
                .unwrap_or_else(|e| panic!("{name} does not preprocess for {with:?}: {e}"));
            let (module, _) = validated(&source).unwrap_or_else(|error| {
                panic!(
                    "{name} does not validate for {with:?}:
{error}"
                )
            });
            if name == "forward.wgsl" || name.starts_with("meshlet") {
                for entry in ["fs_gbuffer", "fs_gbuffer_masked", "fs_gbuffer_unlit"] {
                    assert!(
                        module.entry_points.iter().any(|e| e.name == entry),
                        "{name} has no {entry}"
                    );
                }
            }
            checked += 1;
        }
    }
    assert!(checked >= 20, "only {checked} builds were checked");
    // And the forward pipelines never see it: without `DEFERRED` there is no G-buffer entry.
    let forward = sources
        .build("forward.wgsl", &["TIER_FULL"])
        .expect("preprocesses");
    assert!(!forward.contains("fs_gbuffer"));
}

/// Every shader that traces is a different SPIR-V module on a device made with opacity
/// micromaps than on one made without them.
///
/// NVIDIA's Vulkan driver keeps compiled pipelines on disk, one cache per executable, and keys
/// them without the device's extensions: a ray-query pipeline it compiled on a device made
/// without `VK_EXT_opacity_micromap` it handed, from that cache, to a device made with it, where
/// the traversal read all but a few micro-triangles as unknown (driver 617.14, RTX 4070). The
/// micromap tests then failed or passed by which test process had compiled the shader first.
/// `OPACITY_MICROMAPS` (`common/ray_scene.wgsl`) keeps the two apart, which holds only while the
/// modules differ -- a change that made them the same again would bring it back, so this checks
/// the words the driver is given rather than the text.
#[test]
fn a_device_with_micromaps_never_shares_a_ray_query_module_with_one_without() {
    use naga::back::spv;

    let sources = ShaderSources::Builtin;
    let spirv = |name: &str, defines: &[&str]| -> Vec<u32> {
        let source = sources
            .build(name, defines)
            .unwrap_or_else(|e| panic!("{name} does not preprocess for {defines:?}: {e}"));
        let (module, info) = validated(&source).unwrap_or_else(|e| panic!("{name}:\n{e}"));
        // Ray queries are SPIR-V 1.4, which wgpu's Vulkan back end writes them in.
        let options = spv::Options {
            lang_version: (1, 4),
            ..Default::default()
        };
        spv::write_vec(&module, &info, &options, None)
            .unwrap_or_else(|e| panic!("{name} for {defines:?}: no SPIR-V: {e}"))
    };
    let without = ["TIER_FULL", "RAY_QUERY"];
    let with = ["TIER_FULL", "RAY_QUERY", "OPACITY_MICROMAPS"];
    let mut checked = Vec::new();
    for owned in shader_names() {
        let name = &owned.as_str();
        if name.starts_with("common/") || name.starts_with("clustered/common") {
            continue;
        }
        let traces = sources
            .build(name, &without)
            .is_ok_and(|source| source.contains("rayQueryInitialize"));
        if !traces {
            continue;
        }
        assert_ne!(
            spirv(name, &without),
            spirv(name, &with),
            "{name} is the same module with and without OPACITY_MICROMAPS, so a driver's \
             pipeline cache can hand one device's compiled pipeline to the other"
        );
        checked.push(owned.clone());
    }
    for wanted in [
        "trace_rays.wgsl",
        "ray_reflections.wgsl",
        "probe_rays_traced.wgsl",
    ] {
        assert!(
            checked.iter().any(|c| c == wanted),
            "{wanted} was checked: {checked:?}"
        );
    }
}

/// The names of a function signature's parameters, from the text between its parentheses:
/// `uint3 group : SV_GroupID` is `group`, and `out indices uint3 idx[124]` is `idx`.
fn parameter_names(list: &str) -> Vec<String> {
    let mut parameters = Vec::new();
    let mut depth = 0;
    let mut start = 0;
    for (i, c) in list.char_indices() {
        match c {
            '(' | '[' | '<' => depth += 1,
            ')' | ']' | '>' => depth -= 1,
            ',' if depth == 0 => {
                parameters.push(&list[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parameters.push(&list[start..]);
    parameters
        .into_iter()
        .filter_map(|parameter| {
            // Drop the semantic and any array size; the name is the last word left.
            let declaration = parameter.split(':').next()?.split('[').next()?;
            declaration.split_whitespace().last().map(str::to_string)
        })
        .collect()
}

/// Every function definition in HLSL that naga wrote, as `(signature line, parameter names)`.
///
/// naga writes a definition's signature on one line, with the opening brace either at its end
/// (the mesh shader's outer wrapper) or alone on the next line (everything else).
fn hlsl_definitions(hlsl: &str) -> Vec<(String, Vec<String>)> {
    let lines: Vec<&str> = hlsl.lines().collect();
    let mut definitions = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if line.starts_with([' ', '\t', '[', '#', '/']) || !line.contains('(') {
            continue;
        }
        let trimmed = line.trim_end();
        let opens_here = trimmed.ends_with('{');
        let opens_next = lines.get(i + 1).is_some_and(|next| next.trim() == "{");
        if !opens_here && !opens_next {
            continue;
        }
        let (Some(open), Some(close)) = (trimmed.find('('), trimmed.rfind(')')) else {
            continue;
        };
        definitions.push((
            trimmed.to_string(),
            parameter_names(&trimmed[open + 1..close]),
        ));
    }
    definitions
}

/// What naga hands DXC for every task and mesh shader declares each parameter once.
///
/// naga 30 writes a task or mesh entry point as a nested function and an outer wrapper around
/// it, and passes the wrapper `SV_GroupIndex` under the name of the entry point's own
/// `@builtin(local_invocation_index)` parameter *as well as* in that parameter's own place --
/// so an entry point that took one declared it twice, and DXC refused the whole shader
/// ("redefinition of 'lane'"). The meshlet shaders take `local_invocation_id` instead, which
/// naga has no second use for. FXC never sees these shaders (mesh shaders are Shader Model
/// 6.5), and no other test here compiles HLSL, so without this the first to hear of it would be
/// a D3D12 machine with DXC beside the player: the Vulkan suite cannot see it at all.
#[test]
fn the_hlsl_for_every_mesh_and_task_shader_declares_each_parameter_once() {
    use naga::back::hlsl;

    let sources = ShaderSources::Builtin;
    let defines = &["TIER_FULL", "MESH_SHADERS"];
    let mut checked = Vec::new();
    for owned in shader_names() {
        let name = &owned.as_str();
        if name.starts_with("common/") || name.starts_with("clustered/common") {
            continue;
        }
        if NEEDS_RAY_QUERY.contains(name) {
            continue;
        }
        let source = sources
            .build(name, defines)
            .unwrap_or_else(|e| panic!("{name} does not preprocess for {defines:?}: {e}"));
        let (module, info) = validated(&source).unwrap_or_else(|e| panic!("{name}:\n{e}"));
        for entry in &module.entry_points {
            if !matches!(
                entry.stage,
                naga::ShaderStage::Mesh | naga::ShaderStage::Task
            ) {
                continue;
            }
            // What wgpu's D3D12 back end asks of naga where DXC is present: mesh shaders
            // are Shader Model 6.5, and it writes one entry point at a time.
            let options = hlsl::Options {
                shader_model: hlsl::ShaderModel::V6_5,
                ..Default::default()
            };
            let pipeline = hlsl::PipelineOptions {
                entry_point: Some((entry.stage, entry.name.clone())),
            };
            let mut out = String::new();
            hlsl::Writer::new(&mut out, &options, &pipeline)
                .write(&module, &info, None)
                .unwrap_or_else(|e| panic!("{name} {}: no HLSL: {e}", entry.name));
            let definitions = hlsl_definitions(&out);
            assert!(
                definitions
                    .iter()
                    .any(|(line, _)| line.contains(&format!(" {}(", entry.name))),
                "{name}: found no definition of {} in:\n{out}",
                entry.name
            );
            for (line, parameters) in &definitions {
                let mut seen = std::collections::HashSet::new();
                for parameter in parameters {
                    assert!(
                        seen.insert(parameter),
                        "{name} {}: `{parameter}` is declared twice, which DXC refuses:\n\
                         {line}\n\nthe whole HLSL:\n{out}",
                        entry.name
                    );
                }
            }
            checked.push(format!("{name} {}", entry.name));
        }
    }
    for wanted in ["ms_meshlet", "ms_meshlet_motion", "ms_meshlet_shadow"] {
        assert!(
            checked.iter().any(|c| c.ends_with(&format!(" {wanted}"))),
            "{wanted} was checked: {checked:?}"
        );
    }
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
        "cs_compact_count",
        "cs_compact_scan",
        "cs_compact_write",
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
        "fs_meshlet_motion_faded",
        "fs_meshlet_motion_masked_faded",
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

/// The particle simulation writes the instances the billboard pipeline then reads as vertices
/// laid out as `ParticleInstance` is. WGSL lays a struct out by its own alignment rules, so a
/// field that lines up in Rust can land somewhere else in the shader: every field has to sit
/// where the Rust struct has it, and an instance has to be as long.
#[test]
fn the_particle_simulation_writes_instances_as_the_billboards_read_them() {
    use std::mem::{offset_of, size_of};

    use ackee_render::particles::ParticleInstance;
    let source = ShaderSources::Builtin
        .build("particles.wgsl", &["TIER_FULL"])
        .expect("preprocesses");
    let module = compiles(&source).unwrap_or_else(|e| panic!("particles.wgsl:\n{e}"));
    let (members, span) = module
        .types
        .iter()
        .find_map(|(_, ty)| match (&ty.name, &ty.inner) {
            (Some(name), naga::TypeInner::Struct { members, span }) if name == "Instance" => {
                Some((members, *span))
            }
            _ => None,
        })
        .expect("particles.wgsl declares Instance");
    let offsets: Vec<(String, u32)> = members
        .iter()
        .map(|m| (m.name.clone().unwrap_or_default(), m.offset))
        .collect();
    let rust = [
        ("center", offset_of!(ParticleInstance, center)),
        ("size", offset_of!(ParticleInstance, size)),
        ("color", offset_of!(ParticleInstance, color)),
        ("rotation", offset_of!(ParticleInstance, rotation)),
        ("frame", offset_of!(ParticleInstance, frame)),
        ("sheet", offset_of!(ParticleInstance, sheet)),
        ("soft", offset_of!(ParticleInstance, soft)),
        ("stretch", offset_of!(ParticleInstance, stretch)),
    ]
    .map(|(name, offset)| (name.to_string(), offset as u32));
    assert_eq!(offsets, rust, "each field where ParticleInstance has it");
    assert_eq!(
        span as usize,
        size_of::<ParticleInstance>(),
        "an instance's length"
    );
}
