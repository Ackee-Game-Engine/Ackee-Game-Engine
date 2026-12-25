//! The camera a frame was drawn with, in the constants NVIDIA's features are told it by.

use crate::UpscaleError;

/// The camera this frame and last frame, which NVIDIA uses to tell the camera's motion from
/// objects'.
///
/// Every matrix is a column-major array of a matrix that multiplies column vectors (`M * v`), as
/// `glam::Mat4::to_cols_array` returns it. The projections are **without** the jitter and map
/// to wgpu's clip space (y up, depth 0 at the near plane and 1 at the far plane, matching the
/// crate's depth), and view space looks down whichever z axis the projection's `w` row says.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameGenerationCamera {
    /// World space to view space, this frame.
    pub world_to_view: [f32; 16],
    /// View space to clip space, this frame, unjittered.
    pub view_to_clip: [f32; 16],
    /// World space to view space, the previous frame.
    pub previous_world_to_view: [f32; 16],
    /// View space to clip space, the previous frame, unjittered.
    pub previous_view_to_clip: [f32; 16],
}

/// NVIDIA's camera constants for one frame, in NVIDIA's memory layout (the column-major arrays of
/// [`FrameGenerationCamera`] unchanged).
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(
    not(windows),
    allow(dead_code, reason = "only evaluated where DLSS can run")
)]
pub(super) struct CameraConstants {
    pub clip_to_prev_clip: [f32; 16],
    pub prev_clip_to_clip: [f32; 16],
    pub view_to_clip: [f32; 16],
    pub clip_to_view: [f32; 16],
    pub position: [f32; 3],
    pub up: [f32; 3],
    pub right: [f32; 3],
    pub forward: [f32; 3],
}

type Matrix = [f64; 16];

fn widen(matrix: &[f32; 16]) -> Matrix {
    matrix.map(f64::from)
}

fn narrow(matrix: &Matrix) -> [f32; 16] {
    matrix.map(|value| value as f32)
}

/// `a * b` for column-major matrices.
fn multiply(a: &Matrix, b: &Matrix) -> Matrix {
    std::array::from_fn(|index| {
        let (column, row) = (index / 4, index % 4);
        (0..4).map(|k| a[k * 4 + row] * b[column * 4 + k]).sum()
    })
}

/// The inverse of a column-major matrix, or `None` when it has none.
fn invert(m: &Matrix) -> Option<Matrix> {
    // Cofactor expansion (the layout does not matter to it: the inverse of the transpose is
    // the transpose of the inverse).
    let mut inverse = [0.0; 16];
    inverse[0] = m[5] * m[10] * m[15] - m[5] * m[11] * m[14] - m[9] * m[6] * m[15]
        + m[9] * m[7] * m[14]
        + m[13] * m[6] * m[11]
        - m[13] * m[7] * m[10];
    inverse[4] = -m[4] * m[10] * m[15] + m[4] * m[11] * m[14] + m[8] * m[6] * m[15]
        - m[8] * m[7] * m[14]
        - m[12] * m[6] * m[11]
        + m[12] * m[7] * m[10];
    inverse[8] = m[4] * m[9] * m[15] - m[4] * m[11] * m[13] - m[8] * m[5] * m[15]
        + m[8] * m[7] * m[13]
        + m[12] * m[5] * m[11]
        - m[12] * m[7] * m[9];
    inverse[12] = -m[4] * m[9] * m[14] + m[4] * m[10] * m[13] + m[8] * m[5] * m[14]
        - m[8] * m[6] * m[13]
        - m[12] * m[5] * m[10]
        + m[12] * m[6] * m[9];
    inverse[1] = -m[1] * m[10] * m[15] + m[1] * m[11] * m[14] + m[9] * m[2] * m[15]
        - m[9] * m[3] * m[14]
        - m[13] * m[2] * m[11]
        + m[13] * m[3] * m[10];
    inverse[5] = m[0] * m[10] * m[15] - m[0] * m[11] * m[14] - m[8] * m[2] * m[15]
        + m[8] * m[3] * m[14]
        + m[12] * m[2] * m[11]
        - m[12] * m[3] * m[10];
    inverse[9] = -m[0] * m[9] * m[15] + m[0] * m[11] * m[13] + m[8] * m[1] * m[15]
        - m[8] * m[3] * m[13]
        - m[12] * m[1] * m[11]
        + m[12] * m[3] * m[9];
    inverse[13] = m[0] * m[9] * m[14] - m[0] * m[10] * m[13] - m[8] * m[1] * m[14]
        + m[8] * m[2] * m[13]
        + m[12] * m[1] * m[10]
        - m[12] * m[2] * m[9];
    inverse[2] = m[1] * m[6] * m[15] - m[1] * m[7] * m[14] - m[5] * m[2] * m[15]
        + m[5] * m[3] * m[14]
        + m[13] * m[2] * m[7]
        - m[13] * m[3] * m[6];
    inverse[6] = -m[0] * m[6] * m[15] + m[0] * m[7] * m[14] + m[4] * m[2] * m[15]
        - m[4] * m[3] * m[14]
        - m[12] * m[2] * m[7]
        + m[12] * m[3] * m[6];
    inverse[10] = m[0] * m[5] * m[15] - m[0] * m[7] * m[13] - m[4] * m[1] * m[15]
        + m[4] * m[3] * m[13]
        + m[12] * m[1] * m[7]
        - m[12] * m[3] * m[5];
    inverse[14] = -m[0] * m[5] * m[14] + m[0] * m[6] * m[13] + m[4] * m[1] * m[14]
        - m[4] * m[2] * m[13]
        - m[12] * m[1] * m[6]
        + m[12] * m[2] * m[5];
    inverse[3] = -m[1] * m[6] * m[11] + m[1] * m[7] * m[10] + m[5] * m[2] * m[11]
        - m[5] * m[3] * m[10]
        - m[9] * m[2] * m[7]
        + m[9] * m[3] * m[6];
    inverse[7] = m[0] * m[6] * m[11] - m[0] * m[7] * m[10] - m[4] * m[2] * m[11]
        + m[4] * m[3] * m[10]
        + m[8] * m[2] * m[7]
        - m[8] * m[3] * m[6];
    inverse[11] = -m[0] * m[5] * m[11] + m[0] * m[7] * m[9] + m[4] * m[1] * m[11]
        - m[4] * m[3] * m[9]
        - m[8] * m[1] * m[7]
        + m[8] * m[3] * m[5];
    inverse[15] = m[0] * m[5] * m[10] - m[0] * m[6] * m[9] - m[4] * m[1] * m[10]
        + m[4] * m[2] * m[9]
        + m[8] * m[1] * m[6]
        - m[8] * m[2] * m[5];
    let determinant =
        m[0] * inverse[0] + m[1] * inverse[4] + m[2] * inverse[8] + m[3] * inverse[12];
    if !determinant.is_finite() || determinant.abs() < 1e-30 {
        return None;
    }
    Some(inverse.map(|value| value / determinant))
}

