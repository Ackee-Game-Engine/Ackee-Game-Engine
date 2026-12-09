// The skybox: a fullscreen triangle at the far plane, sampling the environment cube map along
// each pixel's view direction.
//
// Phase 50 gave it two skies and a ground:
//   - Two sides, `a` and `b`, and how far a blend has come from one to the other: a sky blend
//     draws both and mixes them, so a blend never re-uploads a backdrop.
//   - Each side's tint, which the cook leaves to the renderer.
//   - Each side's ground (50c): the lower half of a photograph projected onto a plane at the
//     height it was taken from, inside a dome or a wall, as Unreal's HDRI Backdrop does. A
//     camera at the capture point sees the image exactly as it is; one that walks away sees
//     the ground move under it as ground does.
//   - On the Full tier, the scene's shadows on that ground, from the frame's own cascades (the
//     frame group is bound beside this one, as the fog's is). The Downlevel tier projects the
//     ground and draws no shadows on it.

@if(TIER_FULL) import package::common::lighting::{sh_irradiance, shadow_factor};
@if(TIER_FULL) import package::common::frame::frame;

struct BackdropSide {
    // rgb: the tint, w: 1 when this side has a sky
    tint: vec4<f32>,
    // xyz: the ground's origin (the point under the camera that took the image), w: how far
    // it reaches (0: no ground)
    ground: vec4<f32>,
    // x: the capture height above the ground, y: how far before the radius the shadows fade,
    // z: how dark the shadows are, w: 1 for a dome, 2 for a wall
    shape: vec4<f32>,
};

struct Backdrop {
    inverse_view_proj: mat4x4<f32>,
    // xyz: camera position, w: intensity
    camera: vec4<f32>,
    // xy: one over the frame's width and height, z: 1 when there is fog to look through,
    // w: the sky's rotation around +Y in radians (Phase 50)
    fog: vec4<f32>,
    // x: how far a blend has come from `a` to `b` (0 draws `a` alone), y: the backdrops' last
    // mip (a's), z: b's, w: texels across a's top face
    blend: vec4<f32>,
    // x: texels across b's top face
    sizes: vec4<f32>,
    a: BackdropSide,
    b: BackdropSide,
    // Where the camera sees what this view draws, 0 to 1 across the frame: the camera's is
    // this view's times xy plus zw. (1, 1, 0, 0) for the camera; a scope's lens (scope.rs)
    // reads the camera's fog through it.
    remap: vec4<f32>,
};

// The frame group (lights, shadows, the environment's harmonics) is group 0 here, for the
// shadows on the projected ground.
@if(TIER_FULL)
@group(1) @binding(0) var<uniform> backdrop: Backdrop;
@if(TIER_FULL)
@group(1) @binding(1) var backdrop_a: texture_cube<f32>;
@if(TIER_FULL)
@group(1) @binding(2) var backdrop_sampler: sampler;
@if(TIER_FULL)
@group(1) @binding(3) var backdrop_fog: texture_3d<f32>;
@if(TIER_FULL)
@group(1) @binding(4) var backdrop_b: texture_cube<f32>;
@if(!TIER_FULL)
@group(0) @binding(0) var<uniform> backdrop: Backdrop;
@if(!TIER_FULL)
@group(0) @binding(1) var backdrop_a: texture_cube<f32>;
@if(!TIER_FULL)
@group(0) @binding(2) var backdrop_sampler: sampler;
// The volumetric fog, integrated along the view (fog.wgsl). The sky is at infinity, so it is
// read at the far end of the froxels -- everything the air between here and there did.
@if(!TIER_FULL)
@group(0) @binding(3) var backdrop_fog: texture_3d<f32>;
@if(!TIER_FULL)
@group(0) @binding(4) var backdrop_b: texture_cube<f32>;

struct SkyOut {
    @builtin(position) position: vec4<f32>,
    @location(0) ndc: vec2<f32>,
};

@vertex
fn vs_sky(@builtin(vertex_index) index: u32) -> SkyOut {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    let ndc = uv * 2.0 - 1.0;
    var out: SkyOut;
    // Depth 1: behind everything drawn before it.
    out.position = vec4<f32>(ndc.x, -ndc.y, 1.0, 1.0);
    out.ndc = vec2<f32>(ndc.x, -ndc.y);
    return out;
}

// Where along `view` from the camera a side's backdrop is read, and whether that is the
// projected ground: xyz the direction to sample, w 1 on the ground (0 elsewhere). Without a
// ground it is the view itself.
struct BackdropHit {
    direction: vec3<f32>,
    // The point the ray met, on the ground or the dome.
    point: vec3<f32>,
    // 1 on the ground, faded to 0 over the shadows' fade; 0 on the dome.
    ground: f32,
};

