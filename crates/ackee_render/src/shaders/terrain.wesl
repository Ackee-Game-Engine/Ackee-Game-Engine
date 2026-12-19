// Terrain forward shader: CDLOD geometry (common/terrain.wgsl) shaded like a lit material from
// the splat layers' textures.
//
// - Each layer has albedo (height in alpha), normal and ORM textures in three arrays, repeating
//   every `1 / tiling.x` meters in world space.
// - Painted weights are sharpened by the layers' heights, so a layer shows first where its
//   height map is high (stones through sand) instead of fading evenly.
// - Steep ground is textured from the sides too (triplanar mapping), so cliffs don't smear.
//   The Downlevel tier fades that out beyond the nearest level of detail.
// - Low-frequency noise varies the brightness across the terrain to hide the tiling.
// The Full tier blends all eight layers; Downlevel the first four.

import package::common::lighting::{
    PI, aerial_haze, ambient_specular, apply_decals, dynamic_ambient, environment_light, fog_at,
    has_atmosphere, light_contribution, local_light_contribution, probe_ambient, shadow_factor,
    toon_direct, toon_lean, toon_on, toon_shadow_factor
};
import package::common::terrain::{
    TERRAIN_SAMPLES, TerrainVertex, terrain, terrain_albedo, terrain_ground, terrain_hole,
    terrain_layer_albedo,
    terrain_layer_roughness, terrain_layer_sampler, terrain_normal, terrain_normals, terrain_orm,
    terrain_point, terrain_sampler, terrain_splat
};
import package::common::frame::{
    cluster_light, cluster_of, cluster_range, frame, local_light, screen_occlusion
};
import package::common::surface_state::{
    snow_wrap, surface_exposure_debug, surface_wetness_debug, weather_surface, weathered_f0
};
import package::common::parameters::material_bias_gradient;
@if(TIER_FULL) import package::common::thermal::{THERMAL_VIEW, thermal_surface};

@if(TIER_FULL)
const SHADER_LAYERS: u32 = 8u;
@if(!TIER_FULL)
const SHADER_LAYERS: u32 = 4u;

// How much darker ground goes when it is wet. Terrain is soil, stone, sand and grass, all of
// which soak; a material says its own (`MaterialDesc::porosity`) and a terrain layer does not,
// because there is nothing on a terrain that a shower does not darken.
const TERRAIN_POROSITY: f32 = 0.5;

// Layers and projections weighing less than this are not sampled.
const MIN_LAYER_WEIGHT: f32 = 0.002;
const MIN_PROJECTION_WEIGHT: f32 = 0.05;

const KIND_ALBEDO: u32 = 0u;
const KIND_NORMAL: u32 = 1u;
const KIND_ORM: u32 = 2u;

struct TerrainOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_position: vec3<f32>,
    @location(1) cell: vec2<f32>,
    @location(2) @interpolate(flat) slot: u32,
};

@vertex
fn vs_terrain(v: TerrainVertex) -> TerrainOut {
    let point = terrain_point(v);
    var out: TerrainOut;
    out.clip_position = frame.view_proj * vec4<f32>(point.world, 1.0);
    out.world_position = point.world;
    out.cell = point.cell;
    out.slot = point.slot;
    return out;
}

// The painted weight of every layer under a position, summing to 1 (unpainted ground is the
// first layer).
fn splat_weights(slot: u32, cell: vec2<f32>) -> array<f32, 8> {
    let uv = (cell + 0.5) / f32(TERRAIN_SAMPLES);
    let first = textureSampleLevel(terrain_splat, terrain_sampler, uv, i32(slot * 2u), 0.0);
    var weights = array<f32, 8>(first.r, first.g, first.b, first.a, 0.0, 0.0, 0.0, 0.0);
    @if(TIER_FULL)
    let second = textureSampleLevel(terrain_splat, terrain_sampler, uv, i32(slot * 2u + 1u), 0.0);
    @if(TIER_FULL)
    weights[4] = second.r;
    @if(TIER_FULL)
    weights[5] = second.g;
    @if(TIER_FULL)
    weights[6] = second.b;
    @if(TIER_FULL)
    weights[7] = second.a;
    let layers = min(u32(terrain.params.w), SHADER_LAYERS);
    var total = 0.0;
    for (var i = 0u; i < 8u; i++) {
        if i >= layers {
            weights[i] = 0.0;
        }
        total += weights[i];
    }
    if total <= 0.0 {
        weights[0] = 1.0;
        total = 1.0;
    }
    for (var i = 0u; i < 8u; i++) {
        weights[i] /= total;
    }
    return weights;
}

