// voxel_scene: voxelizes one object's triangles into one cascade of the clipmap, a thread per
// triangle.
//
// Each triangle rasterizes along the axis it faces most, so its footprint on the other two is
// at most a voxel or so deep per column. A column counts as covered when the triangle overlaps
// its square at all (the edge tests are dilated by half a voxel), and the voxels it writes are
// the ones the triangle's plane passes through over that square. Writes are `atomicMax` on a
// packed value, so two surfaces sharing a voxel always leave the same one behind, whatever
// order the threads run in.

#include "common/voxel.wgsl"

// Floats per vertex in a mesh's vertex buffer (`Vertex` in renderer.rs).
const VERTEX_STRIDE: u32 = 14u;

struct VoxelObject {
    model: mat4x4<f32>,
    // rgb: the material's base color factor
    base_color: vec4<f32>,
    // rgb: the light the material emits
    emissive: vec4<f32>,
    // x: triangles in the mesh, y: the cascade to voxelize into, z: the mesh's first index and
    // w its first vertex in the buffers bound (Phase 33a: the arena's; zero for a mesh's own)
    counts: vec4<u32>,
};

@group(0) @binding(0) var<uniform> frame: VoxelFrame;
@group(0) @binding(1) var<uniform> object: VoxelObject;
@group(0) @binding(2) var<storage, read> vertices: array<f32>;
@group(0) @binding(3) var<storage, read> indices: array<u32>;
@group(0) @binding(4) var<storage, read_write> voxels: array<atomic<u32>>;

// A point with the dominant axis last, so the rasterizer always walks x and y.
fn project(p: vec3<f32>, axis: u32) -> vec3<f32> {
    if axis == 0u {
        return vec3<f32>(p.y, p.z, p.x);
    }
    if axis == 1u {
        return vec3<f32>(p.z, p.x, p.y);
    }
    return p;
}

// The inverse of `project`, on voxel coordinates.
fn unproject(p: vec3<i32>, axis: u32) -> vec3<i32> {
    if axis == 0u {
        return vec3<i32>(p.z, p.x, p.y);
    }
    if axis == 1u {
        return vec3<i32>(p.y, p.z, p.x);
    }
    return p;
}

// Whether a voxel column's square is on the inner side of the edge from `p` to `q`, dilated by
// half the square so that a triangle covers every column it touches.
fn inside_edge(p: vec2<f32>, q: vec2<f32>, winding: f32, center: vec2<f32>) -> bool {
    let edge = q - p;
    let to_center = center - p;
    let side = winding * (edge.x * to_center.y - edge.y * to_center.x);
    return side >= -0.5 * (abs(edge.x) + abs(edge.y));
}

// Where the triangle's plane crosses the column at `uv`, in voxels along the dominant axis.
fn plane_depth(corner: vec3<f32>, normal: vec3<f32>, uv: vec2<f32>) -> f32 {
    return corner.z - (normal.x * (uv.x - corner.x) + normal.y * (uv.y - corner.y)) / normal.z;
}

@compute @workgroup_size(64)
fn cs_voxelize(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= object.counts.x {
        return;
    }
    let cascade = object.counts.y;
    let origin = frame.cascades[cascade].xyz;
    let voxel_size = frame.cascades[cascade].w;
    // The triangle in voxels of this cascade, its minimum corner at the origin.
    var corners: array<vec3<f32>, 3>;
    for (var i = 0u; i < 3u; i++) {
        // Mesh-local indices, from where the mesh starts in the buffers bound (the arena's).
        let vertex = (object.counts.w + indices[object.counts.z + id.x * 3u + i]) * VERTEX_STRIDE;
        let local = vec3<f32>(vertices[vertex], vertices[vertex + 1u], vertices[vertex + 2u]);
        corners[i] = ((object.model * vec4<f32>(local, 1.0)).xyz - origin) / voxel_size;
    }
    let turn = cross(corners[1] - corners[0], corners[2] - corners[0]);
    let twice_area = length(turn);
    if twice_area < 1e-8 {
        return;
    }
    let normal = turn / twice_area;
    let facing = abs(normal);
    var axis = 0u;
    if facing.y >= facing.x && facing.y >= facing.z {
        axis = 1u;
    } else if facing.z >= facing.x {
        axis = 2u;
    }
    let a = project(corners[0], axis);
    let b = project(corners[1], axis);
    let c = project(corners[2], axis);
    let plane_normal = project(normal, axis);
    let last = f32(VOXEL_RESOLUTION);
    let smallest = min(a, min(b, c));
    let largest = max(a, max(b, c));
    // A triangle whose plane lies on a voxel boundary covers no whole voxel along the dominant
    // axis; it still belongs in the voxel it bounds, so that side grows to one.
    let bounds_low = vec3<f32>(floor(smallest.xy), floor(smallest.z));
    let bounds_high = vec3<f32>(ceil(largest.xy), max(ceil(largest.z), floor(smallest.z) + 1.0));
    if any(bounds_high <= vec3<f32>(0.0)) || any(bounds_low >= vec3<f32>(last)) {
        return;
    }
    let low = max(bounds_low, vec3<f32>(0.0));
    let high = min(bounds_high, vec3<f32>(last));
    let turning = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
    let winding = select(-1.0, 1.0, turning >= 0.0);
    let albedo = pack_voxel_albedo(object.base_color.rgb);
    let packed_normal = pack_voxel_normal(normal);
    let emissive = pack_voxel_emissive(object.emissive.rgb);
    for (var y = i32(low.y); y < i32(high.y); y++) {
        for (var x = i32(low.x); x < i32(high.x); x++) {
            let center = vec2<f32>(f32(x) + 0.5, f32(y) + 0.5);
            if !inside_edge(a.xy, b.xy, winding, center)
                || !inside_edge(b.xy, c.xy, winding, center)
                || !inside_edge(c.xy, a.xy, winding, center) {
                continue;
            }
            // The plane's depth over the column's four corners. The dominant axis holds the
            // largest part of the normal, so this spans two voxels at most.
            let square = vec2<f32>(f32(x), f32(y));
            var lowest = plane_depth(a, plane_normal, square);
            var highest = lowest;
            for (var offset = 1u; offset < 4u; offset++) {
                let at = square + vec2<f32>(f32(offset & 1u), f32(offset >> 1u));
                let depth = plane_depth(a, plane_normal, at);
                lowest = min(lowest, depth);
                highest = max(highest, depth);
            }
            let first = max(i32(floor(max(lowest, low.z))), i32(low.z));
            let beyond = min(i32(floor(min(highest, high.z))), i32(high.z) - 1);
            for (var z = first; z <= beyond; z++) {
                let coord = vec3<u32>(unproject(vec3<i32>(x, y, z), axis));
                let voxel = voxel_index(cascade, coord);
                atomicMax(&voxels[voxel_channel(VOXEL_ALBEDO, voxel)], albedo);
                atomicMax(&voxels[voxel_channel(VOXEL_NORMAL, voxel)], packed_normal);
                if emissive != 0u {
                    atomicMax(&voxels[voxel_channel(VOXEL_EMISSIVE, voxel)], emissive);
                }
            }
        }
    }
}
