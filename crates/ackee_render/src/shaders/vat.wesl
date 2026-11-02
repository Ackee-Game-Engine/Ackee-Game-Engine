// VAT forward shader: crowds of a baked mesh (common/vat.wgsl) shaded like any mesh with its
// material (common/forward_shading.wgsl: fs_main for lit materials, fs_masked for cutouts).
// The tangent is the mesh's own, turned and made square to the animated normal, which is close
// enough for a crowd.

import package::common::material;
import package::common::lighting;
import package::common::forward_shading::{MESHLET_NONE, VertexOut};
import package::common::vat::{VatVertex, rotate_by, vat_world, vat_world_normal};
import package::common::frame::frame;

@vertex
fn vs_vat(v: VatVertex) -> VertexOut {
    let world = vat_world(v);
    let normal = vat_world_normal(v);
    let tangent = rotate_by(v.rotation, v.tangent.xyz);
    var out: VertexOut;
    out.clip_position = frame.view_proj * vec4<f32>(world, 1.0);
    out.world_position = world;
    out.world_normal = normal;
    out.uv = v.uv;
    let square = tangent - normal * dot(normal, tangent);
    out.world_tangent = vec4<f32>(
        select(tangent, normalize(square), dot(square, square) > 1e-12),
        v.tangent.w,
    );
    out.uv1 = v.uv1;
    out.meshlet = MESHLET_NONE;
    // A member crossing to its impostor (Phase 67c) keeps that much of its dither.
    out.fade = 1.0 - v.frames.w;
    return out;
}