// Where the three planar projections of a point sample, and how much each counts.
struct Projections {
    // X, Y and Z projections, summing to 1; zero for those not sampled.
    weights: vec3<f32>,
    uv_x: vec2<f32>,
    uv_y: vec2<f32>,
    uv_z: vec2<f32>,
    // Each uv's change per pixel, horizontally then vertically.
    dx_x: vec2<f32>,
    dy_x: vec2<f32>,
    dx_y: vec2<f32>,
    dy_y: vec2<f32>,
    dx_z: vec2<f32>,
    dy_z: vec2<f32>,
    // Which way the surface faces along each axis (±1).
    facing: vec3<f32>,
};

// The projections of `p` with derivatives `dx` and `dy`, for a surface with normal `n`. Image
// up is world up on the side projections and −Z (for ground facing up) on the top one, and
// each projection's tangent frame is right-handed around the axis it faces, so textures
// aren't mirrored. `side` scales the side projections (0 turns triplanar mapping off).
fn projections(p: vec3<f32>, dx: vec3<f32>, dy: vec3<f32>, n: vec3<f32>, side: f32) -> Projections {
    var pr: Projections;
    let s = select(vec3<f32>(-1.0), vec3<f32>(1.0), n >= vec3<f32>(0.0));
    pr.facing = s;
    var w = pow(abs(n), vec3<f32>(4.0));
    w = vec3<f32>(w.x * side, w.y + 1e-5, w.z * side);
    w /= w.x + w.y + w.z;
    w = select(w, vec3<f32>(0.0), w < vec3<f32>(MIN_PROJECTION_WEIGHT));
    pr.weights = w / (w.x + w.y + w.z);
    pr.uv_x = vec2<f32>(-s.x * p.z, -p.y);
    pr.dx_x = vec2<f32>(-s.x * dx.z, -dx.y);
    pr.dy_x = vec2<f32>(-s.x * dy.z, -dy.y);
    pr.uv_y = vec2<f32>(p.x, s.y * p.z);
    pr.dx_y = vec2<f32>(dx.x, s.y * dx.z);
    pr.dy_y = vec2<f32>(dy.x, s.y * dy.z);
    pr.uv_z = vec2<f32>(s.z * p.x, -p.y);
    pr.dx_z = vec2<f32>(s.z * dx.x, -dx.y);
    pr.dy_z = vec2<f32>(s.z * dy.x, -dy.y);
    return pr;
}

fn layer_texel(kind: u32, uv: vec2<f32>, layer: u32, dx_in: vec2<f32>, dy_in: vec2<f32>) -> vec4<f32> {
    // Moved by the engine's mip bias, as every material's maps are (common/parameters.wgsl).
    let dx = material_bias_gradient(dx_in);
    let dy = material_bias_gradient(dy_in);
    switch kind {
        case 0u: {
            return textureSampleGrad(terrain_albedo, terrain_layer_sampler, uv, i32(layer), dx, dy);
        }
        case 1u: {
            return textureSampleGrad(terrain_normals, terrain_layer_sampler, uv, i32(layer), dx, dy);
        }
        default: {
            return textureSampleGrad(terrain_orm, terrain_layer_sampler, uv, i32(layer), dx, dy);
        }
    }
}

// A layer's texels of one kind through each projection (zero for projections not sampled).
// Explicit gradients keep sampling inside branches valid.
fn project(kind: u32, pr: Projections, layer: u32, scale: f32) -> array<vec4<f32>, 3> {
    let tiling = terrain.layers[layer].tiling.x * scale;
    // Laid larger, a layer is read a little softer, or its grain would show as a grid far off.
    let soft = tiling * select(1.0, 3.2, scale < 1.0);
    var texels = array<vec4<f32>, 3>(vec4<f32>(0.0), vec4<f32>(0.0), vec4<f32>(0.0));
    if pr.weights.x > 0.0 {
        texels[0] = layer_texel(kind, pr.uv_x * tiling, layer, pr.dx_x * soft, pr.dy_x * soft);
    }
    if pr.weights.y > 0.0 {
        texels[1] = layer_texel(kind, pr.uv_y * tiling, layer, pr.dx_y * soft, pr.dy_y * soft);
    }
    if pr.weights.z > 0.0 {
        texels[2] = layer_texel(kind, pr.uv_z * tiling, layer, pr.dx_z * soft, pr.dy_z * soft);
    }
    return texels;
}

