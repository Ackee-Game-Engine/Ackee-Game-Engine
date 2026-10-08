// What particles share between the unlit and the lit pipelines (Phase 41): the view they are
// drawn from, the flipbook's cells and the soft fade against the scene.

#include "common/depth.wgsl"

struct View {
    view_proj: mat4x4<f32>,
    // xyz: the camera's right and up in world space (for billboards)
    right: vec4<f32>,
    up: vec4<f32>,
    // x, y: the projection's depth scale and offset (z_clip = x * z_view + y), z: 1 for an
    // orthographic camera, w: 1 when `scene_depth` holds this frame's depth
    depth: vec4<f32>,
};

struct FlipbookCells {
    first: vec2<f32>,
    next: vec2<f32>,
    // how far the crossfade from `first` to `next` has gone
    blend: f32,
};

// Where `uv` falls in cell `index` of a sheet of `columns` by `rows`, read left to right and
// top to bottom.
fn flipbook_cell(uv: vec2<f32>, index: f32, columns: f32, rows: f32) -> vec2<f32> {
    let row = floor(index / columns);
    let column = index - columns * row;
    return (uv + vec2<f32>(column, row)) / vec2<f32>(columns, rows);
}

// The two cells a particle at `frame` crossfades between. `sheet` is the instance's
// (`FlipbookDesc::sheet`): x the columns and rows packed as columns * 256 + rows, y the frame
// count, negative when it loops. Without a sheet both cells are `uv` and nothing blends.
fn flipbook_uvs(uv: vec2<f32>, frame: f32, sheet: vec2<f32>) -> FlipbookCells {
    let has_sheet = sheet.x > 0.0;
    let columns = max(floor(sheet.x / 256.0), 1.0);
    let rows = max(sheet.x - floor(sheet.x / 256.0) * 256.0, 1.0);
    let n = max(abs(sheet.y), 1.0);
    let a = floor(frame);
    var b = a + 1.0;
    if b >= n {
        b = select(n - 1.0, 0.0, sheet.y < 0.0);
    }
    var cells: FlipbookCells;
    cells.first = select(uv, flipbook_cell(uv, a, columns, rows), has_sheet);
    cells.next = select(uv, flipbook_cell(uv, b, columns, rows), has_sheet);
    cells.blend = select(0.0, frame - a, has_sheet);
    return cells;
}

// The distance in front of the camera a depth buffer value stands for.
fn view_distance(depth: f32) -> f32 {
    if view.depth.z > 0.5 {
        return (view.depth.y - depth) / view.depth.x;
    }
    return view.depth.y / (depth + view.depth.x);
}

// How much of a particle's alpha survives the soft fade: 0 where it meets the scene behind it,
// 1 from `soft` metres in front of it on, and always 1 without a fade or without the frame's
// depth.
fn soft_fade(depth: texture_2d<f32>, clip_position: vec4<f32>, soft: f32) -> f32 {
    if soft <= 0.0 || view.depth.w < 0.5 {
        return 1.0;
    }
    let size = vec2<i32>(textureDimensions(depth));
    let pixel = clamp(vec2<i32>(clip_position.xy), vec2<i32>(0), size - vec2<i32>(1));
    let scene = unpack_depth(textureLoad(depth, pixel, 0));
    if scene >= 1.0 {
        return 1.0;
    }
    let gap = view_distance(scene) - view_distance(clip_position.z);
    return clamp(gap / soft, 0.0, 1.0);
}
