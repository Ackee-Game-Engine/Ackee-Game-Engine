// Highlights (highlight.rs): lines round the entities a game marked, where they are seen and
// where they are hidden, from the frame's highlight mask.
//
// The mask holds a code a pixel: zero where no highlighted mesh is, else a look's number and
// whether the mesh is the nearest surface there (`mask_code` in highlight.rs). A pixel outside
// a look's silhouette and within its width of it is a pixel of its line; the nearest such tap
// decides the look, and whether that part of the line is over a seen part of the silhouette or
// a hidden one, which the look's mode keeps or drops. Inside a silhouette, a hidden pixel takes
// the look's fill.
//
// The colour arrives already undone for the tonemapper and the white balance and is divided
// by this frame's exposure here, the metered one where the scene is metered, as the ink
// outline's is (outline.wesl). It is not fogged and not lit: a highlight is a mark on the
// screen, not a thing in the world.

struct HighlightParams {
    // Each look's colour before the exposure, and its alpha.
    colors: array<vec4<f32>, 16>,
    // Each look's x: width in pixels, y: mode (0 always, 1 where seen, 2 where hidden),
    // z: fill.
    looks: array<vec4<f32>, 16>,
    // x: the widest look's width, y: 1 when the exposure is metered, z: the exposure where it
    // is not, w: how many looks there are
    frame: vec4<f32>,
    // xy: the frame's size in pixels, z: how many of `rings` there are
    size: vec4<f32>,
    // The distances a silhouette is looked for at, in pixels, nearest first.
    rings: array<vec4<f32>, 4>,
};

@group(0) @binding(0) var<uniform> highlight: HighlightParams;
// One byte a pixel: a look's code, 0 for none.
@group(0) @binding(1) var highlight_mask: texture_2d<f32>;
// 1 x 1: red is log2 of the metered exposure (exposure.rs).
@group(0) @binding(2) var highlight_exposure: texture_2d<f32>;

struct HighlightOut {
    @builtin(position) position: vec4<f32>,
};

@vertex
fn vs_highlight(@builtin(vertex_index) index: u32) -> HighlightOut {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    var out: HighlightOut;
    out.position = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    return out;
}

// The code at a pixel, 0 outside the frame.
fn code_at(pixel: vec2<i32>) -> u32 {
    let size = vec2<i32>(highlight.size.xy);
    if pixel.x < 0 || pixel.y < 0 || pixel.x >= size.x || pixel.y >= size.y {
        return 0u;
    }
    return u32(textureLoad(highlight_mask, pixel, 0).r * 255.0 + 0.5);
}

// Whether a look shows a part of itself that is seen (`visible`) or hidden.
fn shows(look: u32, visible: bool) -> bool {
    let mode = u32(highlight.looks[look].y + 0.5);
    return mode == 0u || (mode == 1u && visible) || (mode == 2u && !visible);
}

// Sixteen directions round a circle, evenly: enough that a line an eighth of them apart has no
// gaps at the widest width.
const DIRECTIONS: u32 = 16u;
// The most rings of taps a frame's lines are searched with (`MAX_HIGHLIGHT_RINGS` in
// highlight.rs). Their distances come with the frame: every look's own width and, while there
// is room, its inner quarters (`search_rings`), so that a look's line is found at its own
// width whatever other widths are on screen. A frame with one width has its four quarters.
const MAX_RINGS: u32 = 16u;

@fragment
fn fs_highlight(in: HighlightOut) -> @location(0) vec4<f32> {
    let centre = vec2<i32>(floor(in.position.xy));
    let here = code_at(centre);
    let here_look = here / 2u;
    var colour = vec3<f32>(0.0);
    var alpha = 0.0;

    // Inside a silhouette: its fill, where it is hidden.
    if here != 0u && (here & 1u) == 0u {
        let look = here_look - 1u;
        let fill = highlight.looks[look].z;
        if fill > 0.0 {
            colour = highlight.colors[look].rgb;
            alpha = highlight.colors[look].a * fill;
        }
    }

    // Outside it: the nearest silhouette of another look within that look's width.
    let widest = highlight.frame.x;
    if widest > 0.0 {
        var best = widest + 1.0;
        var best_code = 0u;
        let rings = min(u32(highlight.size.z + 0.5), MAX_RINGS);
        for (var ring = 0u; ring < rings; ring++) {
            let distance = highlight.rings[ring / 4u][ring % 4u];
            // The rings come nearest first: none after this is nearer than the last one's hit.
            if distance >= best {
                break;
            }
            for (var d = 0u; d < DIRECTIONS; d++) {
                // Each ring turned half a step from the one inside it.
                let angle = (f32(d) + 0.5 * f32((ring + 1u) % 2u)) * 6.2831855 / f32(DIRECTIONS);
                let offset = vec2<f32>(cos(angle), sin(angle)) * distance;
                let tap = code_at(centre + vec2<i32>(round(offset)));
                if tap == 0u || tap / 2u == here_look {
                    continue;
                }
                let look = tap / 2u - 1u;
                if distance > highlight.looks[look].x || !shows(look, (tap & 1u) == 1u) {
                    continue;
                }
                if distance < best {
                    best = distance;
                    best_code = tap;
                }
            }
        }
        if best_code != 0u {
            let look = best_code / 2u - 1u;
            // The outer half pixel of the line fades, so its edge is not a staircase.
            let edge = clamp(highlight.looks[look].x - best + 0.5, 0.0, 1.0);
            let line = highlight.colors[look].a * edge;
            // The line over the fill, where a hidden silhouette of one look is lined by
            // another's: one over the other, as two layers blend.
            let total = alpha + (1.0 - alpha) * line;
            colour = (highlight.colors[look].rgb * line + colour * alpha * (1.0 - line))
                / max(total, 1e-6);
            alpha = total;
        }
    }
    if alpha <= 0.0 {
        discard;
    }
    var exposure = highlight.frame.z;
    if highlight.frame.y > 0.5 {
        exposure = exp2(textureLoad(highlight_exposure, vec2<i32>(0, 0), 0).r);
    }
    return vec4<f32>(colour / max(exposure, 1e-6), alpha);
}
