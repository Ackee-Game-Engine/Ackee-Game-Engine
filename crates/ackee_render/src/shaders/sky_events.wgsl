// Sky events (sky_events.rs, Phase 53g): a rainbow, cirrus and a horizon band over the sky,
// and rain drops on the lens over the whole frame.

struct SkyEventsUniform {
    inv_view_proj: mat4x4<f32>,
    camera: vec4<f32>,
    // xyz: towards the sun; w: the rainbow
    sun: vec4<f32>,
    // rgb: the sun's colour; w: the cirrus
    sun_color: vec4<f32>,
    // x: the horizon band; y: the lens drops; z: seconds; w: width over height
    params: vec4<f32>,
    wind: vec4<f32>,
}

@group(0) @binding(0) var<uniform> events: SkyEventsUniform;
@group(0) @binding(1) var scene: texture_2d<f32>;
@group(0) @binding(2) var scene_sampler: sampler;

struct FullOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

// One triangle over the screen at the far plane.
@vertex
fn vs_full(@builtin(vertex_index) index: u32) -> FullOut {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    var out: FullOut;
    out.clip = vec4<f32>(uv * 2.0 - 1.0, 1.0, 1.0);
    out.uv = vec2<f32>(uv.x, 1.0 - uv.y);
    return out;
}

fn view_direction(uv: vec2<f32>) -> vec3<f32> {
    let ndc = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 1.0, 1.0);
    let world = events.inv_view_proj * ndc;
    return normalize(world.xyz / world.w - events.camera.xyz);
}

fn hash2(p: vec2<f32>) -> f32 {
    return fract(sin(dot(p, vec2<f32>(127.1, 311.7))) * 43758.5453);
}

