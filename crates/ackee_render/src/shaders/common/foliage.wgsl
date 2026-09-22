// Foliage instances (foliage.rs), shared by the foliage forward, shadow and motion shaders: the
// layer's wind (group 2) and where an instance's vertices land.

struct FoliageLayer {
    // x: sway in meters per meter of height -- the layer's own strength, already scaled by how
    // hard the frame's wind is blowing and how it is gusting (foliage.rs) -- y: sways per
    // second, z: this frame's time and w: last frame's time, in seconds
    wind: vec4<f32>,
    // xz: the direction the wind blows (unit length), which is the frame's wind
    direction: vec4<f32>,
};

@group(2) @binding(0) var<uniform> foliage: FoliageLayer;

struct FoliageVertex {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    // xyz: tangent, w: bitangent sign
    @location(5) tangent: vec4<f32>,
    @location(6) uv1: vec2<f32>,
    // xyz: the instance's base in world space, w: its scale
    @location(7) placement: vec4<f32>,
    // The instance's rotation, a unit quaternion (xyz, w)
    @location(8) rotation: vec4<f32>,
};

fn rotate_by(q: vec4<f32>, v: vec3<f32>) -> vec3<f32> {
    let t = 2.0 * cross(q.xyz, v);
    return v + q.w * t + cross(q.xyz, t);
}

// A vertex's world position at `seconds`: scaled, turned and moved onto its instance, with
// everything above the base swaying along the wind, more the higher it is. Each instance's
// phase comes from where it stands, so neighbours don't sway in lockstep.
fn foliage_world(v: FoliageVertex, seconds: f32) -> vec3<f32> {
    let scale = v.placement.w;
    let local = rotate_by(v.rotation, v.position * scale);
    let height = max(v.position.y * scale, 0.0);
    let phase = dot(v.placement.xz, vec2<f32>(0.37, 0.23));
    let sway = sin(seconds * foliage.wind.y * 6.2831855 + phase) * foliage.wind.x * height;
    return v.placement.xyz + local + vec3<f32>(foliage.direction.x, 0.0, foliage.direction.z) * sway;
}
