// Depth of field and motion blur: the two things a camera does that a pinhole does not.
//
// Both read the depth and motion pre-pass, and both run after TAA -- the history has to stay
// sharp, or a blur feeds back into itself and the frame melts. The order is TAA, then motion
// blur, then depth of field, then the composite: a lens blurs light that has already been
// smeared by the shutter, not the other way round.

struct CameraEffects {
    // x: 1 / width, y: 1 / height, z: width, w: height
    screen: vec4<f32>,
    // x: near plane, y: far plane, z: 1 when the depth target is packed into 8-bit channels,
    // w: the debug view (0 none, 1 circle of confusion, 2 velocity)
    depth: vec4<f32>,
    // x: the lens's aperture diameter in mm, y: focal length in mm, z: focus distance in
    // meters, w: sensor height in mm
    lens: vec4<f32>,
    // x: the largest circle of confusion, in full-resolution pixels, y: 1 when the near field
    // bleeds (the Full tier), z: taps in the gather, w: blur pass direction (0 across, 1 down)
    dof: vec4<f32>,
    // x: the shutter as a fraction of the frame, y: samples along the velocity, z: the
    // longest smear in pixels, w: the tile size in pixels
    blur: vec4<f32>,
};

@group(0) @binding(0) var<uniform> effects: CameraEffects;
@group(0) @binding(1) var effects_sampler: sampler;
@group(0) @binding(2) var scene_texture: texture_2d<f32>;
@group(0) @binding(3) var depth_texture: texture_2d<f32>;
@group(0) @binding(4) var velocity_texture: texture_2d<f32>;
// The half-resolution colour and circle of confusion, or the tile velocities, depending on
// the pass: every pass but the first reads what the one before it wrote.
@group(0) @binding(5) var source_texture: texture_2d<f32>;
@group(0) @binding(6) var second_texture: texture_2d<f32>;

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) index: u32) -> VertexOut {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    var out: VertexOut;
    out.position = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    out.uv = uv;
    return out;
}

// The pre-pass depth, whichever way it is stored.
fn effects_depth(uv: vec2<f32>) -> f32 {
    let texel = vec2<i32>(uv * effects.screen.zw);
    let raw = textureLoad(depth_texture, texel, 0);
    if effects.depth.z > 0.5 {
        // Packed into three 8-bit channels, most significant first.
        return dot(raw.rgb, vec3<f32>(1.0, 1.0 / 255.0, 1.0 / 65025.0));
    }
    return raw.r;
}

// View-space distance from a reversed-nothing [0, 1] depth buffer.
fn view_distance(depth: f32) -> f32 {
    let near = effects.depth.x;
    let far = effects.depth.y;
    if depth >= 1.0 {
        return far;
    }
    return near * far / max(far - depth * (far - near), 1e-6);
}

// The circle of confusion at a distance, in full-resolution pixels, signed: negative in front
// of the focus plane (the near field), positive behind it.
//
// The textbook lens formula: a point at distance d images to a circle of
// |A f (d - s)| / (d (s - f)) on the sensor, where A is the aperture diameter, f the focal
// length and s the focus distance. The sensor's height maps to the frame's height, which is
// what turns millimeters into pixels.
fn circle_of_confusion(distance: f32) -> f32 {
    let aperture = effects.lens.x;
    let focal = effects.lens.y;
    let focus = effects.lens.z * 1000.0;
    let sensor = max(effects.lens.w, 1e-3);
    let d = max(distance * 1000.0, focal + 1e-3);
    let mm = aperture * focal * (d - focus) / (d * max(focus - focal, 1e-3));
    let pixels = mm / sensor * effects.screen.w;
    return clamp(pixels, -effects.dof.x, effects.dof.x);
}

// ----- the circle of confusion, at half resolution ---------------------------------------

