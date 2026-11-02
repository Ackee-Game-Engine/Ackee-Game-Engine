// Hair, drawn: strands as compute-expanded ribbons on the Full tier, cards on both.
//
// Everything a fragment needs is in `common/hair.wgsl`; this is the geometry either
// representation turns into, and the four targets hair writes: the order-independent
// transparency pair, the depth and motion pre-pass, the light's own depth, and the opacity
// layers behind it.

import package::common::hair::{
    HAIR_POINTS, HairSurface, hair_dither, hair_frame, hair_instance, hair_oit_weight,
    hair_opacity_front, hair_ribbon, hair_ribbon_light, hair_sampler, hair_shade,
    hair_strand_alpha
};
import package::common::depth::pack_depth;
import package::common::octahedral::octahedral_encode;

// ----- strands --------------------------------------------------------------------------


// One point of one strand, as the expansion pass wrote it. Positions are already in world
// space: the expansion applied the root transform, so the draw has nothing left to do but
// face the ribbon at the camera.
@if(TIER_FULL)
struct HairPoint {
    position: vec3<f32>,
    width: f32,
    tangent: vec3<f32>,
    seed: f32,
    previous: vec3<f32>,
    along: f32,
};

@if(TIER_FULL)
@group(2) @binding(0) var<storage, read> hair_points: array<HairPoint>;

// One instance is one strand, and its sixteen vertices are the two edges of the ribbon at each
// of the eight points. There is no vertex buffer at all -- the vertex index says which point and
// which edge, and the points come from the storage buffer the expansion filled -- and the
// forty-two indices that stitch them into fourteen triangles are the same for every strand, so
// one small index buffer serves a whole head.
//
// Instanced rather than a flat run of six vertices a segment, because the two triangles of a
// segment share two of their corners: sixteen vertex invocations a strand rather than
// forty-two, which over a hundred thousand strands is two and a half million fewer.
@if(TIER_FULL)
fn hair_strand_point(strand: u32, vertex: u32) -> HairPoint {
    return hair_points[strand * HAIR_POINTS + vertex / 2u];
}

@if(TIER_FULL)
fn hair_strand_side(vertex: u32) -> f32 {
    return select(-1.0, 1.0, (vertex & 1u) == 1u);
}

@if(TIER_FULL)
@vertex
fn vs_strand(
    @builtin(vertex_index) vertex: u32,
    @builtin(instance_index) strand: u32,
) -> HairSurface {
    let point = hair_strand_point(strand, vertex);
    return hair_ribbon(
        point.position,
        point.previous,
        point.tangent,
        point.width,
        hair_strand_side(vertex),
        point.along,
        point.seed,
    );
}

// The guides at the width of the clumps they carry, for the depth and motion pre-pass.
//
// A strand is eighty microns across and a pixel at arm's length is a third of a millimetre, so
// no single fibre ever covers enough of a pixel to be called solid: a pre-pass drawn from the
// strands themselves discards every fragment it rasterizes and costs a millisecond to write
// nothing. What is solid is the *clump* -- sixty fibres in six millimetres, which is most of a
// pixel wherever a head is close enough to matter -- so that is what goes into the pre-pass,
// one ribbon per guide. The temporal filter, the lens and the ambient occlusion want the volume
// the hair occupies, and this is it.
@if(TIER_FULL)
@vertex
fn vs_strand_core(
    @builtin(vertex_index) vertex: u32,
    @builtin(instance_index) strand: u32,
) -> HairSurface {
    let point = hair_strand_point(strand, vertex);
    var surface = hair_ribbon(
        point.position,
        point.previous,
        point.tangent,
        hair_instance.opacity.x,
        hair_strand_side(vertex),
        point.along,
        point.seed,
    );
    // The ribbon already scaled its coverage by how far it had to be widened to reach a pixel;
    // what a clump adds is how much of itself is hair rather than air.
    surface.coverage = surface.coverage * hair_instance.opacity.y;
    return surface;
}

