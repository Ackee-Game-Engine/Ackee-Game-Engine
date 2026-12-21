//! Shader sources: the shaders built into the engine, loading them from disk for hot reload,
//! and the two ways they become WGSL.
//!
//! **WESL** (Phase 92, [`modules`]): a shader `name.wgsl` is built from `name.wesl` when the
//! sources have one. Modules import each other by path (`import package::common::depth::...`)
//! and choose code with `@if`, on the same feature names the preprocessor's defines used. What a
//! compile produced is cached by shader, feature set and the text of every module it read (see
//! [`ShaderSources::compile`]). The built-in sources are compiled when the crate is built, for
//! every feature set the renderer can ask for ([`precompiled`], `build.rs`), so only a shader
//! directory, a build with files of its own (a graph material) or a feature set outside those
//! runs `wesl` at run time.
//!
//! **The preprocessor**, for the shaders that have not moved. Directives sit on their own lines:
//! - `#include "path.wgsl"`: pastes another file, relative to the shader directory. Each
//!   file is included once per shader; including a file from itself is an error.
//! - `#define NAME`, `#ifdef NAME`, `#ifndef NAME`, `#else`, `#endif`: conditional code.
//!   The renderer defines `TIER_FULL` or `TIER_DOWNLEVEL`, `DEPTH_PACKED` on GPUs without
//!   renderable 32-bit float textures, and `RAY_QUERY` where the GPU can trace acceleration
//!   structures (see [`crate::RenderCaps`]).
//!
//! WGSL wants every `enable` directive at the top of the module, before any declaration, but
//! the shader that needs one is usually an included library (`common/ray_scene.wgsl` asks for
//! `enable wgpu_ray_query;`). So `enable` lines are **hoisted**: wherever a kept line says
//! `enable ...;`, it is lifted out of the expansion and written once, in order, at the top of
//! the result. A file can therefore ask for what it needs where it is read.

pub mod features;
pub mod modules;
pub mod precompiled;

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

pub use features::SHADER_FEATURES;
pub use modules::Compiled;