@fragment
fn fs_coc(in: VertexOut) -> @location(0) vec4<f32> {
    let color = textureSampleLevel(scene_texture, effects_sampler, in.uv, 0.0).rgb;
    let coc = circle_of_confusion(view_distance(effects_depth(in.uv)));
    // Half resolution, so the radius the gather walks is half of it too.
    return vec4<f32>(color, coc * 0.5);
}

// Points on a disk, spiralling out so that a tap count of any size covers it evenly.
fn disk_tap(index: f32, count: f32) -> vec2<f32> {
    let golden = 2.39996323;
    let angle = index * golden;
    let radius = sqrt((index + 0.5) / count);
    return vec2<f32>(cos(angle), sin(angle)) * radius;
}

// The gather: a disk of taps at the pixel's own radius, kept apart into a near field and a
// far one.
//
// The near field bleeds: a tap in front of the focus plane covers the pixel whenever its own
// circle reaches it, whether or not the pixel is blurred, which is what puts a soft edge on a
// foreground object instead of a hard one.
@fragment
fn fs_dof_gather(in: VertexOut) -> @location(0) vec4<f32> {
    // Taps are loaded, not sampled. The alpha of this buffer is a circle of confusion, and a
    // bilinear tap across the edge of a sharp object returns a circle half way between the
    // object and the background -- which is a circle no surface has, and is enough for a
    // sharp object to smear itself across the background behind it.
    let size = vec2<i32>(textureDimensions(source_texture));
    let base = vec2<i32>(in.uv * vec2<f32>(size));
    let centre = textureLoad(source_texture, clamp(base, vec2<i32>(0), size - 1), 0);
    let taps = max(effects.dof.z, 1.0);
    let radius = abs(centre.a);

    // The far field: a disk at this pixel's own radius. A tap counts where its own circle
    // reaches here -- not where this pixel's does -- so a sharp object in front of a blurred
    // background stays where it is instead of being smeared across it.
    var far_sum = vec3<f32>(0.0);
    var far_weight = 0.0;
    var i = 0.0;
    loop {
        if i >= taps {
            break;
        }
        let offset = disk_tap(i, taps);
        let at = clamp(base + vec2<i32>(offset * radius), vec2<i32>(0), size - 1);
        let tap = textureLoad(source_texture, at, 0);
        if tap.a >= 0.0 {
            let weight = step(length(offset) * radius, max(tap.a, 0.5));
            far_sum += tap.rgb * weight;
            far_weight += weight;
        }
        i += 1.0;
    }
    let far = select(centre.rgb, far_sum / max(far_weight, 1e-4), far_weight > 0.0);
    if effects.dof.y < 0.5 {
        return vec4<f32>(far, 0.0);
    }

    // The near field: a disk at the *largest* circle any near surface could have, because a
    // foreground object covers pixels that are themselves perfectly in focus -- and those
    // pixels have no radius of their own to go looking with. This is the near-field pass a
    // separate buffer would have done; it shares the taps instead.
    let search = max(effects.dof.x * 0.5, 1.0);
    var near_sum = vec3<f32>(0.0);
    var near_weight = 0.0;
    var covered = 0.0;
    var j = 0.0;
    loop {
        if j >= taps {
            break;
        }
        let offset = disk_tap(j, taps);
        let at = clamp(base + vec2<i32>(offset * search), vec2<i32>(0), size - 1);
        let tap = textureLoad(source_texture, at, 0);
        if tap.a < 0.0 {
            let weight = step(length(offset) * search, -tap.a);
            near_sum += tap.rgb * weight;
            near_weight += weight;
            covered += weight;
        }
        j += 1.0;
    }
    if near_weight <= 0.0 {
        return vec4<f32>(far, 0.0);
    }
    // How much of the disk the near field covered, which is how much of this pixel it is. A
    // small bright thing blurred over a wide disk is a dim wide thing, which is what it looks
    // like through a lens.
    let coverage = clamp(covered / taps, 0.0, 1.0);
    return vec4<f32>(mix(far, near_sum / near_weight, coverage), coverage);
}

