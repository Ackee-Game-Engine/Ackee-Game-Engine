//! The Downlevel tier's binding budget, counted rather than estimated.
//!
//! A WebGL2-class device is promised sixteen sampled textures a fragment stage, and the forward
//! pass binds two groups against that one number. Go over it and the device cannot create the
//! forward pipeline at all -- not a darker frame or a missing effect, but a validation error
//! before anything is drawn.
//!
//! Phase 19 went over it: the material layout declared the height map, the detail normal and
//! the packed layer map on both tiers while its own comment said the first two were the Full
//! tier's, and a desktop GPU never noticed because the renderer raises the limit to whatever
//! the adapter offers. It took nineteen where it is allowed sixteen, and the only thing that
//! said so was Mesa's llvmpipe at the far end of CI.
//!
//! So this counts the entries directly. No GPU, no device, no tier detection -- just the lists
//! the renderer is about to declare, added up.

use ackee_render::testing::{
    FRAME_GROUP, MATERIAL_GROUP, MORPH_GROUP, sampled_textures, vertex_sampled_textures,
};

/// What a WebGPU downlevel device guarantees, and what WebGL2 actually gives.
const DOWNLEVEL_LIMIT: u32 = 16;

#[test]
fn the_downlevel_forward_pass_fits_in_sixteen_sampled_textures() {
    let frame = sampled_textures(FRAME_GROUP);
    let material = sampled_textures(MATERIAL_GROUP);
    let total = frame + material;
    assert!(
        total <= DOWNLEVEL_LIMIT,
        "the Downlevel forward pass declares {total} sampled textures ({frame} in the frame \
         group and {material} in the material group) and is promised {DOWNLEVEL_LIMIT}. A \
         device at the limit cannot create the forward pipeline at all. Something has to \
         become the Full tier's.",
    );
}

/// The budget is spent, and that is the point: this is not slack to be filled in quietly.
///
/// If a change frees one, say so here and in the tier's documentation rather than letting the
/// next feature take it without anyone deciding to.
///
/// Phase 21f freed one and spent it in the same commit, which is what that rule is for. The
/// Downlevel tier's cluster lists were two integer textures: one of offsets and counts, one of
/// light indices. A cluster's offset is its index times a fixed stride and needed no table at
/// all, and its count now rides in the high sixteen bits of the first slot of its run
/// (`common/lighting.wgsl`), so the two became one. The freed slot went to the surface state --
/// wetness, snow depth, tracks and the puddle mask -- which is why this tier draws the same wet
/// pavements, puddles and snow the Full one does. The totals are therefore unchanged.
#[test]
fn the_downlevel_budget_is_where_phase_19_left_it() {
    assert_eq!(
        (
            sampled_textures(FRAME_GROUP),
            sampled_textures(MATERIAL_GROUP)
        ),
        (9, 7),
        "the frame group holds the two shadow arrays, the environment cube, the BRDF table, \
         the light probes, the one cluster table, ambient occlusion, the sky-view table \
         and the surface state; the material group holds base colour, normal, \
         metallic-roughness, occlusion, emissive, clearcoat and sheen",
    );
}

/// The vertex stage has a budget of its own, and the blendshape path is the first thing to
/// spend any of it.
///
/// Sixteen again, promised per stage rather than shared between them, so the delta texture
/// costs the fragment stage nothing -- which matters, because the fragment stage has none to
/// give. It is worth counting all the same: `textureLoad` in a vertex shader is a thing a
/// WebGL2-class device may have only four of (`MAX_VERTEX_TEXTURE_IMAGE_UNITS` is guaranteed to
/// be at least sixteen in GLSL ES 3.0, but a vertex texture fetch was optional in the version
/// before it and the habit of assuming zero dies hard).
#[test]
fn the_vertex_stage_spends_one_texture_on_blendshapes_and_the_fragment_stage_none() {
    assert_eq!(
        vertex_sampled_textures(MORPH_GROUP),
        1,
        "a morphing draw reads exactly one texture in its vertex shader: the mesh's deltas",
    );
    assert_eq!(
        sampled_textures(MORPH_GROUP),
        0,
        "the delta texture must not be declared to the fragment stage, which has no room left",
    );
    assert_eq!(
        (
            vertex_sampled_textures(FRAME_GROUP),
            vertex_sampled_textures(MATERIAL_GROUP)
        ),
        (0, 0),
        "the frame and material groups are the fragment stage's alone -- the terrain's own \
         group is where the vertex stage reads the surface state a footprint is lowered by, \
         and that group is not the forward pass's",
    );
    let vertex = vertex_sampled_textures(FRAME_GROUP)
        + vertex_sampled_textures(MATERIAL_GROUP)
        + vertex_sampled_textures(MORPH_GROUP);
    assert!(
        vertex <= DOWNLEVEL_LIMIT,
        "the Downlevel vertex stage declares {vertex} sampled textures and is promised \
         {DOWNLEVEL_LIMIT}",
    );
}

/// The Full tier's forward pass fits what the tier asks of a GPU (Phase 100A7): a GPU that
/// offers fewer runs Downlevel instead of failing to build the pass.
#[test]
fn the_full_forward_pass_fits_what_full_asks_of_a_gpu() {
    let total = sampled_textures(ackee_render::testing::FULL_FRAME_GROUP)
        + sampled_textures(ackee_render::testing::FULL_MATERIAL_GROUP);
    assert!(
        total <= ackee_render::RenderCaps::FULL_SAMPLED_TEXTURES,
        "the Full forward pass binds {total} sampled textures, more than the {} the Full tier \
         asks a GPU for",
        ackee_render::RenderCaps::FULL_SAMPLED_TEXTURES
    );
}

/// The Full tier has room, and uses it. Worth an assertion of its own so that a change which
/// accidentally makes the two tiers the same is visible as one.
#[test]
fn the_full_tier_binds_more_than_the_downlevel_one() {
    assert!(
        sampled_textures(ackee_render::testing::FULL_FRAME_GROUP) > sampled_textures(FRAME_GROUP),
        "the Full tier's frame group should carry the probes, the reflections, the scene \
         colour, the photometric profiles, the contact mask, the shadow tints, the aerial \
         perspective, the fog volume and the decals",
    );
    assert_eq!(
        sampled_textures(ackee_render::testing::FULL_MATERIAL_GROUP)
            - sampled_textures(MATERIAL_GROUP),
        3,
        "the packed layer map, the height map and the detail normal",
    );
}
