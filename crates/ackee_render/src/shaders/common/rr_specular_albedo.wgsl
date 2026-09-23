// DLSS Ray Reconstruction's specular albedo (ray_reconstruction.rs): the average specular
// reflectance of a surface seen at `n_dot_v`, from its reflectance at normal incidence `f0` and
// its perceptual `roughness`. A copy of `ackee_upscale::dlss::SPECULAR_ALBEDO_WGSL`, which this
// crate's preprocessor cannot include; a unit test in ray_reconstruction.rs checks the two are
// the same token for token.

fn rr_specular_albedo(f0: vec3<f32>, roughness: f32, n_dot_v_in: f32) -> vec3<f32> {
    let n_dot_v = abs(n_dot_v_in);
    let alpha = roughness * roughness;
    let x = vec4<f32>(1.0, n_dot_v, n_dot_v * n_dot_v, n_dot_v * n_dot_v * n_dot_v);
    let y = vec4<f32>(1.0, alpha, alpha * alpha, alpha * alpha * alpha);
    // M1 * X.xy, M2 * X.xyw, M3 * X.xy and M4 * X.xzw with the matrices' rows.
    let m1 = vec2<f32>(0.99044 * x.x - 1.28514 * x.y, 1.29678 * x.x - 0.755907 * x.y);
    let m2 = vec3<f32>(
        1.0 * x.x + 2.92338 * x.y + 59.4188 * x.w,
        20.3225 * x.x - 27.0302 * x.y + 222.592 * x.w,
        121.563 * x.x + 626.13 * x.y + 316.627 * x.w,
    );
    let m3 = vec2<f32>(0.0365463 * x.x + 3.32707 * x.y, 9.0632 * x.x - 9.04756 * x.y);
    let m4 = vec3<f32>(
        1.0 * x.x + 3.59685 * x.z - 1.36772 * x.w,
        9.04401 * x.x - 16.3174 * x.z + 9.22949 * x.w,
        5.56589 * x.x + 19.7886 * x.z - 20.2123 * x.w,
    );
    var bias = dot(m1, y.xy) / dot(m2, y.xyw);
    let scale = dot(m3, y.xy) / dot(m4, y.xyw);
    // The guide's allowance for a specular reflectance of zero.
    bias *= clamp(f0.g * 50.0, 0.0, 1.0);
    return f0 * max(0.0, scale) + vec3<f32>(max(0.0, bias));
}