/// The shaders compiled into the engine, by file name.
pub const BUILTIN_SHADERS: &[(&str, &str)] = &[
    // WESL modules (Phase 92): the shaders and the library they import.
    ("ao.wesl", include_str!("shaders/ao.wesl")),
    ("atmosphere.wesl", include_str!("shaders/atmosphere.wesl")),
    (
        "camera_effects.wesl",
        include_str!("shaders/camera_effects.wesl"),
    ),
    ("cloth_sim.wesl", include_str!("shaders/cloth_sim.wesl")),
    ("cloud_debug.wesl", include_str!("shaders/cloud_debug.wesl")),
    ("cloud_noise.wesl", include_str!("shaders/cloud_noise.wesl")),
    (
        "cloud_shadow.wesl",
        include_str!("shaders/cloud_shadow.wesl"),
    ),
    ("clouds.wesl", include_str!("shaders/clouds.wesl")),
    (
        "clustered/bounds.wesl",
        include_str!("shaders/clustered/bounds.wesl"),
    ),
    (
        "clustered/common.wesl",
        include_str!("shaders/clustered/common.wesl"),
    ),
    (
        "clustered/cull.wesl",
        include_str!("shaders/clustered/cull.wesl"),
    ),
    (
        "common/appearance.wesl",
        include_str!("shaders/common/appearance.wesl"),
    ),
    (
        "common/clouds.wesl",
        include_str!("shaders/common/clouds.wesl"),
    ),
    (
        "common/depth.wesl",
        include_str!("shaders/common/depth.wesl"),
    ),
    (
        "common/foliage.wesl",
        include_str!("shaders/common/foliage.wesl"),
    ),
    (
        "common/forward_shading.wesl",
        include_str!("shaders/common/forward_shading.wesl"),
    ),
    (
        "common/frame.wesl",
        include_str!("shaders/common/frame.wesl"),
    ),
    (
        "common/gbuffer.wesl",
        include_str!("shaders/common/gbuffer.wesl"),
    ),
    ("common/hair.wesl", include_str!("shaders/common/hair.wesl")),
    (
        "common/impostor.wesl",
        include_str!("shaders/common/impostor.wesl"),
    ),
    (
        "common/impostor_draw.wesl",
        include_str!("shaders/common/impostor_draw.wesl"),
    ),
    (
        "common/lighting.wesl",
        include_str!("shaders/common/lighting.wesl"),
    ),
    (
        "common/material.wesl",
        include_str!("shaders/common/material.wesl"),
    ),
    (
        "common/material_graph_prelude.wesl",
        include_str!("shaders/common/material_graph_prelude.wesl"),
    ),
    (
        "common/meshlet.wesl",
        include_str!("shaders/common/meshlet.wesl"),
    ),
    (
        "common/object.wesl",
        include_str!("shaders/common/object.wesl"),
    ),
    (
        "common/octahedral.wesl",
        include_str!("shaders/common/octahedral.wesl"),
    ),
    (
        "common/parameters.wesl",
        include_str!("shaders/common/parameters.wesl"),
    ),
    (
        "common/particle_look.wesl",
        include_str!("shaders/common/particle_look.wesl"),
    ),
    (
        "common/thermal.wesl",
        include_str!("shaders/common/thermal.wesl"),
    ),
    (
        "common/precipitation.wesl",
        include_str!("shaders/common/precipitation.wesl"),
    ),
    (
        "common/probes.wesl",
        include_str!("shaders/common/probes.wesl"),
    ),
    (
        "common/ribbon.wesl",
        include_str!("shaders/common/ribbon.wesl"),
    ),
    (
        "common/rr_specular_albedo.wesl",
        include_str!("shaders/common/rr_specular_albedo.wesl"),
    ),
    (
        "common/surface_state.wesl",
        include_str!("shaders/common/surface_state.wesl"),
    ),
    (
        "common/terrain.wesl",
        include_str!("shaders/common/terrain.wesl"),
    ),
    ("common/vat.wesl", include_str!("shaders/common/vat.wesl")),
    (
        "common/virtual_geometry.wesl",
        include_str!("shaders/common/virtual_geometry.wesl"),
    ),
    (
        "common/virtual_raster.wesl",
        include_str!("shaders/common/virtual_raster.wesl"),
    ),
    (
        "common/voxel.wesl",
        include_str!("shaders/common/voxel.wesl"),
    ),
    (
        "common/wind_volume.wesl",
        include_str!("shaders/common/wind_volume.wesl"),
    ),
    (
        "contact_shadows.wesl",
        include_str!("shaders/contact_shadows.wesl"),
    ),
    ("debug_lines.wesl", include_str!("shaders/debug_lines.wesl")),
    (
        "deferred_lighting.wesl",
        include_str!("shaders/deferred_lighting.wesl"),
    ),
    (
        "deferred_normals.wesl",
        include_str!("shaders/deferred_normals.wesl"),
    ),
    (
        "deferred_surface.wesl",
        include_str!("shaders/deferred_surface.wesl"),
    ),
    ("exposure.wesl", include_str!("shaders/exposure.wesl")),
    ("flares.wesl", include_str!("shaders/flares.wesl")),
    ("fog.wesl", include_str!("shaders/fog.wesl")),
    ("foliage.wesl", include_str!("shaders/foliage.wesl")),
    (
        "foliage_cull.wesl",
        include_str!("shaders/foliage_cull.wesl"),
    ),
    (
        "foliage_motion.wesl",
        include_str!("shaders/foliage_motion.wesl"),
    ),
    (
        "foliage_shadow.wesl",
        include_str!("shaders/foliage_shadow.wesl"),
    ),
    ("forward.wesl", include_str!("shaders/forward.wesl")),
    (
        "frame_generation_present.wesl",
        include_str!("shaders/frame_generation_present.wesl"),
    ),
    ("hair.wesl", include_str!("shaders/hair.wesl")),
    ("hair_expand.wesl", include_str!("shaders/hair_expand.wesl")),
    (
        "hair_resolve.wesl",
        include_str!("shaders/hair_resolve.wesl"),
    ),
    ("hair_sim.wesl", include_str!("shaders/hair_sim.wesl")),
    ("hzb.wesl", include_str!("shaders/hzb.wesl")),
    ("impostor.wesl", include_str!("shaders/impostor.wesl")),
    (
        "impostor_bake.wesl",
        include_str!("shaders/impostor_bake.wesl"),
    ),
    (
        "impostor_mip.wesl",
        include_str!("shaders/impostor_mip.wesl"),
    ),
    (
        "impostor_motion.wesl",
        include_str!("shaders/impostor_motion.wesl"),
    ),
    (
        "impostor_shadow.wesl",
        include_str!("shaders/impostor_shadow.wesl"),
    ),
    (
        "lit_particles.wesl",
        include_str!("shaders/lit_particles.wesl"),
    ),
    (
        "meshlet_cull.wesl",
        include_str!("shaders/meshlet_cull.wesl"),
    ),
    (
        "meshlet_draw.wesl",
        include_str!("shaders/meshlet_draw.wesl"),
    ),
    ("highlight.wesl", include_str!("shaders/highlight.wesl")),
    ("motion.wesl", include_str!("shaders/motion.wesl")),
    ("outline.wesl", include_str!("shaders/outline.wesl")),
    ("overlay.wesl", include_str!("shaders/overlay.wesl")),
    ("particles.wesl", include_str!("shaders/particles.wesl")),
    ("post.wesl", include_str!("shaders/post.wesl")),
    (
        "precipitation.wesl",
        include_str!("shaders/precipitation.wesl"),
    ),
    (
        "precipitation_debug.wesl",
        include_str!("shaders/precipitation_debug.wesl"),
    ),
    (
        "precipitation_sim.wesl",
        include_str!("shaders/precipitation_sim.wesl"),
    ),
    ("probe_blend.wesl", include_str!("shaders/probe_blend.wesl")),
    (
        "probe_classify.wesl",
        include_str!("shaders/probe_classify.wesl"),
    ),
    ("probe_debug.wesl", include_str!("shaders/probe_debug.wesl")),
    ("probe_rays.wesl", include_str!("shaders/probe_rays.wesl")),
    ("ray_denoise.wesl", include_str!("shaders/ray_denoise.wesl")),
    (
        "ray_reconstruction.wesl",
        include_str!("shaders/ray_reconstruction.wesl"),
    ),
    ("ray_terrain.wesl", include_str!("shaders/ray_terrain.wesl")),
    (
        "reflection_probe.wesl",
        include_str!("shaders/reflection_probe.wesl"),
    ),
    ("scope.wesl", include_str!("shaders/scope.wesl")),
    ("shadow.wesl", include_str!("shaders/shadow.wesl")),
    ("skin.wesl", include_str!("shaders/skin.wesl")),
    ("sky.wesl", include_str!("shaders/sky.wesl")),
    ("sky_compose.wesl", include_str!("shaders/sky_compose.wesl")),
    ("sky_events.wesl", include_str!("shaders/sky_events.wesl")),
    ("smoke.wesl", include_str!("shaders/smoke.wesl")),
    ("ssr.wesl", include_str!("shaders/ssr.wesl")),
    ("subsurface.wesl", include_str!("shaders/subsurface.wesl")),
    ("taa.wesl", include_str!("shaders/taa.wesl")),
    ("terrain.wesl", include_str!("shaders/terrain.wesl")),
    (
        "terrain_motion.wesl",
        include_str!("shaders/terrain_motion.wesl"),
    ),
    (
        "terrain_shadow.wesl",
        include_str!("shaders/terrain_shadow.wesl"),
    ),
    ("ui.wesl", include_str!("shaders/ui.wesl")),
    (
        "upscale_inputs.wesl",
        include_str!("shaders/upscale_inputs.wesl"),
    ),
    ("vat.wesl", include_str!("shaders/vat.wesl")),
    ("vat_motion.wesl", include_str!("shaders/vat_motion.wesl")),
    ("vat_shadow.wesl", include_str!("shaders/vat_shadow.wesl")),
    (
        "virtual_cull.wesl",
        include_str!("shaders/virtual_cull.wesl"),
    ),
    (
        "virtual_raster.wesl",
        include_str!("shaders/virtual_raster.wesl"),
    ),
    (
        "virtual_software.wesl",
        include_str!("shaders/virtual_software.wesl"),
    ),
    ("voxel_debug.wesl", include_str!("shaders/voxel_debug.wesl")),
    (
        "voxel_inject.wesl",
        include_str!("shaders/voxel_inject.wesl"),
    ),
    (
        "voxel_resolve.wesl",
        include_str!("shaders/voxel_resolve.wesl"),
    ),
    ("voxel_scene.wesl", include_str!("shaders/voxel_scene.wesl")),
    (
        "voxel_terrain.wesl",
        include_str!("shaders/voxel_terrain.wesl"),
    ),
    ("water.wesl", include_str!("shaders/water.wesl")),
    ("water_fft.wesl", include_str!("shaders/water_fft.wesl")),
    // Still on the preprocessor, with the reason in `LEGACY_SHADERS`.
    (
        "common/ray_scene.wgsl",
        include_str!("shaders/common/ray_scene.wgsl"),
    ),
    (
        "meshlet_mesh.wgsl",
        include_str!("shaders/meshlet_mesh.wgsl"),
    ),
    (
        "meshlet_motion.wgsl",
        include_str!("shaders/meshlet_motion.wgsl"),
    ),
    (
        "meshlet_shadow.wgsl",
        include_str!("shaders/meshlet_shadow.wgsl"),
    ),
    (
        "probe_rays_traced.wgsl",
        include_str!("shaders/probe_rays_traced.wgsl"),
    ),
    (
        "ray_reflections.wgsl",
        include_str!("shaders/ray_reflections.wgsl"),
    ),
    ("trace_rays.wgsl", include_str!("shaders/trace_rays.wgsl")),
    (
        "virtual_mesh.wgsl",
        include_str!("shaders/virtual_mesh.wgsl"),
    ),
];