// A layer's texels of one kind at a distance: as they are laid near to hand, and larger far off,
// where a repeat every few metres would be a pattern and its mips a flat colour. `far` is how
// much of the larger laying shows (0 to 1).
fn layer_sample(kind: u32, pr: Projections, layer: u32, far: f32) -> array<vec4<f32>, 3> {
    if far <= 0.0 {
        return project(kind, pr, layer, 1.0);
    }
    let large = project(kind, pr, layer, 1.0 / terrain.material.w);
    if far >= 1.0 {
        return large;
    }
    let near = project(kind, pr, layer, 1.0);
    return array<vec4<f32>, 3>(
        mix(near[0], large[0], far),
        mix(near[1], large[1], far),
        mix(near[2], large[2], far),
    );
}

fn blend(pr: Projections, texels: array<vec4<f32>, 3>) -> vec4<f32> {
    return texels[0] * pr.weights.x + texels[1] * pr.weights.y + texels[2] * pr.weights.z;
}

// How a layer's normal map tilts the surface: the tangent-space X and Y of each projection
// along that projection's tangent and bitangent, blended.
fn normal_offset(pr: Projections, texels: array<vec4<f32>, 3>, scale: f32) -> vec3<f32> {
    let s = pr.facing;
    let x = (texels[0].xy * 2.0 - 1.0) * scale;
    let y = (texels[1].xy * 2.0 - 1.0) * scale;
    let z = (texels[2].xy * 2.0 - 1.0) * scale;
    let from_x = vec3<f32>(0.0, x.y, -s.x * x.x);
    let from_y = vec3<f32>(y.x, 0.0, -s.y * y.y);
    let from_z = vec3<f32>(s.z * z.x, z.y, 0.0);
    return from_x * pr.weights.x + from_y * pr.weights.y + from_z * pr.weights.z;
}

// A hash of a lattice point in [0, 1], in integer arithmetic so every GPU agrees.
fn lattice_hash(p: vec2<i32>) -> f32 {
    var h = (bitcast<u32>(p.x) * 0x8da6b343u) ^ (bitcast<u32>(p.y) * 0xd8163841u);
    h = (h ^ (h >> 15u)) * 0x2c1b3c6du;
    h = h ^ (h >> 12u);
    return f32(h & 0xffffu) / 65535.0;
}

fn value_noise(p: vec2<f32>) -> f32 {
    let base = floor(p);
    let f = p - base;
    let c = vec2<i32>(base);
    let u = f * f * (3.0 - 2.0 * f);
    let a = lattice_hash(c);
    let b = lattice_hash(c + vec2<i32>(1, 0));
    let d = lattice_hash(c + vec2<i32>(0, 1));
    let e = lattice_hash(c + vec2<i32>(1, 1));
    return mix(mix(a, b, u.x), mix(d, e, u.x), u.y);
}

// The tangent and bitangent a decal's normal map is read along on the ground. A height field
// has no vertex tangents, so they are world X and -Z made perpendicular to the ground's
// normal: on ground facing up, exactly the frame the top projection reads the layers' normal
// maps in (`normal_offset`), so a decal's relief and the ground's lean the same way. Ground
// facing straight along X, where X has nothing perpendicular left, takes the X projection's
// frame instead.
@if(TIER_FULL)
fn decal_tangent_frame(n: vec3<f32>) -> array<vec3<f32>, 2> {
    var tangent = vec3<f32>(1.0, 0.0, 0.0) - n * n.x;
    if dot(tangent, tangent) < 1e-4 {
        tangent = vec3<f32>(0.0, 0.0, select(1.0, -1.0, n.x >= 0.0));
    }
    tangent = normalize(tangent);
    return array<vec3<f32>, 2>(tangent, cross(n, tangent));
}