// The Downlevel path: a separable blur whose radius follows the circle of confusion. No
// device without compute is going to spend thirty-two taps a pixel on a lens, and two passes
// of a line are the same picture at a distance.
@fragment
fn fs_dof_blur(in: VertexOut) -> @location(0) vec4<f32> {
    let size = vec2<i32>(textureDimensions(source_texture));
    let base = vec2<i32>(in.uv * vec2<f32>(size));
    let centre = textureLoad(source_texture, clamp(base, vec2<i32>(0), size - 1), 0);
    let direction = select(vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0), effects.dof.w > 0.5);
    let radius = abs(centre.a);
    let taps = max(effects.dof.z, 1.0);
    var sum = vec3<f32>(0.0);
    var weight = 0.0;
    var near = 0.0;
    var i = 0.0;
    loop {
        if i >= taps {
            break;
        }
        // Symmetric about the centre.
        let t = (i + 0.5) / taps * 2.0 - 1.0;
        let at = clamp(
            base + vec2<i32>(direction * t * max(radius, 1.0)),
            vec2<i32>(0),
            size - 1,
        );
        let tap = textureLoad(source_texture, at, 0);
        // The tap's own circle, for the same reason the gather uses it.
        let distance_px = abs(t) * max(radius, 1.0);
        let w = step(distance_px, max(abs(tap.a), 0.5));
        sum += tap.rgb * w;
        weight += w;
        if tap.a < 0.0 {
            near += step(distance_px, -tap.a);
        }
        i += 1.0;
    }
    let blurred = select(centre.rgb, sum / max(weight, 1e-4), weight > 0.0);
    // The second pass carries the circle through, so the composite still knows what to blend
    // by; the near coverage is what the first pass found and the second widens.
    return vec4<f32>(blurred, select(centre.a, near / taps, effects.dof.w > 0.5));
}

// Blends the blurred half-resolution field back into the sharp frame, by how far the pixel is
// from focus.
@fragment
fn fs_dof_composite(in: VertexOut) -> @location(0) vec4<f32> {
    let sharp = textureSampleLevel(scene_texture, effects_sampler, in.uv, 0.0);
    let blurred = textureSampleLevel(source_texture, effects_sampler, in.uv, 0.0);
    let coc = circle_of_confusion(view_distance(effects_depth(in.uv)));
    // One pixel of circle is a sharp pixel; the blend reaches full at two.
    let far = smoothstep(0.5, 2.0, abs(coc));
    // The near field covers this pixel whether or not the pixel itself is out of focus: that
    // is what a foreground object blurring over a sharp background looks like.
    let near = clamp(blurred.a * 2.0, 0.0, 1.0);
    let mixed = mix(sharp.rgb, blurred.rgb, max(far, near));
    return vec4<f32>(mixed, sharp.a);
}

// ----- motion blur -------------------------------------------------------------------------

// The velocity at a pixel, in pixels: the pre-pass writes it as an NDC delta.
fn velocity_pixels(uv: vec2<f32>) -> vec2<f32> {
    let texel = vec2<i32>(uv * effects.screen.zw);
    let ndc = textureLoad(velocity_texture, texel, 0).xy;
    let pixels = ndc * vec2<f32>(0.5, -0.5) * effects.screen.zw;
    let length_px = length(pixels);
    if length_px > effects.blur.z {
        return pixels * (effects.blur.z / length_px);
    }
    return pixels;
}

// The longest velocity in each tile.
@fragment
fn fs_tile_max(in: VertexOut) -> @location(0) vec4<f32> {
    let tile = max(effects.blur.w, 1.0);
    let base = floor(in.uv * effects.screen.zw / tile) * tile;
    var best = vec2<f32>(0.0);
    var best_length = 0.0;
    var y = 0.0;
    loop {
        if y >= tile {
            break;
        }
        var x = 0.0;
        loop {
            if x >= tile {
                break;
            }
            let uv = (base + vec2<f32>(x, y) + 0.5) * effects.screen.xy;
            let v = velocity_pixels(uv);
            let l = length(v);
            if l > best_length {
                best_length = l;
                best = v;
            }
            x += 1.0;
        }
        y += 1.0;
    }
    return vec4<f32>(best, best_length, 1.0);
}