/// The shaders still on the preprocessor (Phase 92b), each with the reason: `wesl` 0.6.0's
/// parser does not read something in them. Its Naga extensions (`naga-ext`) would read the mesh
/// stages and `binding_array`, but they refuse `@early_depth_test(force)`, which the forward
/// shading's early entry points need, so they stay off. These shaders include the library's
/// WESL modules through the preprocessor (see [`modules::bridge`]); no other file may use it.
pub const LEGACY_SHADERS: &[(&str, &str)] = &[
    (
        "meshlet_mesh.wgsl",
        "a task and mesh shader: `@builtin(triangle_indices)` and the mesh stages",
    ),
    (
        "meshlet_motion.wgsl",
        "its mesh path's `@builtin(triangle_indices)` (the file holds the vertex path too)",
    ),
    (
        "meshlet_shadow.wgsl",
        "its mesh path's `@builtin(triangle_indices)` (the file holds the vertex path too)",
    ),
    (
        "virtual_mesh.wgsl",
        "a mesh shader: `@builtin(triangle_indices)` and the mesh stages",
    ),
    (
        "common/ray_scene.wgsl",
        "`binding_array`, a word the parser reserves (the ray scene's bindless textures)",
    ),
    (
        "probe_rays_traced.wgsl",
        "includes `common/ray_scene.wgsl`, which a module cannot import",
    ),
    (
        "ray_reflections.wgsl",
        "includes `common/ray_scene.wgsl`, which a module cannot import",
    ),
    (
        "trace_rays.wgsl",
        "includes `common/ray_scene.wgsl`, which a module cannot import",
    ),
];

/// Every shader the renderer can build, by the name it builds it with (`forward.wgsl`, built
/// from `forward.wesl`): the built-in files that are not library modules.
pub fn shader_names() -> Vec<String> {
    let mut names: Vec<String> = BUILTIN_SHADERS
        .iter()
        .map(|(name, _)| *name)
        .filter(|name| !name.starts_with("common/") && !name.starts_with("clustered/common."))
        .map(|name| match name.strip_suffix(".wesl") {
            Some(stem) => format!("{stem}.wgsl"),
            None => name.to_owned(),
        })
        .collect();
    names.sort();
    names.dedup();
    names
}

/// The feature sets the renderer builds its shaders with, by capability: the tiers, packed
/// depth, the lean forward shading, and ray queries, mesh shaders and Ray Reconstruction's
/// guides on the Full tier. What
/// [`checked_feature_sets`] (and so `ackee shaders check`) compiles each shader at.
pub const FEATURE_SETS: &[&[&str]] = &[
    &["TIER_FULL"],
    &["TIER_FULL", "MESH_SHADERS"],
    &["TIER_FULL", "DEPTH_PACKED"],
    &["TIER_FULL", "RAY_QUERY"],
    &["TIER_FULL", "RAY_QUERY", "MEGA_GEOMETRY"],
    &["TIER_FULL", "RAY_QUERY", "OPACITY_MICROMAPS"],
    &["TIER_FULL", "RR_GUIDES"],
    &["TIER_FULL", "TEXTURE_FEEDBACK", "EARLY_FEEDBACK"],
    &["TIER_FULL", "CONSERVATIVE_DEPTH"],
    &["TIER_FULL", "LEAN"],
    &["TIER_FULL", "LEAN", "BARE"],
    &["TIER_FULL", "FOG_COARSE"],
    &["TIER_DOWNLEVEL"],
    &["TIER_DOWNLEVEL", "LEAN"],
    &["TIER_DOWNLEVEL", "DEPTH_PACKED"],
];

