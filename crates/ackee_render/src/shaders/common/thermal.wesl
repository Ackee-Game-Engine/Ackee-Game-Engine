// What a thermal imager sees (thermal_view.rs, ADR 0159): how warm each surface looks, in place of
// its lit colour. A debug view as far as the passes are concerned (`DebugView::Thermal`),
// so nothing here runs in a frame without one.
//
// The target holds an apparent temperature in hundreds of kelvin from the air's, plus one, so it
// is never below zero; the composite makes the picture of it (post.wesl).

import package::common::frame::frame;
import package::common::lighting::{fog_at, shadow_factor};

// The view's code in `frame.debug.x`.
const THERMAL_VIEW: u32 = 29u;

// How much warmer than the air a bare black surface gets in full sun, in kelvin, and how much
// cooler one that faces a clear sky.
const SUN_KELVIN: f32 = 16.0;
const SKY_KELVIN: f32 = 4.0;
// Kelvin a metre the air cools with height.
const LAPSE: f32 = 0.0065;

// The signal a temperature `kelvin` over the air's is.
fn thermal_signal(kelvin: f32) -> f32 {
    return max(1.0 + kelvin * 0.01, 0.0);
}

// A surface's temperature, kelvin over the air's: what the sun has put into it and the sky taken
// out, by its colour, its metal and the way it faces, and what it makes itself (`heat`). `plant` is
// 1 for leaves, which the water they give off keeps near the air's whatever the sun does: a hull
// in front of a wood stands out from it.
fn thermal_kelvin(
    position: vec3<f32>,
    n: vec3<f32>,
    albedo: vec3<f32>,
    metallic: f32,
    heat: f32,
    plant: f32,
) -> f32 {
    let l = normalize(-frame.light_direction.xyz);
    let view_depth = dot(position - frame.camera_position.xyz, frame.camera_forward.xyz);
    let facing = max(dot(n, l), 0.0);
    let sunlight = min(dot(frame.light_color.rgb, vec3<f32>(0.2126, 0.7152, 0.0722)), 1.0);
    let sun = facing * sunlight * shadow_factor(position, n, facing, view_depth);
    let light = dot(albedo, vec3<f32>(0.2126, 0.7152, 0.0722));
    // Bare metal hardly glows by itself: it shows the cold sky it mirrors.
    let mirror = metallic * (0.35 + 0.65 * max(n.y, 0.0));
    var kelvin = SUN_KELVIN * (1.0 - 0.75 * light) * sun * (1.0 - 0.75 * plant)
        - SKY_KELVIN * max(n.y, 0.0)
        - 10.0 * mirror
        // What no two patches of ground or bark share: the materials' own contrast.
        + 5.0 * (0.35 - light)
        - LAPSE * (position.y - frame.camera_position.y);
    if heat != 0.0 {
        // Hottest where it is seen square on, as heat behind a plate is.
        let v = normalize(frame.camera_position.xyz - position);
        kelvin += heat * (0.7 + 0.3 * abs(dot(n, v))) * (1.0 - 0.2 * light);
    }
    return kelvin;
}

// The signal from a surface through the air in front of it. Long infrared goes through haze, fog
// and smoke that stop the eye: what a fog lets a hundredth of the light through still lets more
// than half of this.
fn thermal_air(clip_position: vec4<f32>, position: vec3<f32>, signal: f32) -> f32 {
    let offset = position - frame.camera_position.xyz;
    let seen = clamp(fog_at(clip_position, position, dot(offset, frame.camera_forward.xyz)).a, 0.0, 1.0);
    let through = pow(max(seen, 1e-6), 0.12) * exp(-length(offset) / 24000.0);
    return mix(1.0, signal, through);
}

// The heat a draw carries where its tint would be (`thermal_view::appearances`): none at 0, else from
// -1000 kelvin to 1000.
fn thermal_heat(share: f32) -> f32 {
    return select(0.0, (share - 0.5) * 2000.0, share > 0.0);
}

// A surface as the imager has it.
fn thermal_surface(
    clip_position: vec4<f32>,
    position: vec3<f32>,
    n: vec3<f32>,
    albedo: vec3<f32>,
    metallic: f32,
    heat: f32,
    plant: f32,
) -> vec3<f32> {
    let signal = thermal_signal(thermal_kelvin(position, n, albedo, metallic, heat, plant));
    return vec3<f32>(thermal_air(clip_position, position, signal));
}