// The same strands from the main light, for the two opacity passes.
//
// Only the guides are drawn into the maps, and each one stands for the clump of children around
// it: it is drawn a clump wide, with the coverage that clump actually has. A map is a thousand
// texels across a whole head, and drawing every child into it would cost the entire expansion
// again for a number that does not change -- the light does not care which fibre of a clump it
// went through, only how much hair was in the way.
@if(TIER_FULL)
@vertex
fn vs_strand_light(
    @builtin(vertex_index) vertex: u32,
    @builtin(instance_index) strand: u32,
) -> HairSurface {
    let point = hair_strand_point(strand, vertex);
    var surface = hair_ribbon_light(
        point.position,
        point.tangent,
        hair_instance.opacity.x,
        hair_strand_side(vertex),
        point.along,
        point.seed,
    );
    surface.coverage = hair_instance.opacity.y * hair_instance.counts.w;
    return surface;
}

@if(TIER_FULL)
struct HairOit {
    @location(0) accumulation: vec4<f32>,
    @location(1) revealage: vec4<f32>,
};

// Weighted, blended order-independent transparency (McGuire and Bavoil, JCGT 2013). The
// accumulation target adds premultiplied colour and alpha scaled by the weight, and the
// revealage target multiplies down by one minus alpha, which is how much of the frame behind
// the hair survives.
@if(TIER_FULL)
@fragment
fn fs_strand(surface: HairSurface) -> HairOit {
    let alpha = clamp(surface.coverage, 0.0, 1.0);
    if alpha <= 0.002 {
        discard;
    }
    let colour = hair_shade(surface);
    let weight = hair_oit_weight(alpha, surface.current);
    var out: HairOit;
    out.accumulation = vec4<f32>(colour * alpha, alpha) * weight;
    out.revealage = vec4<f32>(alpha, 0.0, 0.0, 1.0);
    return out;
}

// The light's own depth: the front-most hair, which the opacity layers are stacked behind.
@if(TIER_FULL)
@fragment
fn fs_strand_front(surface: HairSurface) -> @location(0) vec4<f32> {
    if surface.coverage <= 0.002 {
        discard;
    }
    return vec4<f32>(surface.clip_position.z, 0.0, 0.0, 1.0);
}

// The opacity layers (Yuksel and Keyser, Eurographics 2008). Each channel accumulates the
// coverage of every fibre in front of that layer's back face, so a point's transmittance is a
// lookup and an interpolation rather than a march.
@if(TIER_FULL)
@fragment
fn fs_strand_layers(surface: HairSurface) -> @location(0) vec4<f32> {
    let alpha = clamp(surface.coverage, 0.0, 1.0);
    if alpha <= 0.002 {
        discard;
    }
    // The very texel this fragment is writing, so no size and no filter come into it.
    let front = textureLoad(hair_opacity_front, vec2<i32>(surface.clip_position.xy), 0).r;
    let thickness = max(hair_frame.light_colour.w, 1e-4);
    let depth = (surface.clip_position.z - front) * (hair_frame.params.w - hair_frame.params.z);
    let at = depth / thickness;
    // Layer k holds everything in front of its back face, so a fibre at `at` counts in every
    // layer from the one it sits in onwards.
    return vec4<f32>(
        alpha * select(0.0, 1.0, at < 1.0),
        alpha * select(0.0, 1.0, at < 2.0),
        alpha * select(0.0, 1.0, at < 3.0),
        alpha * select(0.0, 1.0, at < 4.0),
    );
}


// ----- cards ----------------------------------------------------------------------------

// A card's centre line, in the groom root's space. The ribbon is expanded around it exactly as
// a strand's is, so the two representations share a silhouette as well as a shading model --
// which is what lets the level of detail cross over without anything appearing to change shape.
struct HairCardVertex {
    @location(0) position: vec3<f32>,
    @location(1) along: f32,
    @location(2) tangent: vec3<f32>,
    @location(3) side: f32,
};