/// The sets of [`FEATURE_SETS`] the renderer builds the shader `name` with: a ray-query shader
/// only where there are ray queries, a mesh shader only with mesh shaders, the GPU-driven and
/// compute-only passes only on the Full tier.
pub fn checked_feature_sets(name: &str) -> Vec<&'static [&'static str]> {
    const RAY_QUERY: &[&str] = &[
        "ray_reflections.wgsl",
        "ray_denoise.wgsl",
        "ray_terrain.wgsl",
        "probe_rays_traced.wgsl",
        "trace_rays.wgsl",
    ];
    const MESH: &[&str] = &["meshlet_mesh.wgsl", "virtual_mesh.wgsl"];
    const FULL: &[&str] = &[
        "meshlet_cull.wgsl",
        "meshlet_draw.wgsl",
        "meshlet_motion.wgsl",
        "meshlet_shadow.wgsl",
        "hzb.wgsl",
        "hair_expand.wgsl",
        "hair_sim.wgsl",
        "cloth_sim.wgsl",
        "deferred_surface.wgsl",
        "deferred_lighting.wgsl",
        "deferred_normals.wgsl",
        "virtual_cull.wgsl",
        "virtual_raster.wgsl",
        "virtual_software.wgsl",
    ];
    FEATURE_SETS
        .iter()
        .copied()
        .filter(|set| {
            let has = |f: &str| set.contains(&f);
            (!RAY_QUERY.contains(&name) || has("RAY_QUERY"))
                && (!MESH.contains(&name) || has("MESH_SHADERS"))
                && (!(FULL.contains(&name) || MESH.contains(&name)) || has("TIER_FULL"))
        })
        .collect()
}

/// A shader error, with the file, line and (where known, else 0) column it happened at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShaderError {
    pub file: String,
    pub line: usize,
    pub column: usize,
    pub message: String,
}

impl fmt::Display for ShaderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.column {
            0 => write!(f, "{}:{}: {}", self.file, self.line, self.message),
            column => write!(f, "{}:{}:{column}: {}", self.file, self.line, self.message),
        }
    }
}

impl std::error::Error for ShaderError {}

/// Where shader files come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShaderSources {
    /// [`BUILTIN_SHADERS`].
    Builtin,
    /// A directory with the same layout (for editing shaders while the game runs). Files it
    /// lacks fall back to the built-in ones.
    Directory(PathBuf),
}

impl ShaderSources {
    /// The shader directory to hot reload from in development: `ACKEE_SHADER_DIR`, else this
    /// crate's `src/shaders` when it exists (a source checkout). `None` for release builds
    /// without the variable.
    pub fn development_dir() -> Option<PathBuf> {
        if let Some(dir) = ackee_core::cvar::text_given("r.shader_dir") {
            return Some(PathBuf::from(dir));
        }
        let checkout = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/shaders");
        (cfg!(debug_assertions) && checkout.is_dir()).then_some(checkout)
    }

