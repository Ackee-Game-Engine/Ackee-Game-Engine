// Foliage forward shader: instanced meshes (common/foliage.wgsl) shaded like any mesh with its
// material (common/forward_shading.wgsl: fs_main for lit materials, fs_masked for cutouts).
// Scaling is uniform, so rotating normals and tangents is enough.

import package::common::material;
import package::common::lighting;
import package::common::forward_shading::{MESHLET_NONE, VertexOut};
import package::common::foliage::{
    FoliageVertex, foliage, foliage_mesh_fade, foliage_world, rotate_by
};
import package::common::frame::frame;

@vertex
fn vs_foliage(v: FoliageVertex) -> VertexOut {
    let world = foliage_world(v, foliage.wind.z);
    var out: VertexOut;
    out.clip_position = frame.view_proj * vec4<f32>(world, 1.0);
    out.world_position = world;
    out.world_normal = rotate_by(v.rotation, v.normal);
    out.uv = v.uv;
    out.world_tangent = vec4<f32>(rotate_by(v.rotation, v.tangent.xyz), v.tangent.w);
    out.uv1 = v.uv1;
    out.meshlet = MESHLET_NONE;
    // Fading out where the layer's impostor fades in (impostor.rs): `lod_keeps` keeps the
    // cells the impostor leaves.
    out.fade = foliage_mesh_fade(v.placement.xyz);
    return out;
}
