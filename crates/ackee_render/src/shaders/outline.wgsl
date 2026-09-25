// Ink outlines (toon.rs): lines over the lit opaque scene where the depth jumps or the surface
// folds, from the depth and normal pre-pass. Drawn before anything that blends, which then
// covers the ink as it covers the surface under it, and before the temporal filter so that it
// resolves them with everything else.
//
// **Silhouettes** are found on the inverse depth, 1/z, which is what a perspective projection
// keeps linear across the screen: on any plane -- a floor seen at a grazing angle included --
// its second difference is zero, so a floor is never mistaken for an edge however fast its
// depth runs away. Across a silhouette the second difference is as large as the jump, and it
// is measured relative to the nearest of the three taps, so a line is as likely at 50 m as at
// 5. The sky is an inverse depth of zero, which makes the edge of everything against it a
// silhouette too. **Creases** are where the normal turns towards one neighbour and not the
// other: a box's edge rather than a sphere's limb, which turns as fast but evenly. Both are
// looked for across and down and along both diagonals, and a line is `2 * reach` pixels wide:
// on the near side of a silhouette first, since two half-inked pixels read as grey.
//
// The ink goes through the fog and the haze in front of the nearest of the taps -- the same
// fog the surface there went through -- and fades out between two distances, so a town in the
// fog loses its lines with its colours. Its colour arrives already undone for the tonemapper
// and the white balance; it is divided by this frame's exposure here, the metered one where
// the scene is metered.

#include "common/lighting.wgsl"
#include "common/depth.wgsl"
#include "common/octahedral.wgsl"

struct OutlineParams {
    inverse_projection: mat4x4<f32>,
    inverse_view_projection: mat4x4<f32>,
    // rgb: the ink before the exposure, w: 1 when the exposure is metered
    ink: vec4<f32>,
    // x: how far the taps reach in pixels, y: the depth threshold, z: the normal threshold,
    // w: the exposure where it is not metered
    settings: vec4<f32>,
    // x: where the lines start to fade, y: where they are gone, zw: the frame's size in pixels
    fade: vec4<f32>,
};

@group(1) @binding(0) var<uniform> outline: OutlineParams;
// The pre-pass depth (common/depth.wgsl): the depth buffer's value, 1 where nothing was drawn.
@group(1) @binding(1) var outline_depth: texture_2d<f32>;
// The pre-pass normal: rg the octahedral world normal.
@group(1) @binding(2) var outline_normals: texture_2d<f32>;
// 1 x 1: red is log2 of the metered exposure (exposure.rs).
@group(1) @binding(3) var outline_exposure: texture_2d<f32>;

struct OutlineOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_outline(@builtin(vertex_index) index: u32) -> OutlineOut {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    var out: OutlineOut;
    out.position = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    out.uv = uv;
    return out;
}

fn outline_pixel(pixel: vec2<i32>) -> vec2<i32> {
    return clamp(pixel, vec2<i32>(0), vec2<i32>(outline.fade.zw) - vec2<i32>(1));
}

fn outline_raw_depth(pixel: vec2<i32>) -> f32 {
    return unpack_depth(textureLoad(outline_depth, outline_pixel(pixel), 0));
}

// One over the distance along the view, and zero where nothing was drawn.
fn inverse_depth(raw: f32) -> f32 {
    if raw >= 1.0 {
        return 0.0;
    }
    let view = outline.inverse_projection * vec4<f32>(0.0, 0.0, raw, 1.0);
    // The camera looks down -Z, so a surface in front of it has a negative depth.
    let z = view.z / view.w;
    return select(0.0, -1.0 / z, z < -1e-6);
}

fn outline_normal(pixel: vec2<i32>) -> vec3<f32> {
    return octahedral_decode(textureLoad(outline_normals, outline_pixel(pixel), 0).rg);
}

// What one ring of taps says about this pixel: how much ink it asks for, and the nearest
// surface it saw.
struct Ring {
    coverage: f32,
    nearest: f32,
};