    pub fn load(&self, name: &str) -> Result<String, String> {
        if let Self::Directory(dir) = self {
            let path = dir.join(name);
            if path.is_file() {
                return std::fs::read_to_string(&path)
                    .map_err(|e| format!("cannot read `{}`: {e}", path.display()));
            }
        }
        BUILTIN_SHADERS
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, text)| (*text).to_owned())
            .ok_or_else(|| format!("no shader named `{name}`"))
    }

    /// Whether a file of this name is in these sources.
    pub fn has(&self, name: &str) -> bool {
        if let Self::Directory(dir) = self
            && dir.join(name).is_file()
        {
            return true;
        }
        BUILTIN_SHADERS.iter().any(|(n, _)| *n == name)
    }

    /// The WESL module the shader `name` is built from, if it is built from one: `name.wesl`
    /// beside `name.wgsl`. A directory's file wins over a built-in one of either kind, so an
    /// edit in `ACKEE_SHADER_DIR` is what gets built.
    pub fn wesl_module(&self, name: &str) -> Option<String> {
        if name.ends_with(".wesl") {
            return Some(name.to_owned());
        }
        let wesl = modules::wesl_name(name)?;
        if let Self::Directory(dir) = self {
            if dir.join(&wesl).is_file() {
                return Some(wesl);
            }
            if dir.join(name).is_file() {
                return None;
            }
        }
        BUILTIN_SHADERS
            .iter()
            .any(|(n, _)| *n == wesl)
            .then_some(wesl)
    }

    /// Builds the shader `name` with `defines`: from its WESL module if it has one, else
    /// through the preprocessor.
    pub fn build(&self, name: &str, defines: &[&str]) -> Result<String, ShaderError> {
        self.build_with(name, defines, &[])
    }

    /// Builds the shader `name` with `defines` and files that exist only for this build, by
    /// name: a graph material's generated code (`generated/material_graph.wgsl`, Phase 74),
    /// which the shaders that draw it include under `MATERIAL_GRAPH`.
    pub fn build_with(
        &self,
        name: &str,
        defines: &[&str],
        files: &[(&str, &str)],
    ) -> Result<String, ShaderError> {
        if self.wesl_module(name).is_some() {
            return self
                .compile(name, defines, files)
                .map(|compiled| compiled.wgsl.clone());
        }
        preprocess(
            name,
            &|file| match files.iter().find(|(n, _)| *n == file) {
                Some((_, text)) => Ok((*text).to_owned()),
                None => self.load(file),
            },
            defines,
        )
    }

    /// Compiles the WESL shader `name` (`name.wgsl` built from `name.wesl`, or a `.wesl` name)
    /// with `defines` as features, every other feature off.
    ///
    /// The result is cached by these sources, the shader, the feature set and the build's own
    /// `files`, and is kept for as long as every module it read still reads the same: a module
    /// edited in a shader directory rebuilds the shaders that import it, and only those. The
    /// built-in sources without files of the build's own come from [`precompiled`] when the build
    /// compiled that shader and feature set, which is every one the renderer asks for.
    pub fn compile(
        &self,
        name: &str,
        defines: &[&str],
        files: &[(&str, &str)],
    ) -> Result<Arc<Compiled>, ShaderError> {
        let module = self.wesl_module(name).ok_or_else(|| ShaderError {
            file: name.to_owned(),
            line: 0,
            column: 0,
            message: "no WESL module for this shader".into(),
        })?;
        let mut features: Vec<&str> = defines.to_vec();
        if let Some((_, extra)) = SHADER_FEATURES.iter().find(|(n, _)| *n == name) {
            features.extend_from_slice(extra);
        }
        features.sort_unstable();
        features.dedup();
        if files.is_empty() {
            WESL_BUILDS.with(|builds| {
                let build = (
                    name.to_owned(),
                    defines.iter().map(|d| (*d).to_owned()).collect(),
                );
                let mut builds = builds.borrow_mut();
                if !builds.contains(&build) {
                    builds.push(build);
                }
            });
        }
        // The build's own files, under their WESL names (`generated/material_graph.wesl`).
        let files: Vec<(String, &str)> = files
            .iter()
            .map(|(n, text)| {
                (
                    modules::wesl_name(n).unwrap_or_else(|| (*n).to_owned()),
                    *text,
                )
            })
            .collect();
        let load = |file: &str| -> Result<String, String> {
            match files.iter().find(|(n, _)| n == file) {
                Some((_, text)) => Ok((*text).to_owned()),
                None => self.load(file),
            }
        };
        let key = CacheKey {
            sources: match self {
                Self::Builtin => None,
                Self::Directory(dir) => Some(dir.clone()),
            },
            module: module.clone(),
            features: features.iter().map(|f| (*f).to_owned()).collect(),
            files: modules::text_hash(&format!("{files:?}")),
        };
        let cached = WESL_CACHE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
            .cloned();
        if let Some(compiled) = cached {
            // Built-in text never changes; a directory's is read again and compared.
            let current = matches!(self, Self::Builtin)
                || compiled.files.iter().all(|(file, hash)| {
                    load(file).is_ok_and(|text| modules::text_hash(&normalized(&text)) == *hash)
                });
            if current {
                return Ok(compiled);
            }
        }
        // The built-in sources were compiled when the crate was built, for every feature set
        // the renderer can ask for; anything else (a shader directory, a build with files of
        // its own, a feature set outside those) compiles here.
        let builtin = matches!(self, Self::Builtin) && files.is_empty();
        let compiled = match builtin
            .then(|| precompiled::find(&module, &features))
            .flatten()
        {
            Some(compiled) => Arc::new(compiled),
            None => {
                WESL_COMPILES.with(|count| count.set(count.get() + 1));
                Arc::new(modules::compile(&module, &load, &features)?)
            }
        };
        WESL_CACHE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, compiled.clone());
        Ok(compiled)
    }
}

impl ShaderSources {
    /// Builds the shader `name` and validates it with naga, as wgpu will (every capability
    /// allowed: which ones a device has is the renderer's to check). A mistake is reported in the
    /// file that holds it: naga's spans point into the generated WGSL, which for a WESL shader
    /// maps back line for line to its modules; a shader still on the preprocessor is reported at
    /// the line of its preprocessed text.
    pub fn check(
        &self,
        name: &str,
        defines: &[&str],
        files: &[(&str, &str)],
    ) -> Result<(), ShaderError> {
        let compiled = match self.wesl_module(name) {
            Some(_) => Some(self.compile(name, defines, files)?),
            None => None,
        };
        let wgsl = match &compiled {
            Some(compiled) => compiled.wgsl.clone(),
            None => self.build_with(name, defines, files)?,
        };
        let at = |offset: Option<usize>, message: String| -> ShaderError {
            let offset = offset.unwrap_or(0);
            if let Some(compiled) = &compiled
                && let Some((file, line, column)) = compiled.locate(offset)
            {
                return ShaderError {
                    file: file.to_owned(),
                    line,
                    column,
                    message,
                };
            }
            let before = &wgsl[..offset.min(wgsl.len())];
            ShaderError {
                file: format!("{name} (preprocessed)"),
                line: before.matches('\n').count() + 1,
                column: offset - before.rfind('\n').map_or(0, |i| i + 1) + 1,
                message,
            }
        };
        let module = naga::front::wgsl::parse_str(&wgsl).map_err(|e| {
            let offset = e
                .labels()
                .find_map(|(span, _)| span.to_range())
                .map(|r| r.start);
            let labels: Vec<&str> = e
                .labels()
                .map(|(_, label)| label)
                .filter(|l| !l.is_empty())
                .collect();
            let message = match labels.is_empty() {
                true => e.message().to_owned(),
                false => format!("{} ({})", e.message(), labels.join("; ")),
            };
            at(offset, message)
        })?;
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .map_err(|e| {
            let offset = e
                .spans()
                .find_map(|(span, _)| span.to_range())
                .map(|r| r.start);
            let labels: Vec<&str> = e
                .spans()
                .map(|(_, label)| label.as_str())
                .filter(|l| !l.is_empty())
                .collect();
            let mut message = e.as_inner().to_string();
            let mut source = std::error::Error::source(e.as_inner());
            while let Some(inner) = source {
                message.push_str(": ");
                message.push_str(&inner.to_string());
                source = inner.source();
            }
            if !labels.is_empty() {
                message.push_str(&format!(" ({})", labels.join("; ")));
            }
            at(offset, message)
        })?;
        Ok(())
    }
}