fn backdrop_ray(view: vec3<f32>, camera: vec3<f32>, side: BackdropSide) -> BackdropHit {
    var ray: BackdropHit;
    ray.direction = view;
    ray.point = camera;
    ray.ground = 0.0;
    let radius = side.ground.w;
    if radius <= 0.0 {
        return ray;
    }
    let origin = side.ground.xyz;
    // The photograph was taken from here, so every point it shows is seen from here.
    let centre = origin + vec3<f32>(0.0, side.shape.x, 0.0);
    // The ground plane, out to the radius.
    if view.y < 0.0 && camera.y > origin.y {
        let t = (origin.y - camera.y) / view.y;
        let p = camera + view * t;
        let r = length(p.xz - origin.xz);
        if r <= radius {
            ray.direction = normalize(p - centre);
            ray.point = p;
            ray.ground = 1.0 - smoothstep(radius - side.shape.y, radius, r);
            return ray;
        }
    }
    // The dome, or the wall: where the ray leaves it.
    let o = camera - origin;
    var t = -1.0;
    if side.shape.w < 1.5 {
        let b = dot(o, view);
        let c = dot(o, o) - radius * radius;
        let disc = b * b - c;
        if disc >= 0.0 {
            t = -b + sqrt(disc);
        }
    } else {
        let a = dot(view.xz, view.xz);
        if a > 1e-8 {
            let b = dot(o.xz, view.xz);
            let c = dot(o.xz, o.xz) - radius * radius;
            let disc = b * b - a * c;
            if disc >= 0.0 {
                t = (-b + sqrt(disc)) / a;
            }
        }
    }
    if t > 0.0 {
        let p = camera + view * t;
        ray.direction = normalize(p - centre);
        ray.point = p;
    }
    return ray;
}

// A direction as the backdrop's cube map is laid out: turned by the sky's rotation.
fn turned(d: vec3<f32>) -> vec3<f32> {
    let c = cos(backdrop.fog.w);
    let s = sin(backdrop.fog.w);
    return vec3<f32>(c * d.x + s * d.z, d.y, c * d.z - s * d.x);
}

// The mip of a backdrop of `size` texels a face whose texels are as wide as this pixel. A
// texel at a face's centre is a quarter turn over `size`; past the last mip it is the last.
fn backdrop_lod(pixel_angle: f32, size: f32, last: f32) -> f32 {
    if last <= 0.0 {
        return 0.0;
    }
    let texel_angle = 1.5707963 / max(size, 1.0);
    return clamp(log2(max(pixel_angle / texel_angle, 1e-6)), 0.0, last);
}

fn sky_luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

// What the scene's shadows leave of the ground's light at `point`, on the Full tier: the
// sun's share of the ground's light is taken away where the cascades say it is blocked, so a
// shadow on the photograph's ground is as deep as a shadow on real ground lit by this backdrop.
fn ground_shadow(point: vec3<f32>, strength: f32) -> f32 {
    @if(TIER_FULL)
    if strength <= 0.0 || frame.shadow_params.x <= 0.0 {
        return 1.0;
    }
    @if(TIER_FULL)
    let to_sun = -frame.light_direction.xyz;
    @if(TIER_FULL)
    let n_dot_l = max(to_sun.y, 0.0);
    @if(TIER_FULL)
    if n_dot_l <= 0.0 {
        return 1.0;
    }
    @if(TIER_FULL)
    let depth = dot(point - frame.camera_position.xyz, frame.camera_forward.xyz);
    @if(TIER_FULL)
    let visible = shadow_factor(point, vec3<f32>(0.0, 1.0, 0.0), n_dot_l, depth);
    @if(TIER_FULL)
    let from_sun = sky_luma(frame.light_color.rgb) * n_dot_l;
    @if(TIER_FULL)
    let from_sky = sky_luma(max(sh_irradiance(vec3<f32>(0.0, 1.0, 0.0)), vec3<f32>(0.0)))
        * 3.14159265 * max(frame.environment.x, 0.0);
    @if(TIER_FULL)
    let share = from_sun / max(from_sun + from_sky, 1e-6);
    @if(TIER_FULL)
    return 1.0 - strength * share * (1.0 - visible);
    @if(!TIER_FULL)
    return 1.0;
}

@fragment
fn fs_sky(in: SkyOut) -> @location(0) vec4<f32> {
    let far = backdrop.inverse_view_proj * vec4<f32>(in.ndc, 1.0, 1.0);
    let direction = normalize(far.xyz / far.w - backdrop.camera.xyz);
    // How wide this pixel is, in radians, for the backdrops' mips: taken before any branch,
    // as derivatives must be.
    let pixel_angle = max(length(dpdx(direction)), length(dpdy(direction)));
    let camera = backdrop.camera.xyz;

    let ray_a = backdrop_ray(direction, camera, backdrop.a);
    let lod_a = backdrop_lod(pixel_angle, backdrop.blend.w, backdrop.blend.y);
    var radiance = textureSampleLevel(backdrop_a, backdrop_sampler, turned(ray_a.direction), lod_a).rgb
        * backdrop.a.tint.rgb;
    if ray_a.ground > 0.0 {
        radiance *= ground_shadow(ray_a.point, backdrop.a.shape.z * ray_a.ground);
    }
    if backdrop.blend.x > 0.0 {
        let ray_b = backdrop_ray(direction, camera, backdrop.b);
        let lod_b = backdrop_lod(pixel_angle, backdrop.sizes.x, backdrop.blend.z);
        var b = textureSampleLevel(backdrop_b, backdrop_sampler, turned(ray_b.direction), lod_b).rgb
            * backdrop.b.tint.rgb;
        if ray_b.ground > 0.0 {
            b *= ground_shadow(ray_b.point, backdrop.b.shape.z * ray_b.ground);
        }
        radiance = mix(radiance, b, backdrop.blend.x);
    }
    var colour = radiance * backdrop.camera.w;
    if backdrop.fog.z > 0.0 {
        let uv = in.position.xy * backdrop.fog.xy * backdrop.remap.xy + backdrop.remap.zw;
        let fog = textureSampleLevel(backdrop_fog, backdrop_sampler, vec3<f32>(uv, 1.0), 0.0);
        colour = colour * fog.a + fog.rgb;
    }
    return vec4<f32>(colour, 1.0);
}