// The four pairs of taps `distance` pixels either side of `centre` -- across, down and the two
// diagonals -- and the ink they ask for.
//
// A silhouette is the relative second difference of the inverse depth. A line centred on it
// and narrower than two pixels covers the pixel on the near side of the jump first: that is
// the object's own edge, where a painter's line sits, and a half-covered pair of pixels would
// read as grey rather than ink. `near` and `far` are how much of a pixel the line covers on
// either side. A crease has no near side, so it covers both by `crease`.
fn ring(centre: vec2<i32>, distance: i32, w0: f32, n0: vec3<f32>, near: f32, far: f32, crease: f32) -> Ring {
    var steps = array<vec2<i32>, 4>(
        vec2<i32>(distance, 0),
        vec2<i32>(0, distance),
        vec2<i32>(distance, distance),
        vec2<i32>(distance, -distance),
    );
    var out: Ring;
    out.coverage = 0.0;
    out.nearest = w0;
    for (var i = 0; i < 4; i++) {
        let a = centre - steps[i];
        let b = centre + steps[i];
        let wa = inverse_depth(outline_raw_depth(a));
        let wb = inverse_depth(outline_raw_depth(b));
        let nearest = max(w0, max(wa, wb));
        out.nearest = max(out.nearest, nearest);
        let second = abs(wa + wb - 2.0 * w0) / max(nearest, 1e-8);
        let silhouette = smoothstep(outline.settings.y, outline.settings.y * 2.0, second);
        // This pixel is on the near side of the jump when it is nearer than halfway between
        // its two neighbours.
        let side = select(far, near, w0 > 0.5 * (wa + wb));
        out.coverage = max(out.coverage, silhouette * side);
        // A crease is between surfaces that are all there; against the sky it is a
        // silhouette's business. It is where the normal turns one way and not the other: a
        // sphere's limb turns as fast as any edge, but evenly, and the difference between the
        // two turns is what tells a fold from a curve.
        if w0 > 0.0 && wa > 0.0 && wb > 0.0 {
            let turn_a = 1.0 - dot(n0, outline_normal(a));
            let turn_b = 1.0 - dot(n0, outline_normal(b));
            let fold = abs(turn_a - turn_b);
            let folded = smoothstep(outline.settings.z, outline.settings.z * 1.5, fold);
            out.coverage = max(out.coverage, folded * crease);
        }
    }
    return out;
}

@fragment
fn fs_outline(in: OutlineOut) -> @location(0) vec4<f32> {
    let centre = vec2<i32>(floor(in.position.xy));
    // Half the line's width, in pixels: how far it reaches either side of the edge.
    let reach = outline.settings.x;
    let w0 = inverse_depth(outline_raw_depth(centre));
    var n0 = vec3<f32>(0.0, 1.0, 0.0);
    if w0 > 0.0 {
        n0 = outline_normal(centre);
    }
    // The pixels either side of the edge. The line's width is 2 * reach: up to one pixel of it
    // on the near side, the rest on the far side. A crease splits it evenly, with a quarter of
    // a pixel more so that a thin one is still a line rather than a shading.
    let width = 2.0 * reach;
    let inner = ring(
        centre,
        1,
        w0,
        n0,
        clamp(width, 0.0, 1.0),
        clamp(width - 1.0, 0.0, 1.0),
        clamp(reach + 0.25, 0.0, 1.0),
    );
    var coverage = inner.coverage;
    var nearest = inner.nearest;
    // A line wider than two pixels: the taps as far out as it reaches, the last of them as
    // much as the width asks for.
    let r = i32(ceil(reach - 0.001));
    if r >= 2 {
        let part = clamp(reach - f32(r - 1), 0.0, 1.0);
        let outer = ring(centre, r, w0, n0, part, part, part);
        coverage = max(coverage, outer.coverage);
        nearest = max(nearest, outer.nearest);
    }
    if coverage <= 0.001 || nearest <= 0.0 {
        return vec4<f32>(0.0);
    }
    // How far the nearest surface is, and how much the distance leaves of the line.
    let distance = 1.0 / nearest;
    let fade = 1.0 - smoothstep(outline.fade.x, outline.fade.y, distance);
    if fade <= 0.0 {
        return vec4<f32>(0.0);
    }
    // The ink, in the scene's light: the colour asked for, over this frame's exposure.
    var exposure = outline.settings.w;
    if outline.ink.w > 0.5 {
        exposure = exp2(textureLoad(outline_exposure, vec2<i32>(0, 0), 0).r);
    }
    var ink = outline.ink.rgb / max(exposure, 1e-6);
    // Through the same haze and fog as the surface it is drawn on.
    let uv = in.uv;
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    // The world position of the nearest tap, along this pixel's ray at its distance.
    let near_clip = outline.inverse_view_projection * vec4<f32>(ndc, 0.0, 1.0);
    let far_clip = outline.inverse_view_projection * vec4<f32>(ndc, 1.0, 1.0);
    let ray = normalize(far_clip.xyz / far_clip.w - near_clip.xyz / near_clip.w);
    let along = max(dot(ray, frame.camera_forward.xyz), 1e-4);
    let world = frame.camera_position.xyz + ray * (distance / along);
    let haze = aerial_haze(in.position, distance);
    ink = ink * haze.a + haze.rgb;
    let fog = fog_at(in.position, world, distance);
    ink = ink * fog.a + fog.rgb;
    return vec4<f32>(ink, clamp(coverage * fade, 0.0, 1.0));
}
