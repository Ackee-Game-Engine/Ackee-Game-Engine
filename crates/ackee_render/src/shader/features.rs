//! The feature names the renderer builds shaders with, as data: read by [`super`] at run time and
//! by `build.rs`, which compiles the built-in WESL shaders for every feature set here when the
//! crate is built (see [`super::precompiled`]). Plain constants and one function, so the build
//! script can include this file as it is.

/// Features a WESL shader is always compiled with, in place of the `#define`s its WGSL had:
/// WESL has no defines, so what a shader sets for the modules it imports is set here.
pub const SHADER_FEATURES: &[(&str, &[&str])] = &[
    ("deferred_lighting.wgsl", &["MATERIAL_TABLE"]),
    ("deferred_surface.wgsl", &["MATERIAL_TABLE"]),
    ("foliage.wgsl", &["FOLIAGE"]),
    ("foliage_shadow.wgsl", &["NO_MIP_BIAS"]),
    ("forward.wgsl", &["SKINNING"]),
    ("impostor_bake.wgsl", &["NO_MIP_BIAS"]),
    ("meshlet_shadow.wgsl", &["NO_MIP_BIAS"]),
    (
        "motion.wgsl",
        &["SKINNING", "SKIN_PREVIOUS", "GRAPH_DEPTH_PASS"],
    ),
    ("probe_rays_traced.wgsl", &["PARAMETERS_STORAGE"]),
    ("ray_reflections.wgsl", &["PARAMETERS_STORAGE"]),
    ("ray_terrain.wgsl", &["PARAMETERS_TERRAIN"]),
    (
        "shadow.wgsl",
        &["SKINNING", "NO_MIP_BIAS", "GRAPH_DEPTH_PASS"],
    ),
    ("terrain.wgsl", &["PARAMETERS_TERRAIN"]),
    ("terrain_motion.wgsl", &["PARAMETERS_TERRAIN"]),
    ("terrain_shadow.wgsl", &["PARAMETERS_TERRAIN"]),
    (
        "trace_rays.wgsl",
        &["RAY_COUNT_CANDIDATES", "PARAMETERS_STORAGE"],
    ),
    ("vat_shadow.wgsl", &["NO_MIP_BIAS"]),
    ("voxel_terrain.wgsl", &["PARAMETERS_TERRAIN"]),
];

/// Every define the renderer sets from its capabilities (`shader_defines` in `renderer.rs`):
/// the tier, and the capability axes on top of it.
pub const CAPABILITY_FEATURES: &[&str] = &[
    "TIER_FULL",
    "TIER_DOWNLEVEL",
    "DEPTH_PACKED",
    "RAY_QUERY",
    "MEGA_GEOMETRY",
    "OPACITY_MICROMAPS",
    "MESH_SHADERS",
    "EXPOSURE_COMPUTE",
    "TEXTURE_FEEDBACK",
    "EARLY_FEEDBACK",
];

/// The defines the renderer adds to the capability ones for a pass of its own, by shader: the
/// atmosphere's four tables, the water's refraction, the wide software raster, the pre-pass's
/// Ray Reconstruction guides and object ids, and the forward and meshlet passes for the deferred
/// G-buffer and for plain materials on Apple's GPUs (`LEAN`), and a phone's fog. A graph material's builds (`MATERIAL_GRAPH`) are not here: they bring generated
/// files of their own and always compile at run time.
pub const PASS_FEATURES: &[(&str, &[&str])] = &[
    (
        "atmosphere.wgsl",
        &[
            "ATMOSPHERE_TRANSMITTANCE",
            "ATMOSPHERE_MULTISCATTER",
            "ATMOSPHERE_SKY_VIEW",
        ],
    ),
    ("fog.wgsl", &["FOG_COARSE"]),
    ("forward.wgsl", &["DEFERRED", "LEAN", "BARE"]),
    ("impostor.wgsl", &["CONSERVATIVE_DEPTH"]),
    ("impostor_motion.wgsl", &["CONSERVATIVE_DEPTH"]),
    ("meshlet_draw.wgsl", &["DEFERRED", "LEAN", "BARE"]),
    ("meshlet_mesh.wgsl", &["DEFERRED"]),
    ("meshlet_motion.wgsl", &["RR_GUIDES"]),
    ("motion.wgsl", &["RR_GUIDES", "OBJECT_IDS"]),
    ("virtual_software.wgsl", &["SOFTWARE_WIDE"]),
    ("water.wgsl", &["WATER_REFRACTION"]),
];

/// Whether the renderer can ask for a shader with these defines: one tier; ray queries, mesh
/// shaders, texture feedback and the Full tier's own passes only on the Full tier; Mega
/// Geometry and opacity micromaps only with ray queries; the early feedback entry points only
/// with texture feedback.
pub fn can_ask_for(features: &[&str]) -> bool {
    let has = |f: &str| features.contains(&f);
    if has("TIER_FULL") == has("TIER_DOWNLEVEL") {
        return false;
    }
    const FULL_ONLY: &[&str] = &[
        "RAY_QUERY",
        "MESH_SHADERS",
        "TEXTURE_FEEDBACK",
        "EARLY_FEEDBACK",
        "CONSERVATIVE_DEPTH",
        "DEFERRED",
        "SOFTWARE_WIDE",
        "RR_GUIDES",
    ];
    if !has("TIER_FULL") && FULL_ONLY.iter().any(|f| has(f)) {
        return false;
    }
    if (has("MEGA_GEOMETRY") || has("OPACITY_MICROMAPS")) && !has("RAY_QUERY") {
        return false;
    }
    if has("BARE") && (!has("LEAN") || has("RAY_QUERY")) {
        return false;
    }
    // The lean forward shading is Metal's, which has neither of the two, nor is it the G-buffer's.
    if has("LEAN") && (has("DEFERRED") || has("MEGA_GEOMETRY") || has("OPACITY_MICROMAPS")) {
        return false;
    }
    !(has("EARLY_FEEDBACK") && !has("TEXTURE_FEEDBACK"))
}

/// Every define list the renderer can ask the shader `name` for (before [`SHADER_FEATURES`]):
/// the subsets of [`CAPABILITY_FEATURES`] and the shader's [`PASS_FEATURES`] that
/// [`can_ask_for`] allows, each in the order of those lists.
pub fn requests(name: &str) -> Vec<Vec<&'static str>> {
    let mut axes: Vec<&'static str> = CAPABILITY_FEATURES.to_vec();
    if let Some((_, extra)) = PASS_FEATURES.iter().find(|(n, _)| *n == name) {
        axes.extend_from_slice(extra);
    }
    let mut out = Vec::new();
    for bits in 0u32..(1 << axes.len()) {
        let set: Vec<&'static str> = axes
            .iter()
            .enumerate()
            .filter(|(i, _)| bits & (1 << i) != 0)
            .map(|(_, f)| *f)
            .collect();
        if can_ask_for(&set) {
            out.push(set);
        }
    }
    out
}