// The longest velocity among a tile and its eight neighbours, so an object smears over the
// tiles it is about to cover as well as the ones it is on.
@fragment
fn fs_neighbour_max(in: VertexOut) -> @location(0) vec4<f32> {
    let size = vec2<f32>(textureDimensions(source_texture));
    let texel = 1.0 / size;
    var best = vec3<f32>(0.0);
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let uv = in.uv + vec2<f32>(f32(x), f32(y)) * texel;
            let tap = textureSampleLevel(source_texture, effects_sampler, uv, 0.0).xyz;
            if tap.z > best.z {
                best = tap;
            }
        }
    }
    return vec4<f32>(best, 1.0);
}

@fragment
fn fs_motion_blur(in: VertexOut) -> @location(0) vec4<f32> {
    let centre = textureSampleLevel(scene_texture, effects_sampler, in.uv, 0.0);
    // The neighbourhood's velocity decides how far to look; the pixel's own decides how much
    // of what is found belongs to it.
    let tile = textureSampleLevel(second_texture, effects_sampler, in.uv, 0.0).xyz;
    let shutter = clamp(effects.blur.x, 0.0, 1.0);
    let smear = tile.xy * shutter;
    if length(smear) < 0.5 {
        return centre;
    }
    let samples = max(effects.blur.y, 1.0);
    let own = velocity_pixels(in.uv) * shutter;
    var sum = centre.rgb;
    var weight = 1.0;
    var i = 1.0;
    loop {
        if i >= samples {
            break;
        }
        // Half the samples each way along the smear, so a moving edge blurs symmetrically.
        let t = (i / (samples - 1.0)) - 0.5;
        let offset = smear * t * effects.screen.xy;
        let uv = clamp(in.uv + offset, vec2<f32>(0.0), vec2<f32>(1.0));
        let tap = textureSampleLevel(scene_texture, effects_sampler, uv, 0.0).rgb;
        // A tap counts where something moved far enough to have reached here: either the tap
        // itself is moving, or this pixel is.
        let tap_velocity = length(velocity_pixels(uv) * shutter);
        let distance_px = length(smear * t);
        let w = clamp(max(tap_velocity, length(own)) - distance_px + 1.0, 0.0, 1.0);
        sum += tap * w;
        weight += w;
        i += 1.0;
    }
    return vec4<f32>(sum / weight, centre.a);
}

// ----- the debug views -----------------------------------------------------------------------

@fragment
fn fs_debug(in: VertexOut) -> @location(0) vec4<f32> {
    if effects.depth.w < 1.5 {
        // The circle of confusion: red behind the focus plane, blue in front, black at it.
        let coc = circle_of_confusion(view_distance(effects_depth(in.uv)));
        let t = clamp(abs(coc) / max(effects.dof.x, 1e-3), 0.0, 1.0);
        let tint = select(vec3<f32>(0.25, 0.5, 1.0), vec3<f32>(1.0, 0.45, 0.2), coc > 0.0);
        return vec4<f32>(tint * t, 1.0);
    }
    // The velocity: direction as hue-ish channels, length as brightness, in pixels a frame.
    let v = velocity_pixels(in.uv);
    let l = length(v);
    if l < 0.01 {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    let direction = v / l;
    let brightness = clamp(l / 32.0, 0.0, 1.0);
    return vec4<f32>(
        (direction.x * 0.5 + 0.5) * brightness,
        (direction.y * 0.5 + 0.5) * brightness,
        brightness * 0.35,
        1.0,
    );
}