/// The WESL shaders this thread built since the last call, by name and feature set: what a
/// reload that wgpu refused is checked over, to report its mistake where it is.
pub fn take_builds() -> Vec<(String, Vec<String>)> {
    WESL_BUILDS.with(|builds| std::mem::take(&mut *builds.borrow_mut()))
}

/// A file's text as compiles read it (CRLF as LF).
fn normalized(text: &str) -> std::borrow::Cow<'_, str> {
    if text.contains('\r') {
        text.replace("\r\n", "\n").into()
    } else {
        text.into()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CacheKey {
    sources: Option<PathBuf>,
    module: String,
    features: Vec<String>,
    files: u64,
}

/// Compiled WESL shaders (see [`ShaderSources::compile`]).
static WESL_CACHE: LazyLock<Mutex<HashMap<CacheKey, Arc<Compiled>>>> =
    LazyLock::new(Default::default);

thread_local! {
    static WESL_COMPILES: Cell<u64> = const { Cell::new(0) };
    static WESL_BUILDS: std::cell::RefCell<Vec<(String, Vec<String>)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// How many WESL compiles this thread has run (rather than taken from the cache or from the
/// shaders compiled when the crate was built).
pub fn wesl_compiles() -> u64 {
    WESL_COMPILES.with(Cell::get)
}

/// Expands includes and conditionals in the shader `name`, loading files with `load`.
pub fn preprocess(
    name: &str,
    load: &dyn Fn(&str) -> Result<String, String>,
    defines: &[&str],
) -> Result<String, ShaderError> {
    let mut state = State {
        load,
        defines: defines.iter().map(|d| (*d).to_owned()).collect(),
        included: HashSet::new(),
        stack: Vec::new(),
        enables: Vec::new(),
        out: String::new(),
    };
    state.file(name, None)?;
    if state.enables.is_empty() {
        return Ok(state.out);
    }
    let mut out = String::new();
    for directive in &state.enables {
        out.push_str(directive);
        out.push('\n');
    }
    out.push_str(&state.out);
    Ok(out)
}

/// Whether a line is a WGSL `enable` directive (`enable a, b;`, possibly with a comment after).
fn is_enable(line: &str) -> bool {
    line.strip_prefix("enable")
        .is_some_and(|rest| rest.starts_with(char::is_whitespace) && rest.contains(';'))
}

struct State<'a> {
    load: &'a dyn Fn(&str) -> Result<String, String>,
    defines: HashSet<String>,
    included: HashSet<String>,
    stack: Vec<String>,
    /// `enable ...;` lines in the order they were first met, hoisted to the top.
    enables: Vec<String>,
    out: String,
}

/// One open `#ifdef`: whether its current branch is active, and whether `#else` was seen.
struct Branch {
    active: bool,
    parent_active: bool,
    seen_else: bool,
    line: usize,
}

impl State<'_> {
    fn file(&mut self, name: &str, from: Option<(&str, usize)>) -> Result<(), ShaderError> {
        let error = |file: &str, line: usize, message: String| ShaderError {
            file: file.to_owned(),
            line,
            column: 0,
            message,
        };
        if self.stack.iter().any(|f| f == name) {
            let (file, line) = from.unwrap_or((name, 0));
            return Err(error(file, line, format!("`{name}` includes itself")));
        }
        if !self.included.insert(name.to_owned()) {
            return Ok(());
        }
        let text = match (self.load)(name) {
            Ok(text) => text,
            Err(message) => {
                // A library that has moved to WESL is pasted from its module (see `bridge`).
                if let Some(wesl) = modules::wesl_name(name)
                    && let Ok(text) = (self.load)(&wesl)
                {
                    return self.module(name, &wesl, &text);
                }
                let (file, line) = from.unwrap_or((name, 0));
                return Err(error(file, line, message));
            }
        };
        self.stack.push(name.to_owned());
        let mut branches: Vec<Branch> = Vec::new();
        for (index, line) in text.lines().enumerate() {
            let number = index + 1;
            let active = branches.last().is_none_or(|b| b.active);
            let trimmed = line.trim();
            let Some(directive) = trimmed.strip_prefix('#') else {
                if active {
                    // WGSL only accepts `enable` before any declaration, so it goes to the
                    // top of the finished module rather than where the file asked for it.
                    if is_enable(trimmed) {
                        let directive = trimmed.to_owned();
                        if !self.enables.contains(&directive) {
                            self.enables.push(directive);
                        }
                        continue;
                    }
                    self.out.push_str(line);
                    self.out.push('\n');
                }
                continue;
            };
            let (keyword, argument) = match directive.split_once(char::is_whitespace) {
                Some((k, a)) => (k, a.trim()),
                None => (directive, ""),
            };
            let name_argument = || {
                if argument.is_empty() || argument.contains(char::is_whitespace) {
                    Err(error(name, number, format!("`#{keyword}` needs one name")))
                } else {
                    Ok(argument.to_owned())
                }
            };
            match keyword {
                "ifdef" | "ifndef" => {
                    let defined = self.defines.contains(&name_argument()?);
                    branches.push(Branch {
                        active: active && (defined == (keyword == "ifdef")),
                        parent_active: active,
                        seen_else: false,
                        line: number,
                    });
                }
                "else" => {
                    let branch = branches
                        .last_mut()
                        .ok_or_else(|| error(name, number, "`#else` without `#ifdef`".into()))?;
                    if branch.seen_else {
                        return Err(error(name, number, "a second `#else`".into()));
                    }
                    branch.seen_else = true;
                    branch.active = branch.parent_active && !branch.active;
                }
                "endif" => {
                    branches
                        .pop()
                        .ok_or_else(|| error(name, number, "`#endif` without `#ifdef`".into()))?;
                }
                _ if !active => {}
                "define" => {
                    self.defines.insert(name_argument()?);
                }
                "include" => {
                    let path = argument
                        .strip_prefix('"')
                        .and_then(|a| a.strip_suffix('"'))
                        .filter(|p| !p.is_empty())
                        .ok_or_else(|| {
                            error(name, number, "expected `#include \"file.wgsl\"`".into())
                        })?;
                    self.file(path, Some((name, number)))?;
                }
                other => {
                    return Err(error(name, number, format!("unknown directive `#{other}`")));
                }
            }
        }
        if let Some(open) = branches.last() {
            return Err(error(name, open.line, "`#ifdef` without `#endif`".into()));
        }
        self.stack.pop();
        Ok(())
    }
}