/// The inverse of a column-major matrix, or `None` when it has none.
#[cfg(windows)]
pub(super) fn inverse(matrix: &[f32; 16]) -> Option<[f32; 16]> {
    invert(&widen(matrix)).map(|inverse| narrow(&inverse))
}

const IDENTITY: Matrix = [
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
];

/// A right-handed perspective projection to wgpu's clip space (depth 0 near, 1 far), as
/// `glam::Mat4::perspective_rh` builds it: the projection the crate's depth convention implies.
fn perspective(vertical_fov: f64, aspect: f64, near: f64, far: f64) -> Matrix {
    let focal = 1.0 / (vertical_fov * 0.5).tan();
    let range = far / (near - far);
    [
        focal / aspect,
        0.0,
        0.0,
        0.0,
        0.0,
        focal,
        0.0,
        0.0,
        0.0,
        0.0,
        range,
        -1.0,
        0.0,
        0.0,
        range * near,
        0.0,
    ]
}

/// Column `index`'s first three values, normalised.
fn axis(matrix: &Matrix, index: usize, sign: f64) -> [f32; 3] {
    let v = [
        matrix[index * 4],
        matrix[index * 4 + 1],
        matrix[index * 4 + 2],
    ];
    let length = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    let scale = if length > 0.0 { sign / length } else { 0.0 };
    v.map(|value| (value * scale) as f32)
}

