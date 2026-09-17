// One level of the depth pyramid the meshlet cull tests against (meshlets.rs).
//
// Level 0 is a copy of the depth and motion pre-pass's depth; each level after it holds, for
// every texel, the *furthest* depth of the block it covers. That is the direction that makes
// the pyramid safe to cull with: a meshlet is hidden only when even the deepest thing already
// drawn over its rectangle is in front of it, and a level that erred nearer would claim things
// are hidden that are not.
//
// A level whose source has an odd width or height covers three texels along that axis rather
// than two, so the right-hand column and the bottom row of an odd level are not left out of
// the level above. Leaving them out would be the same mistake as erring nearer.

struct HzbLevel {
    // x and y: this level's size in texels; zw unused.
    size: vec4<u32>,
};

@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var destination: texture_storage_2d<r32float, write>;
@group(0) @binding(2) var<uniform> level: HzbLevel;

@compute @workgroup_size(8, 8)
fn cs_hzb(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= level.size.x || id.y >= level.size.y {
        return;
    }
    let source_size = textureDimensions(source, 0);
    let last = vec2<i32>(source_size) - 1;
    let base = vec2<i32>(id.xy) * 2;
    // One extra sample along an axis whose source is odd.
    let extra = vec2<i32>(source_size % vec2<u32>(2u));
    var furthest = 0.0;
    for (var dy = 0; dy <= extra.y + 1; dy++) {
        for (var dx = 0; dx <= extra.x + 1; dx++) {
            let at = min(base + vec2<i32>(dx, dy), last);
            furthest = max(furthest, textureLoad(source, at, 0).x);
        }
    }
    textureStore(destination, vec2<i32>(id.xy), vec4<f32>(furthest, 0.0, 0.0, 1.0));
}

// Level 0: the pre-pass depth as it is. A copy rather than a reduction, so the pyramid's
// bottom holds exactly the depths the frame drew and every level above it is a reduction of
// those. It is a compute pass rather than a texture copy because the pre-pass depth is a
// render target the renderer owns and this is a texture the pyramid owns.
@compute @workgroup_size(8, 8)
fn cs_hzb_top(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= level.size.x || id.y >= level.size.y {
        return;
    }
    let last = vec2<i32>(textureDimensions(source, 0)) - 1;
    let at = min(vec2<i32>(id.xy), last);
    let depth = textureLoad(source, at, 0).x;
    textureStore(destination, vec2<i32>(id.xy), vec4<f32>(depth, 0.0, 0.0, 1.0));
}