impl State<'_> {
    /// Pastes the WESL module `wesl` (the twin of `name`) for a shader still on the
    /// preprocessor: the files it imports first, as includes, then its text with the defines so
    /// far as its features.
    fn module(&mut self, name: &str, wesl: &str, text: &str) -> Result<(), ShaderError> {
        let error = |line: usize, message: String| ShaderError {
            file: wesl.to_owned(),
            line,
            column: 0,
            message,
        };
        let bridged = modules::bridge(text, &|feature| self.defines.contains(feature), &|file| {
            (self.load)(file).is_ok()
        })
        .map_err(|(line, message)| error(line, message))?;
        self.stack.push(name.to_owned());
        for import in &bridged.imports {
            let line = text
                .lines()
                .position(|l| {
                    l.contains("import")
                        && l.contains(&import.trim_end_matches(".wgsl").replace('/', "::"))
                })
                .map_or(0, |i| i + 1);
            self.file(import, Some((wesl, line)))?;
        }
        for directive in bridged.directives {
            if !self.enables.contains(&directive) {
                self.enables.push(directive);
            }
        }
        for (line, _) in bridged.lines {
            self.out.push_str(&line);
            self.out.push('\n');
        }
        self.stack.pop();
        Ok(())
    }
}

/// The options of a compute stage that writes all of its workgroup memory before it reads any of
/// it, and so needs none of it zeroed first. On Metal the zeroes are written by one thread of the
/// group while the others wait: the fog's resolve took an M2 50 ms with them and under 1 ms
/// without (docs/perf.md, *Fog on Apple's GPUs*).
pub(crate) fn unzeroed_workgroup_memory() -> wgpu::PipelineCompilationOptions<'static> {
    wgpu::PipelineCompilationOptions {
        zero_initialize_workgroup_memory: false,
        ..Default::default()
    }
}

