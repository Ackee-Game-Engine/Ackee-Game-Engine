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

use ackee_render::testing::{FRAME_GROUP, MATERIAL_GROUP, sampled_textures};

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
#[test]
fn the_downlevel_budget_is_where_phase_19_left_it() {
    assert_eq!(
        (
            sampled_textures(FRAME_GROUP),
            sampled_textures(MATERIAL_GROUP)
        ),
        (9, 7),
        "the frame group holds the two shadow arrays, the environment cube, the BRDF table, \
         the light probes, the two cluster tables, ambient occlusion and the sky-view table; \
         the material group holds base colour, normal, metallic-roughness, occlusion, \
         emissive, clearcoat and sheen",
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
