// The wind round the camera (wind_volume.rs, Phase 53d): a 3D texture of the wind field on a
// lattice, xyz metres a second and w the gust, and the window that places it -- xyz the
// lattice's corner in world space and w the spacing, zero where there is no volume.
//
// The file that includes this declares `wind_volume` itself, at whatever group and binding its
// pass binds it at: the foliage layer's group, precipitation's, the particles', cloth's and
// hair's. The lookup is textureLoad and a trilinear blend by hand, so it needs no sampler and
// works in a vertex stage as in a compute one.

// WIND_VOLUME_CELLS in wind_volume.rs.
const WIND_VOLUME_CELLS: vec3<i32> = vec3<i32>(32, 8, 32);

// Whether a window holds a volume.
fn wind_volume_present(window: vec4<f32>) -> bool {
    return window.w > 0.0;
}

// The wind at a world point, the nearest edge outside the lattice. Only to be called where
// `wind_volume_present` holds.
fn wind_volume_sample(volume: texture_3d<f32>, window: vec4<f32>, point: vec3<f32>) -> vec4<f32> {
    let last = vec3<f32>(WIND_VOLUME_CELLS - vec3<i32>(1));
    let local = clamp((point - window.xyz) / window.w, vec3<f32>(0.0), last);
    let base = min(floor(local), last - vec3<f32>(1.0));
    let f = local - base;
    let c = vec3<i32>(base);
    // Texture order: x across, y down the rows, z the layers.
    let s000 = textureLoad(volume, c, 0);
    let s100 = textureLoad(volume, c + vec3<i32>(1, 0, 0), 0);
    let s010 = textureLoad(volume, c + vec3<i32>(0, 1, 0), 0);
    let s110 = textureLoad(volume, c + vec3<i32>(1, 1, 0), 0);
    let s001 = textureLoad(volume, c + vec3<i32>(0, 0, 1), 0);
    let s101 = textureLoad(volume, c + vec3<i32>(1, 0, 1), 0);
    let s011 = textureLoad(volume, c + vec3<i32>(0, 1, 1), 0);
    let s111 = textureLoad(volume, c + vec3<i32>(1, 1, 1), 0);
    let near = mix(mix(s000, s100, f.x), mix(s010, s110, f.x), f.y);
    let far = mix(mix(s001, s101, f.x), mix(s011, s111, f.x), f.y);
    return mix(near, far, f.z);
}
