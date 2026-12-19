// Impostors into the sun's shadow cascades (impostor.rs, Phase 51g): each billboard turned to
// face the light and showing the baked views nearest the light's direction, cut out where the
// baked coverage is under `impostor_cut`, at the depth the baked surface is at, so an impostor's shadow is
// its mesh's silhouette from the sun.

import package::common::foliage;
import package::common::impostor;
import package::common::impostor_draw::{
    ImpostorInstance, ImpostorOut, impostor_cut, impostor_surface, impostor_vertex_seen
};

struct Light {
    view_proj: mat4x4<f32>,
};

@group(0) @binding(0) var<uniform> light: Light;

@vertex
fn vs_impostor_shadow(@builtin(vertex_index) index: u32, instance: ImpostorInstance) -> ImpostorOut {
    // A cascade is orthographic: depth grows along one direction in the world, its third row,
    // and the light is the other way.
    let m = light.view_proj;
    let toward = -normalize(vec3<f32>(m[0].z, m[1].z, m[2].z));
    return impostor_vertex_seen(index, instance, m, toward);
}

@fragment
fn fs_impostor_shadow(in: ImpostorOut) -> @builtin(frag_depth) f32 {
    let surface = impostor_surface(in);
    if surface.coverage < impostor_cut() {
        discard;
    }
    return surface.depth;
}