/// How every mesh stage is compiled: without zeroing its workgroup memory first.
///
/// wgpu zeroes a workgroup's memory before the entry point runs unless told not to, and naga's
/// HLSL does it with the first lane alone (`if (local_invocation_index == 0) out = (T)0;`): a
/// mesh shader's outputs live in workgroup memory until the end, so that is one lane storing
/// every vertex and triangle slot, serially, in every workgroup. On D3D12 it made virtual
/// geometry's mesh raster slower than the vertex shader it replaces (Phase 28g,
/// `docs/perf.md`). Nothing is lost by skipping it: the engine's mesh shaders write every output
/// below the counts they set, and the copy to the real outputs reads nothing else.
pub(crate) fn mesh_stage_options<'a>() -> wgpu::PipelineCompilationOptions<'a> {
    wgpu::PipelineCompilationOptions {
        zero_initialize_workgroup_memory: false,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The soft shadows' taps are written out in `common/lighting.wesl`: each table is the disk its
    /// comment says it is.
    #[test]
    fn the_shadow_taps_are_the_disk_they_are_said_to_be() {
        let text = include_str!("shaders/common/lighting.wesl");
        for (name, count) in [
            ("BLOCKER_DISK", 16),
            ("PENUMBRA_DISK", 24),
            ("NARROW_DISK", 8),
        ] {
            let start = format!("const {name} = array<vec2<f32>, {count}>(");
            let body = text.split_once(&start).expect(name).1;
            let body = body.split_once(");").expect(name).0;
            let points: Vec<[f32; 2]> = body
                .split("vec2<f32>(")
                .skip(1)
                .map(|point| {
                    let point = point.split_once(')').expect(name).0;
                    let (x, y) = point.split_once(", ").expect(name);
                    [x.parse().expect(name), y.parse().expect(name)]
                })
                .collect();
            assert_eq!(points.len(), count, "{name}");
            for (i, [x, y]) in points.into_iter().enumerate() {
                let angle = i as f32 * 2.3999632;
                let radius = ((i as f32 + 0.5) / count as f32).sqrt();
                let off = (x - angle.cos() * radius).hypot(y - angle.sin() * radius);
                assert!(off < 1e-5, "{name} {i}: {off} off");
            }
        }
    }

    fn files(name: &str) -> Result<String, String> {
        Ok(match name {
            "main.wgsl" => "#include \"lib.wgsl\"\n#include \"lib.wgsl\"\nfn main() {}\n#ifdef FAST\nfast\n#else\nslow\n#ifndef QUIET\nloud\n#endif\n#endif\n",
            "lib.wgsl" => "#define FROM_LIB\nfn lib() {}\n#ifdef FROM_LIB\nlib_defined\n#endif\n",
            "loop.wgsl" => "#include \"loop2.wgsl\"\n",
            "loop2.wgsl" => "#include \"loop.wgsl\"\n",
            "open.wgsl" => "#ifdef A\n",
            "bad.wgsl" => "x\n#pragma once\n",
            "missing.wgsl" => "\n#include \"nope.wgsl\"\n",
            "traced.wgsl" => "#include \"ray.wgsl\"\nfn main() {}\n#include \"ray2.wgsl\"\n",
            "ray.wgsl" => "fn a() {}\nenable wgpu_ray_query;\nfn b() {}\n",
            "ray2.wgsl" => {
                "enable wgpu_ray_query;\nenable dual_source_blending;\n#ifdef NEVER\nenable f16;\n#endif\n"
            }
            _ => return Err(format!("no shader named `{name}`")),
        }
        .to_owned())
    }

    #[test]
    fn includes_and_conditionals_expand() {
        assert_eq!(
            preprocess("main.wgsl", &files, &[]).unwrap(),
            "fn lib() {}\nlib_defined\nfn main() {}\nslow\nloud\n"
        );
        assert_eq!(
            preprocess("main.wgsl", &files, &["FAST", "QUIET"]).unwrap(),
            "fn lib() {}\nlib_defined\nfn main() {}\nfast\n"
        );
        assert_eq!(
            preprocess("main.wgsl", &files, &["QUIET"]).unwrap(),
            "fn lib() {}\nlib_defined\nfn main() {}\nslow\n"
        );
    }

    #[test]
    fn enable_directives_are_hoisted_and_deduplicated() {
        // WGSL wants them before any declaration; `fn a()` was written before the `enable`.
        assert_eq!(
            preprocess("traced.wgsl", &files, &[]).unwrap(),
            "enable wgpu_ray_query;
enable dual_source_blending;
fn a() {}
fn b() {}
fn main() {}
"
        );
        // A shader that asks for nothing keeps its text exactly as it was.
        assert!(
            !preprocess("main.wgsl", &files, &[])
                .unwrap()
                .contains("enable")
        );
    }

    #[test]
    fn errors_name_the_file_and_line() {
        let err = |name| preprocess(name, &files, &[]).unwrap_err().to_string();
        assert_eq!(
            err("loop.wgsl"),
            "loop2.wgsl:1: `loop.wgsl` includes itself"
        );
        assert_eq!(err("open.wgsl"), "open.wgsl:1: `#ifdef` without `#endif`");
        assert_eq!(err("bad.wgsl"), "bad.wgsl:2: unknown directive `#pragma`");
        assert_eq!(
            err("missing.wgsl"),
            "missing.wgsl:2: no shader named `nope.wgsl`"
        );
    }

    #[test]
    fn builtin_shaders_expand_for_both_tiers() {
        // The deferred pipeline's passes are the Full tier's alone (ADR 0069). The preprocessor
        // wrote them out for the Downlevel tier anyway, as a module naga would refuse; a WESL
        // compile refuses them itself, at the import of what the tier does not declare.
        const FULL_ONLY: &[&str] = &[
            "deferred_lighting.wgsl",
            "deferred_normals.wgsl",
            "deferred_surface.wgsl",
        ];
        for name in shader_names() {
            for tier in ["TIER_FULL", "TIER_DOWNLEVEL"] {
                let built = ShaderSources::Builtin.build(&name, &[tier]);
                if tier == "TIER_DOWNLEVEL" && FULL_ONLY.contains(&name.as_str()) {
                    continue;
                }
                let text = built.unwrap_or_else(|e| panic!("{name} {tier}: {e}"));
                assert!(
                    !text.contains("#include") && !text.contains("import "),
                    "{name}"
                );
            }
        }
    }

    /// The preprocessor serves only the shaders that could not move (92d): any other `.wgsl`
    /// file is a shader that should be WESL.
    #[test]
    fn only_the_listed_shaders_use_the_preprocessor() {
        for (name, text) in BUILTIN_SHADERS {
            if name.ends_with(".wgsl") {
                assert!(
                    LEGACY_SHADERS.iter().any(|(n, _)| n == name),
                    "{name} is WGSL but not in LEGACY_SHADERS"
                );
            } else {
                assert!(
                    !text.lines().any(|l| l.trim_start().starts_with("#include")
                        || l.trim_start().starts_with("#ifdef")),
                    "{name} uses the preprocessor"
                );
            }
        }
        for (name, _) in LEGACY_SHADERS {
            assert!(BUILTIN_SHADERS.iter().any(|(n, _)| n == name), "{name}");
        }
    }

    /// A library module is pasted into a shader on the preprocessor with its imports first, its
    /// `@if`s decided by the defines so far, and its `enable`s hoisted.
    #[test]
    fn the_preprocessor_pastes_a_wesl_module_with_what_it_imports() {
        let files = |name: &str| -> Result<String, String> {
            Ok(match name {
                "main.wgsl" => "#define LATE\n#include \"lib/b.wgsl\"\nfn main() {}\n",
                "lib/a.wesl" => "fn a() {}\n",
                "lib/b.wesl" => {
                    "import package::lib::a::a;\n@if(RAY) enable wgpu_ray_query;\n@if(LATE)\nfn b() { a(); }\n@else\nfn b() {}\n"
                }
                _ => return Err(format!("no shader named `{name}`")),
            }
            .to_owned())
        };
        assert_eq!(
            preprocess("main.wgsl", &files, &["RAY"]).unwrap(),
            "enable wgpu_ray_query;\nfn a() {}\nfn b() { a(); }\nfn main() {}\n"
        );
        assert_eq!(
            preprocess("main.wgsl", &files, &[]).unwrap(),
            "fn a() {}\nfn b() { a(); }\nfn main() {}\n"
        );
    }

    #[test]
    fn a_directory_overrides_builtin_files() {
        let dir = std::env::temp_dir().join(format!("ackee-shaders-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("common")).unwrap();
        std::fs::write(
            dir.join("shadow.wgsl"),
            "#include \"common/object.wgsl\"\nfn edited() {}\n",
        )
        .unwrap();
        let sources = ShaderSources::Directory(dir.clone());
        let text = sources.build("shadow.wgsl", &[]).unwrap();
        assert!(text.contains("struct Object") && text.ends_with("fn edited() {}\n"));
        assert_eq!(
            sources.load("ui.wesl").unwrap(),
            include_str!("shaders/ui.wesl")
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