/// NVIDIA's camera constants from the engine's camera, or -- without one -- from a still camera
/// with a perspective built from the frame's near plane, far plane, field of view and aspect.
#[cfg_attr(
    not(windows),
    allow(dead_code, reason = "only evaluated where DLSS can run")
)]
pub(super) fn camera_constants(
    camera: Option<&FrameGenerationCamera>,
    near: f32,
    far: f32,
    vertical_fov: f32,
    aspect: f32,
) -> Result<CameraConstants, UpscaleError> {
    let (world_to_view, view_to_clip, previous_world_to_view, previous_view_to_clip) = match camera
    {
        Some(camera) => (
            widen(&camera.world_to_view),
            widen(&camera.view_to_clip),
            widen(&camera.previous_world_to_view),
            widen(&camera.previous_view_to_clip),
        ),
        None => {
            let projection = perspective(
                f64::from(vertical_fov),
                f64::from(aspect),
                f64::from(near),
                f64::from(far),
            );
            (IDENTITY, projection, IDENTITY, projection)
        }
    };
    let singular = |what: &str| {
        UpscaleError::Failed(format!(
            "DLSS Frame Generation was given a camera whose {what} has no inverse"
        ))
    };
    let view_to_world = invert(&world_to_view).ok_or_else(|| singular("world-to-view matrix"))?;
    let clip_to_view = invert(&view_to_clip).ok_or_else(|| singular("projection"))?;
    // Clip space this frame -> view -> world -> the previous frame's view -> its clip space.
    let clip_to_world = multiply(&view_to_world, &clip_to_view);
    let clip_to_prev_clip = multiply(
        &multiply(&previous_view_to_clip, &previous_world_to_view),
        &clip_to_world,
    );
    let prev_clip_to_clip =
        invert(&clip_to_prev_clip).ok_or_else(|| singular("previous frame's view-projection"))?;
    // The view looks down -z when the projection's w is -z (a right-handed projection), and
    // down +z otherwise.
    let forward_sign = if view_to_clip[2 * 4 + 3] < 0.0 {
        -1.0
    } else {
        1.0
    };
    Ok(CameraConstants {
        clip_to_prev_clip: narrow(&clip_to_prev_clip),
        prev_clip_to_clip: narrow(&prev_clip_to_clip),
        view_to_clip: narrow(&view_to_clip),
        clip_to_view: narrow(&clip_to_view),
        position: [view_to_world[12], view_to_world[13], view_to_world[14]].map(|v| v as f32),
        right: axis(&view_to_world, 0, 1.0),
        up: axis(&view_to_world, 1, 1.0),
        forward: axis(&view_to_world, 2, forward_sign),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: &[f32], b: &[f32], tolerance: f32) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() <= tolerance)
    }

    fn translation(x: f64, y: f64, z: f64) -> Matrix {
        let mut m = IDENTITY;
        m[12] = x;
        m[13] = y;
        m[14] = z;
        m
    }

    #[test]
    fn a_still_camera_maps_clip_space_to_itself() {
        let constants = camera_constants(None, 0.1, 100.0, 1.0, 16.0 / 9.0).expect("constants");
        assert!(close(
            &constants.clip_to_prev_clip,
            &narrow(&IDENTITY),
            1e-5
        ));
        assert!(close(
            &constants.prev_clip_to_clip,
            &narrow(&IDENTITY),
            1e-5
        ));
        assert_eq!(constants.forward, [0.0, 0.0, -1.0]);
        assert_eq!(constants.up, [0.0, 1.0, 0.0]);
        assert_eq!(constants.right, [1.0, 0.0, 0.0]);
        // The projection and its inverse multiply to the identity.
        let product = multiply(
            &widen(&constants.view_to_clip),
            &widen(&constants.clip_to_view),
        );
        assert!(close(&narrow(&product), &narrow(&IDENTITY), 1e-5));
    }

    #[test]
    fn the_projection_matches_the_crates_depth() {
        // Device depth at a view distance d is far / (far - near) * (1 - near / d).
        let (near, far) = (0.1, 100.0);
        let p = perspective(1.0, 1.5, near, far);
        for d in [0.1, 1.0, 5.0, 50.0, 100.0] {
            let clip_z = p[10] * -d + p[14];
            let clip_w = p[11] * -d;
            let expected = far / (far - near) * (1.0 - near / d);
            assert!(((clip_z / clip_w) - expected).abs() < 1e-9, "depth at {d}");
        }
    }

    #[test]
    fn a_moving_camera_maps_a_point_to_where_it_was() {
        // The camera steps 0.5 to the right: a world point straight ahead of it now was a
        // little to the right of the old view's centre.
        let projection = perspective(1.0, 1.0, 0.1, 100.0);
        let camera = FrameGenerationCamera {
            world_to_view: narrow(&translation(-0.5, 0.0, 0.0)),
            view_to_clip: narrow(&projection),
            previous_world_to_view: narrow(&IDENTITY),
            previous_view_to_clip: narrow(&projection),
        };
        let constants = camera_constants(Some(&camera), 0.1, 100.0, 1.0, 1.0).expect("constants");
        assert!(close(&constants.position, &[0.5, 0.0, 0.0], 1e-6));
        // The point (0.5, 0, -5) in world space: at the centre now.
        let clip_now = multiply(
            &projection,
            &multiply(&translation(-0.5, 0.0, 0.0), &translation(0.5, 0.0, -5.0)),
        );
        let point_now = [clip_now[12], clip_now[13], clip_now[14], clip_now[15]];
        let m = widen(&constants.clip_to_prev_clip);
        let before: Vec<f64> = (0..4)
            .map(|row| (0..4).map(|k| m[k * 4 + row] * point_now[k]).sum())
            .collect();
        let ndc_before = before[0] / before[3];
        let focal = 1.0 / 0.5f64.tan();
        assert!((point_now[0] / point_now[3]).abs() < 1e-9);
        assert!(
            (ndc_before - focal * 0.5 / 5.0).abs() < 1e-5,
            "{ndc_before}"
        );
    }

    #[test]
    fn a_singular_camera_is_refused() {
        let camera = FrameGenerationCamera {
            world_to_view: [0.0; 16],
            view_to_clip: narrow(&IDENTITY),
            previous_world_to_view: narrow(&IDENTITY),
            previous_view_to_clip: narrow(&IDENTITY),
        };
        assert!(matches!(
            camera_constants(Some(&camera), 0.1, 100.0, 1.0, 1.0),
            Err(UpscaleError::Failed(_))
        ));
    }
}