fn value_noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = hash2(i);
    let b = hash2(i + vec2<f32>(1.0, 0.0));
    let c = hash2(i + vec2<f32>(0.0, 1.0));
    let d = hash2(i + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn fbm(p: vec2<f32>) -> f32 {
    var sum = 0.0;
    var amplitude = 0.5;
    var q = p;
    for (var i = 0; i < 5; i++) {
        sum += amplitude * value_noise(q);
        q = q * 2.03 + vec2<f32>(17.0, 31.0);
        amplitude *= 0.5;
    }
    return sum;
}

// A spectral colour from violet (0) to red (1).
fn spectrum(x: f32) -> vec3<f32> {
    let h = (1.0 - clamp(x, 0.0, 1.0)) * 0.78;
    let r = clamp(abs(h * 6.0 - 3.0) - 1.0, 0.0, 1.0);
    let g = clamp(2.0 - abs(h * 6.0 - 2.0), 0.0, 1.0);
    let b = clamp(2.0 - abs(h * 6.0 - 4.0), 0.0, 1.0);
    return vec3<f32>(r, g, b);
}

// A bow from `inner` to `outer` degrees off the anti-solar point, red outside unless reversed.
fn bow(angle: f32, inner: f32, outer: f32, reversed: bool) -> vec3<f32> {
    let t = (angle - inner) / (outer - inner);
    if t < 0.0 || t > 1.0 {
        return vec3<f32>(0.0);
    }
    let edge = sin(t * 3.14159265);
    let colour = select(spectrum(t), spectrum(1.0 - t), reversed);
    return colour * edge;
}

@fragment
fn fs_sky(in: FullOut) -> @location(0) vec4<f32> {
    let dir = view_direction(in.uv);
    var light = vec3<f32>(0.0);
    let sun_colour = events.sun_color.rgb;

    // The rainbow: 40.6 to 42.3 degrees from the point opposite the sun, and the fainter,
    // reversed secondary from 50 to 53.4, above the horizon.
    let rainbow = events.sun.w;
    if rainbow > 0.0 && dir.y > -0.01 {
        let anti = -normalize(events.sun.xyz);
        let angle = degrees(acos(clamp(dot(dir, anti), -1.0, 1.0)));
        let primary = bow(angle, 40.6, 42.3, false);
        let secondary = bow(angle, 50.0, 53.4, true) * 0.35;
        let horizon = smoothstep(-0.01, 0.05, dir.y);
        light += (primary + secondary) * sun_colour * rainbow * horizon * 0.25;
    }

    // Cirrus: streaks on a plane nine kilometres up, drawn out along the wind and drifting
    // with it.
    let cirrus = events.sun_color.w;
    if cirrus > 0.0 && dir.y > 0.02 {
        let wind = events.wind.xz;
        let along = select(vec2<f32>(1.0, 0.0), normalize(wind), length(wind) > 0.01);
        let across = vec2<f32>(-along.y, along.x);
        let p = dir.xz / dir.y * 9000.0 + wind * events.params.z * 2.0;
        let q = vec2<f32>(dot(p, along) / 5000.0, dot(p, across) / 600.0);
        let streak = smoothstep(0.55, 0.85, fbm(q)) * cirrus;
        let fade = smoothstep(0.02, 0.25, dir.y);
        light += (sun_colour * 0.5 + vec3<f32>(0.25)) * streak * fade * 0.6;
    }

    // The horizon band: cloud beyond where the deck is marched, a soft line round the sky.
    let band = events.params.x;
    if band > 0.0 && abs(dir.y) < 0.1 {
        let azimuth = atan2(dir.z, dir.x);
        let lumps = 0.6 + 0.4 * fbm(vec2<f32>(azimuth * 6.0, 3.0));
        let height = pow(1.0 - abs(dir.y) / 0.1, 3.0);
        light += (sun_colour * 0.35 + vec3<f32>(0.18)) * band * height * lumps * 0.5;
    }
    return vec4<f32>(light, 1.0);
}

// Rain on the lens: drops on a grid of cells that come and go, each refracting the frame
// upside down through itself.
@fragment
fn fs_drops(in: FullOut) -> @location(0) vec4<f32> {
    let amount = events.params.y;
    let aspect = events.params.w;
    let p = vec2<f32>(in.uv.x * aspect, in.uv.y);
    let cell_size = 0.09;
    let cell = floor(p / cell_size);
    var colour = vec3<f32>(0.0);
    var alpha = 0.0;
    for (var j = -1; j <= 1; j++) {
        for (var i = -1; i <= 1; i++) {
            let c = cell + vec2<f32>(f32(i), f32(j));
            let h = vec4<f32>(hash2(c), hash2(c + 7.1), hash2(c + 13.7), hash2(c + 29.3));
            if h.x > amount * 0.7 {
                continue;
            }
            // A drop lives a few seconds, its own phase, then another comes.
            let life = fract(events.params.z / (3.0 + 4.0 * h.y) + h.z);
            let radius = cell_size * (0.15 + 0.25 * h.w) * (1.0 - life * 0.3);
            // Older drops run a little down the lens.
            let centre = (c + 0.2 + 0.6 * vec2<f32>(h.y, h.z)) * cell_size + vec2<f32>(0.0, life * cell_size * 0.4);
            let d = distance(p, centre);
            if d >= radius {
                continue;
            }
            let k = 1.0 - d / radius;
            let fade = smoothstep(0.0, 0.1, life) * (1.0 - smoothstep(0.8, 1.0, life));
            // Upside down and shrunk through the drop.
            let offset = (p - centre) / radius;
            let through = vec2<f32>((centre.x - offset.x * radius * 2.5) / aspect, centre.y - offset.y * radius * 2.5);
            let seen = textureSampleLevel(scene, scene_sampler, clamp(through, vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb;
            let rim = smoothstep(0.0, 0.25, k);
            let a = rim * fade * 0.85;
            if a > alpha {
                alpha = a;
                colour = seen * 0.9 + vec3<f32>(pow(k, 8.0) * 0.4);
            }
        }
    }
    return vec4<f32>(colour, alpha);
}