@fragment
fn fs_terrain(in: TerrainOut) -> @location(0) vec4<f32> {
    let position = in.world_position;
    // Derivatives before anything that can discard.
    let dx = dpdx(position);
    let dy = dpdy(position);
    if terrain_hole(in.slot, in.cell) {
        discard;
    }
    let geometry_normal = terrain_normal(in.slot, in.cell);
    let weights = splat_weights(in.slot, in.cell);

    @if(TIER_FULL)
    let side = 1.0;
    @if(!TIER_FULL)
    let fade_end = terrain.material.z;
    @if(!TIER_FULL)
    let side = 1.0 - smoothstep(fade_end * 0.75, fade_end, distance(position, frame.camera_position.xyz));
    let pr = projections(position, dx, dy, geometry_normal, side);

    // How much of the layers is laid large (`layer_sample`): none underfoot, all of it where a
    // repeat is a few pixels.
    var far = 0.0;
    if terrain.material.w > 1.0 {
        let reach = distance(position, frame.camera_position.xyz);
        // The band between is the one place both are read, so it is short.
        far = smoothstep(30.0, 58.0, reach);
    }

    // Albedo first: its alpha is the height the layers blend by.
    var albedos = array<vec4<f32>, 8>();
    var blended = array<f32, 8>();
    var top = 0.0;
    for (var i = 0u; i < SHADER_LAYERS; i++) {
        if weights[i] < MIN_LAYER_WEIGHT {
            continue;
        }
        albedos[i] = blend(pr, layer_sample(KIND_ALBEDO, pr, i, far));
        blended[i] = albedos[i].a + weights[i];
        top = max(top, blended[i]);
    }
    let depth = terrain.material.x;
    var total = 0.0;
    for (var i = 0u; i < SHADER_LAYERS; i++) {
        if weights[i] < MIN_LAYER_WEIGHT {
            blended[i] = 0.0;
        } else {
            blended[i] = max(blended[i] - (top - depth), 0.0);
        }
        total += blended[i];
    }

    var albedo = vec3<f32>(0.0);
    var orm = vec3<f32>(0.0);
    var offset = vec3<f32>(0.0);
    for (var i = 0u; i < SHADER_LAYERS; i++) {
        if blended[i] <= 0.0 {
            continue;
        }
        let w = blended[i] / total;
        let layer = terrain.layers[i];
        albedo += albedos[i].rgb * terrain_layer_albedo(layer) * w;
        let texel = blend(pr, layer_sample(KIND_ORM, pr, i, far));
        orm += vec3<f32>(texel.r, texel.g * terrain_layer_roughness(layer), texel.b) * w;
        offset += normal_offset(pr, layer_sample(KIND_NORMAL, pr, i, far), layer.tiling.y) * w;
    }
    if terrain.material.y > 0.0 {
        let macro_noise = value_noise(position.xz / 47.0) * 0.6 + value_noise(position.xz / 173.0 + 31.7) * 0.4;
        albedo *= mix(1.0, 0.7 + 0.6 * macro_noise, terrain.material.y);
    }
    // The ground map: colour a field or a hillside across, and the shade of what stands on it.
    var ground_shade = 1.0;
    if terrain.ground.z > 0.0 {
        let uv = (position.xz - terrain.ground.xy) * terrain.ground.zw;
        let ground = textureSampleLevel(terrain_ground, terrain_sampler, uv, 0.0);
        albedo *= ground.rgb * 2.0;
        ground_shade = ground.a;
    }
    var painted_normal = normalize(geometry_normal + offset);
    var surface_roughness = max(orm.g, 0.04);
    var surface_metallic = orm.b;

    // The decals whose box holds this point, painted onto the ground the way the forward
    // shader paints them onto a mesh (`common/forward_shading.wgsl`): after the layers have
    // made the surface and before the weather lies on top of it, so a tyre track fills with
    // rain like the mud around it. The decals are clustered, so where none is near the loop is
    // empty and the surface goes through untouched.
    @if(TIER_FULL)
    if frame.light_counts.z > 0u {
        let frame_axes = decal_tangent_frame(geometry_normal);
        let decalled = apply_decals(
            in.clip_position,
            position,
            geometry_normal,
            frame_axes[0],
            frame_axes[1],
            vec4<f32>(albedo, 1.0),
            surface_roughness,
            surface_metallic,
            painted_normal,
        );
        albedo = decalled.albedo.rgb;
        surface_roughness = decalled.roughness;
        surface_metallic = decalled.metallic;
        painted_normal = decalled.normal;
    }

    // The weather over the painted layers: a virtual layer, and not one of the eight a terrain
    // paints. Wet darkens the ground by its porosity and polishes it, the cooked hollows fill
    // with water as the wetness rises, and the snow lies on top of whatever that left --
    // shaped by the up-facing normal, so a cliff stays bare while the flat ground goes white.
    // The vertex stage has already pressed the tracks into it (`common/terrain.wgsl`); here
    // they only tilt the normal at their edges.
    let v = normalize(frame.camera_position.xyz - position);
    let l = normalize(-frame.light_direction.xyz);
    let weather = weather_surface(
        position,
        geometry_normal,
        painted_normal,
        albedo,
        surface_roughness,
        surface_metallic,
        v,
        l,
        TERRAIN_POROSITY,
        1.0,
    );
    albedo = weather.albedo;
    let n = weather.normal;

    switch frame.debug.x {
        case 0u: {}
        case 24u, 25u: {
            albedo = vec3<f32>(0.5);
        }
        case 2u: {
            return vec4<f32>(n * 0.5 + 0.5, 1.0);
        }
        case 21u: {
            return vec4<f32>(surface_exposure_debug(position), 1.0);
        }
        case 22u: {
            return vec4<f32>(surface_wetness_debug(position), 1.0);
        }
        @if(TIER_FULL)
        case THERMAL_VIEW: {
            let seen = thermal_surface(in.clip_position, position, n, albedo, 0.0, 0.0, 0.0);
            return vec4<f32>(seen, 1.0);
        }
        default: {
            return vec4<f32>(albedo, 1.0);
        }
    }
    let occlusion = orm.r * screen_occlusion(in.clip_position) * ground_shade;
    let roughness = weather.roughness;
    let metallic = weather.metallic;
    let n_dot_l = max(dot(geometry_normal, l), 0.0);
    let view_depth = dot(position - frame.camera_position.xyz, frame.camera_forward.xyz);
    let f0 = weathered_f0(mix(vec3<f32>(0.04 * terrain.camera.w), albedo, metallic), weather);
    var direct: vec3<f32>;
    if toon_on() {
        // The scene's toon shading, as the meshes on the ground take it (`toon_direct` in
        // common/lighting.wgsl), with the shadow looked up and believed the way theirs is. The
        // lean is between the height field's normal and the triangle of it that was drawn.
        let lean = toon_lean(cross(dx, dy), geometry_normal);
        let shadow = toon_shadow_factor(position, geometry_normal, n_dot_l, view_depth);
        direct = toon_direct(
            in.clip_position,
            position,
            n,
            v,
            albedo,
            metallic,
            roughness,
            vec3<f32>(shadow),
            geometry_normal,
            lean,
        );
    } else {
        // Past the last cascade nothing casts, so a wood stands on open ground there: what the
        // ground map says of its shade takes over as the cascades end.
        let reach = frame.cascade_params[max(u32(frame.shadow_params.y), 1u) - 1u].x;
        let beyond = smoothstep(reach * 0.75, reach, view_depth);
        direct = light_contribution(n, v, l, frame.light_color.rgb, albedo, metallic, roughness, f0)
            * shadow_factor(position, geometry_normal, n_dot_l, view_depth)
            * mix(1.0, ground_shade, beyond);
        for (var i = 0u; i < frame.light_counts.x; i++) {
            direct += light_contribution(n, v, normalize(-frame.extra_directions[i].xyz), frame.extra_colors[i].rgb, albedo, metallic, roughness, f0);
        }
    }
    if frame.light_counts.y > 0u && !toon_on() {
        let range = cluster_range(cluster_of(in.clip_position, position));
        for (var i = 0u; i < range.y; i++) {
            let light = local_light(cluster_light(range.x + i));
            direct += local_light_contribution(light, position, n, v, albedo, metallic, roughness, f0);
        }
    }
    var ambient: vec3<f32>;
    if frame.probe_min.w > 0.0 {
        ambient = probe_ambient(in.clip_position, position, n, v, albedo, metallic, roughness, f0);
    } else if frame.environment.x > 0.0 || has_atmosphere() {
        ambient = environment_light(in.clip_position, position, n, v, albedo, metallic, roughness, f0);
    } else {
        let sky = 0.6 + 0.4 * n.y;
        ambient = frame.ambient_color.rgb * sky * albedo * (1.0 - 0.5 * metallic)
            + ambient_specular(in.clip_position, position, n, v, roughness, f0);
    }
    // The dynamic probes, where they reach, over whichever of those answered.
    ambient = dynamic_ambient(ambient, in.clip_position, position, n, v, albedo, metallic, roughness, f0) * occlusion;
    // The air in front of the ground: the fog near to hand, and the atmosphere's haze over
    // the kilometres beyond it. A distant ridge is made of these two and nothing else.
    var colour = direct * PI + ambient;
    if weather.snow > 0.0 {
        colour += snow_wrap(n, l, frame.light_color.rgb, weather.snow)
            * shadow_factor(position, geometry_normal, n_dot_l, view_depth);
        colour += frame.light_color.rgb * weather.sparkle;
    }
    let haze = aerial_haze(in.clip_position, view_depth);
    colour = colour * haze.a + haze.rgb;
    let fog = fog_at(in.clip_position, position, view_depth);
    colour = colour * fog.a + fog.rgb;
    return vec4<f32>(colour, 1.0);
}
