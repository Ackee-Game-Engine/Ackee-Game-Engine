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
//
// A surface under an appearance override's opacity (common/appearance.wgsl) is in the
// pre-pass as a dither: its gaps are pixels of whatever is behind it, and each would read as a
// silhouette. The pre-pass marks such a surface's pixels with its opacity (the scatter
// target's alpha), and where any tap here lands on one, the taps are read with the gaps
// closed: a pixel off the surface with two or more of its four neighbours on it, and nearer,
// stands for the nearest of them. The surface is then outlined where it stands, a pixel out
// at most, and its ink thins with its opacity. Where no tap lands on one, none of this runs
// and the line is the one it always was.

import package::common::lighting::{aerial_haze, fog_at};
import package::common::depth::unpack_depth;
import package::common::octahedral::octahedral_decode;
import package::common::frame::frame;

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
// The pre-pass scatter target: its alpha is the opacity of a surface under an appearance
// override, and 1 everywhere else.
@group(1) @binding(4) var outline_coverage: texture_2d<f32>;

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

// The opacity the pre-pass marked a pixel with: below 1 only on a dithered surface.
fn outline_opacity(pixel: vec2<i32>) -> f32 {
    return textureLoad(outline_coverage, outline_pixel(pixel), 0).a;
}

// Whether a pixel is on a dithered surface. An 8-bit 1 is exactly 1.
fn on_dithered(pixel: vec2<i32>) -> bool {
    return outline_opacity(pixel) < 1.0;
}

// A tap with a dithered surface's gaps closed: its inverse depth, the pixel whose normal it
// stands for, and that pixel's opacity.
struct Filled {
    w: f32,
    at: vec2<i32>,
    opacity: f32,
};

fn filled_tap(pixel: vec2<i32>) -> Filled {
    var out: Filled;
    out.w = inverse_depth(outline_raw_depth(pixel));
    out.at = pixel;
    out.opacity = outline_opacity(pixel);
    if out.opacity < 1.0 {
        return out;
    }
    var steps = array<vec2<i32>, 4>(
        vec2<i32>(1, 0),
        vec2<i32>(-1, 0),
        vec2<i32>(0, 1),
        vec2<i32>(0, -1),
    );
    var count = 0;
    var best = out;
    for (var i = 0; i < 4; i++) {
        let q = pixel + steps[i];
        let opacity = outline_opacity(q);
        if opacity < 1.0 {
            let w = inverse_depth(outline_raw_depth(q));
            if w > out.w {
                count += 1;
                if w > best.w {
                    best.w = w;
                    best.at = q;
                    best.opacity = opacity;
                }
            }
        }
    }
    if count >= 2 {
        return best;
    }
    return out;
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

// The same ring over taps with a dithered surface's gaps closed (filled_tap).
fn filled_ring(centre: vec2<i32>, distance: i32, w0: f32, n0: vec3<f32>, near: f32, far: f32, crease: f32) -> Ring {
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
        let a = filled_tap(centre - steps[i]);
        let b = filled_tap(centre + steps[i]);
        let wa = a.w;
        let wb = b.w;
        let nearest = max(w0, max(wa, wb));
        out.nearest = max(out.nearest, nearest);
        let second = abs(wa + wb - 2.0 * w0) / max(nearest, 1e-8);
        let silhouette = smoothstep(outline.settings.y, outline.settings.y * 2.0, second);
        let side = select(far, near, w0 > 0.5 * (wa + wb));
        out.coverage = max(out.coverage, silhouette * side);
        if w0 > 0.0 && wa > 0.0 && wb > 0.0 {
            let turn_a = 1.0 - dot(n0, outline_normal(a.at));
            let turn_b = 1.0 - dot(n0, outline_normal(b.at));
            let fold = abs(turn_a - turn_b);
            let folded = smoothstep(outline.settings.z, outline.settings.z * 1.5, fold);
            out.coverage = max(out.coverage, folded * crease);
        }
    }
    return out;
}

// Whether any tap of a ring `distance` pixels out lands on a dithered surface.
fn ring_dithered(centre: vec2<i32>, distance: i32) -> bool {
    var any_on = false;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            any_on = any_on || on_dithered(centre + vec2<i32>(x, y) * distance);
        }
    }
    return any_on;
}

@fragment
fn fs_outline(in: OutlineOut) -> @location(0) vec4<f32> {
    let centre = vec2<i32>(floor(in.position.xy));
    // Half the line's width, in pixels: how far it reaches either side of the edge.
    let reach = outline.settings.x;
    let r = i32(ceil(reach - 0.001));
    // A dithered surface under any tap: read them all with its gaps closed.
    let dithered = ring_dithered(centre, 1) || (r >= 2 && ring_dithered(centre, r));
    var w0 = inverse_depth(outline_raw_depth(centre));
    var n0_at = centre;
    // How much of its ink a dithered surface keeps: all of it from about half opacity, none
    // below a sixth, where its cells are too far apart to close and every one of them would
    // be ringed.
    var thinning = 1.0;
    if dithered {
        let filled = filled_tap(centre);
        w0 = filled.w;
        n0_at = filled.at;
        thinning = smoothstep(0.15, 0.5, filled.opacity);
    }
    var n0 = vec3<f32>(0.0, 1.0, 0.0);
    if w0 > 0.0 {
        n0 = outline_normal(n0_at);
    }
    // The pixels either side of the edge. The line's width is 2 * reach: up to one pixel of it
    // on the near side, the rest on the far side. A crease splits it evenly, with a quarter of
    // a pixel more so that a thin one is still a line rather than a shading.
    let width = 2.0 * reach;
    var inner: Ring;
    if dithered {
        inner = filled_ring(
            centre,
            1,
            w0,
            n0,
            clamp(width, 0.0, 1.0),
            clamp(width - 1.0, 0.0, 1.0),
            clamp(reach + 0.25, 0.0, 1.0),
        );
    } else {
        inner = ring(
            centre,
            1,
            w0,
            n0,
            clamp(width, 0.0, 1.0),
            clamp(width - 1.0, 0.0, 1.0),
            clamp(reach + 0.25, 0.0, 1.0),
        );
    }
    var coverage = inner.coverage;
    var nearest = inner.nearest;
    // A line wider than two pixels: the taps as far out as it reaches, the last of them as
    // much as the width asks for.
    if r >= 2 {
        let part = clamp(reach - f32(r - 1), 0.0, 1.0);
        var outer: Ring;
        if dithered {
            outer = filled_ring(centre, r, w0, n0, part, part, part);
        } else {
            outer = ring(centre, r, w0, n0, part, part, part);
        }
        coverage = max(coverage, outer.coverage);
        nearest = max(nearest, outer.nearest);
    }
    coverage *= thinning;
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