@vertex
fn vs_card(vertex: HairCardVertex, @builtin(vertex_index) index: u32) -> HairSurface {
    let world = hair_instance.root * vec4<f32>(vertex.position, 1.0);
    let previous = hair_instance.previous_root * vec4<f32>(vertex.position, 1.0);
    let tangent = normalize((hair_instance.root * vec4<f32>(vertex.tangent, 0.0)).xyz);
    var surface = hair_ribbon(
        world.xyz,
        previous.xyz,
        tangent,
        hair_instance.widths.z,
        vertex.side,
        vertex.along,
        // Which card this is: a generated set lays each one out as its own run of vertices,
        // so the index says which, and the golden ratio spreads the seeds apart.
        f32(index / (HAIR_POINTS * 2u)) * 0.618034,
    );
    // A card's coverage comes from its texture, not from a fibre's width against a pixel.
    surface.coverage = hair_instance.counts.w;
    return surface;
}

// How much of a card's pixel is hair: a few strands' worth of alpha across the ribbon, with
// the strands running along it.
fn hair_card_alpha(surface: HairSurface) -> f32 {
    let uv = vec2<f32>(surface.across * 0.5 + 0.5, fract(surface.along + surface.seed));
    let texel = textureSampleLevel(hair_strand_alpha, hair_sampler, uv, 0.0).r;
    return clamp(texel * surface.coverage, 0.0, 1.0);
}

// Cards are a cutout, resolved by the temporal filter: the dither is ordered and advances with
// the filter's own jitter phase, so eight frames average to the alpha rather than to noise.
@fragment
fn fs_card(surface: HairSurface) -> @location(0) vec4<f32> {
    let alpha = hair_card_alpha(surface);
    if alpha < hair_dither(surface.clip_position.xy) {
        discard;
    }
    return vec4<f32>(hair_shade(surface), 1.0);
}

// ----- the depth and motion pre-pass ----------------------------------------------------

struct HairMotion {
    @location(0) velocity: vec4<f32>,
    @location(1) depth: vec4<f32>,
    @location(2) normal: vec4<f32>,
    // The scatter split's tint. Hair is shaded by its own model and never marked for the
    // subsurface blur, so this is one and the multiply it feeds changes nothing.
    @location(3) scatter: vec4<f32>,
};

// What hair puts in the pre-pass, so the temporal filter, the depth of field and the ambient
// occlusion all see it rather than filtering around a hole.
//
// Only the opaque core goes in: a fibre covering a tenth of a pixel has no business writing
// that pixel's depth, and hair that wrote depth everywhere it drew would push the whole frame
// behind a fog of near-transparent silhouettes. The threshold is what the eye already reads as
// solid hair.
fn hair_motion_targets(surface: HairSurface) -> HairMotion {
    var out: HairMotion;
    let motion = surface.current.xy / max(surface.current.w, 1e-6)
        - surface.previous.xy / max(surface.previous.w, 1e-6);
    out.velocity = vec4<f32>(motion, 0.0, 1.0);
    out.depth = pack_depth(surface.clip_position.z);
    // The shading normal of a fibre: across it, towards the camera, which is the direction the
    // ribbon faces. Rough, because hair is never a mirror to the screen-space passes.
    let view = normalize(hair_frame.camera.xyz - surface.world);
    let t = normalize(surface.tangent);
    let normal = normalize(view - t * dot(t, view));
    out.normal = vec4<f32>(octahedral_encode(normal), 0.6, 0.0);
    out.scatter = vec4<f32>(1.0);
    return out;
}

@fragment
fn fs_card_motion(surface: HairSurface) -> HairMotion {
    let alpha = hair_card_alpha(surface);
    if alpha < hair_dither(surface.clip_position.xy) {
        discard;
    }
    return hair_motion_targets(surface);
}


// The coverage a clump has to reach before it counts as the solid core of the groom. Below it
// the hair is a wisp the frame can see through, and a wisp has no business writing depth.
@if(TIER_FULL)
const HAIR_CORE_ALPHA: f32 = 0.3;

@if(TIER_FULL)
@fragment
fn fs_strand_motion(surface: HairSurface) -> HairMotion {
    let alpha = clamp(surface.coverage, 0.0, 1.0);
    if alpha < HAIR_CORE_ALPHA {
        discard;
    }
    return hair_motion_targets(surface);
}

