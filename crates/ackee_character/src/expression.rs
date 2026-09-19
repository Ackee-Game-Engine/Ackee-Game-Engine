//! The generated base's expressions, authored directly under the ARKit names.
//!
//! Each shape is a sum of pushes at face landmarks, faded out by distance, evaluated on every
//! primitive so that a jaw that drops takes the lower teeth with it and a blink takes the
//! lashes. The base is deliberately authored under the ARKit names themselves, which is why
//! its [`crate::arkit`] table is the identity: the table exists for bases that arrive with
//! other names, not for this one.
//!
//! Nine of the fifty-two have no shape here and are carried as empty-but-named targets:
//! `tongueOut`, because the figure has no tongue, and the eight `eyeLook*`, because the eyes
//! turn on their own joints and a shape that duplicated that would fight it. A baked character
//! reports them in its `.shapes.ron` as missing, so an import report can say up front what a
//! performance will not drive.

use glam::Vec3;

use crate::figure::HEAD_CENTRE;
use crate::surface::falloff;

/// The ARKit shapes the generated base carries as named targets with no deltas.
pub const EMPTY: [&str; 9] = [
    "eyeLookDownLeft",
    "eyeLookDownRight",
    "eyeLookInLeft",
    "eyeLookInRight",
    "eyeLookOutLeft",
    "eyeLookOutRight",
    "eyeLookUpLeft",
    "eyeLookUpRight",
    "tongueOut",
];

/// Face landmarks in the head's own space, on the figure's **right** (+X); a shape acting on
/// the left mirrors them.
///
/// Only the height and the width of a landmark are written down. How far forward the face is
/// at that point is the sculpt's business, and it changes whenever the sculpt does, so it is
/// **looked up** on the surface once, the first time a shape is asked for. A landmark is
/// therefore always on the skin rather than a few millimetres inside or outside it, which is
/// what a falloff of two centimetres cannot afford to be wrong about.
mod landmark {
    use std::sync::OnceLock;

    use glam::Vec3;

    use crate::figure::{EYE as EYE_OFFSET, HEAD_CENTRE, face_point};

    #[derive(Debug)]
    pub struct Landmarks {
        pub brow_inner: Vec3,
        pub brow_mid: Vec3,
        pub brow_outer: Vec3,
        pub eye: Vec3,
        pub lid_upper: Vec3,
        pub cheek: Vec3,
        pub nose_wing: Vec3,
        pub mouth_corner: Vec3,
        pub lip_upper: Vec3,
        pub lip_lower: Vec3,
        pub jaw: Vec3,
    }

    /// Where the skin is at `(x, y)`, in the head's own space.
    fn on_face(x: f32, y: f32) -> Vec3 {
        face_point(x, y) - HEAD_CENTRE
    }

    pub fn all() -> &'static Landmarks {
        static LANDMARKS: OnceLock<Landmarks> = OnceLock::new();
        LANDMARKS.get_or_init(|| {
            // The eye is the eyeball's centre, not a point on the skin: the lids wrap it.
            let eye = Vec3::new(-EYE_OFFSET.x, EYE_OFFSET.y, EYE_OFFSET.z);
            Landmarks {
                brow_inner: on_face(0.018, 0.030),
                brow_mid: on_face(0.030, 0.0225),
                brow_outer: on_face(0.050, 0.026),
                eye,
                lid_upper: eye + Vec3::new(0.0, 0.0080, -0.0060),
                cheek: on_face(0.0475, -0.0350),
                nose_wing: on_face(0.0180, -0.0400),
                mouth_corner: on_face(0.0280, -0.0722),
                lip_upper: on_face(0.0, -0.0665),
                lip_lower: on_face(0.0, -0.0790),
                jaw: on_face(0.0, -0.0950),
            }
        })
    }
}

/// Which side a shape acts on: -1 for the figure's left (-X), 1 for its right, 0 for both.
fn side_of(name: &str) -> f32 {
    if name.ends_with("Left") {
        -1.0
    } else if name.ends_with("Right") {
        1.0
    } else {
        0.0
    }
}

/// A landmark mirrored to `side`.
fn at(landmark: Vec3, side: f32) -> Vec3 {
    Vec3::new(landmark.x * side, landmark.y, landmark.z)
}

/// The pushes a shape is made of: (where, how far it reaches, how far it pushes).
fn terms(name: &str) -> Vec<(Vec3, f32, Vec3)> {
    let marks = landmark::all();
    let side = side_of(name);
    // A shape with no side acts on both, so its landmarks come in pairs.
    let sides: &[f32] = if side == 0.0 { &[-1.0, 1.0] } else { &[side] };
    // A push with an x of its own is written outward, and follows the side it acts on.
    let both = |landmark: Vec3, reach: f32, push: Vec3| -> Vec<(Vec3, f32, Vec3)> {
        sides
            .iter()
            .map(|&s| {
                (
                    at(landmark, s),
                    reach,
                    Vec3::new(push.x * s, push.y, push.z),
                )
            })
            .collect()
    };
    let v = Vec3::new;
    // The four shapes that name a direction rather than a side are matched whole; everything
    // else is a family with a `Left` and a `Right`, or neither.
    let family = match name {
        "jawLeft" | "jawRight" | "mouthLeft" | "mouthRight" => name,
        other => other
            .strip_suffix("Left")
            .or_else(|| other.strip_suffix("Right"))
            .unwrap_or(other),
    };
    match family {
        "browDown" => both(marks.brow_mid, 0.036, v(0.0, -0.0060, 0.0)),
        "browInnerUp" => both(marks.brow_inner, 0.034, v(0.0, 0.0080, 0.0)),
        "browOuterUp" => both(marks.brow_outer, 0.034, v(0.0, 0.0070, 0.0)),
        "cheekPuff" => both(marks.cheek, 0.046, v(0.0060, 0.0, -0.0020)),
        "cheekSquint" => both(marks.cheek + v(0.0, 0.012, 0.0), 0.032, v(0.0, 0.0050, 0.0)),
        "eyeBlink" => both(marks.lid_upper, 0.021, v(0.0, -0.0075, 0.0)),
        "eyeSquint" => both(marks.eye + v(0.0, -0.011, 0.0), 0.022, v(0.0, 0.0040, 0.0)),
        "eyeWide" => both(marks.lid_upper, 0.023, v(0.0, 0.0050, 0.0)),
        "jawForward" => both(marks.jaw, 0.072, v(0.0, 0.0, -0.0080)),
        "jawLeft" => vec![(marks.jaw, 0.076, v(-0.0100, 0.0, 0.0))],
        "jawRight" => vec![(marks.jaw, 0.076, v(0.0100, 0.0, 0.0))],
        // The chin drops, and the lower lip goes with it while the upper stays put.
        "jawOpen" => vec![
            (at(marks.jaw, 0.0), 0.092, v(0.0, -0.0220, 0.0040)),
            (at(marks.lip_lower, 0.0), 0.034, v(0.0, -0.0090, 0.0)),
        ],
        "mouthClose" => vec![
            (at(marks.lip_upper, 0.0), 0.024, v(0.0, -0.0035, 0.0)),
            (at(marks.lip_lower, 0.0), 0.024, v(0.0, 0.0035, 0.0)),
        ],
        "mouthDimple" => both(marks.mouth_corner, 0.020, v(0.0020, 0.0, 0.0030)),
        "mouthFrown" => both(marks.mouth_corner, 0.027, v(0.0, -0.0060, 0.0)),
        "mouthFunnel" => vec![
            (at(marks.lip_upper, 0.0), 0.030, v(0.0, 0.0015, -0.0060)),
            (at(marks.lip_lower, 0.0), 0.030, v(0.0, -0.0015, -0.0060)),
            (at(marks.mouth_corner, -1.0), 0.024, v(0.0040, 0.0, 0.0)),
            (at(marks.mouth_corner, 1.0), 0.024, v(-0.0040, 0.0, 0.0)),
        ],
        "mouthLeft" => vec![
            (at(marks.lip_upper, 0.0), 0.034, v(-0.0080, 0.0, 0.0)),
            (at(marks.lip_lower, 0.0), 0.034, v(-0.0080, 0.0, 0.0)),
        ],
        "mouthRight" => vec![
            (at(marks.lip_upper, 0.0), 0.034, v(0.0080, 0.0, 0.0)),
            (at(marks.lip_lower, 0.0), 0.034, v(0.0080, 0.0, 0.0)),
        ],
        "mouthLowerDown" => both(
            marks.lip_lower + v(0.016, 0.0, 0.006),
            0.024,
            v(0.0, -0.0060, 0.0),
        ),
        "mouthPress" => both(marks.mouth_corner, 0.026, v(0.0, 0.0, 0.0040)),
        "mouthPucker" => vec![
            (at(marks.lip_upper, 0.0), 0.028, v(0.0, 0.0, -0.0080)),
            (at(marks.lip_lower, 0.0), 0.028, v(0.0, 0.0, -0.0080)),
            (at(marks.mouth_corner, -1.0), 0.026, v(0.0070, 0.0, 0.0)),
            (at(marks.mouth_corner, 1.0), 0.026, v(-0.0070, 0.0, 0.0)),
        ],
        "mouthRollLower" => vec![(at(marks.lip_lower, 0.0), 0.020, v(0.0, 0.0030, 0.0040))],
        "mouthRollUpper" => vec![(at(marks.lip_upper, 0.0), 0.020, v(0.0, -0.0030, 0.0040))],
        "mouthShrugLower" => vec![(
            at(marks.lip_lower + v(0.0, -0.010, 0.0), 0.0),
            0.026,
            v(0.0, 0.0040, -0.0030),
        )],
        "mouthShrugUpper" => vec![(
            at(marks.lip_upper + v(0.0, 0.010, 0.0), 0.0),
            0.026,
            v(0.0, -0.0030, -0.0040),
        )],
        "mouthSmile" => both(marks.mouth_corner, 0.031, v(0.0060, 0.0080, 0.0)),
        "mouthStretch" => both(marks.mouth_corner, 0.031, v(0.0080, -0.0020, 0.0020)),
        "mouthUpperUp" => both(
            marks.lip_upper + v(0.016, 0.0, 0.006),
            0.024,
            v(0.0, 0.0060, 0.0),
        ),
        "noseSneer" => both(marks.nose_wing, 0.023, v(0.0, 0.0050, -0.0020)),
        _ => Vec::new(),
    }
}

/// How far `p` moves when the shape `name` is applied at full weight.
pub fn field(name: &str, p: Vec3) -> Vec3 {
    let q = p - HEAD_CENTRE;
    terms(name)
        .into_iter()
        .map(|(anchor, reach, push)| push * falloff(q.distance(anchor), reach))
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_asset::face::ARKIT_SHAPES;

    /// Points over the face, which is the only place a shape is allowed to reach.
    fn face_points() -> Vec<Vec3> {
        let mut points = Vec::new();
        for i in 0..24 {
            for j in 0..24 {
                let u = j as f32 / 24.0;
                let v = i as f32 / 24.0 * 0.84;
                points.push(crate::figure::head_surface(crate::figure::head_direction(
                    u, v,
                )));
            }
        }
        points
    }

    #[test]
    fn forty_three_of_the_fifty_two_have_a_shape_and_nine_are_named_only() {
        let points = face_points();
        let mut with_content = 0;
        for name in ARKIT_SHAPES {
            let moves = points.iter().any(|&p| field(name, p).length() > 1e-5);
            if EMPTY.contains(&name) {
                assert!(!moves, "{name} is meant to be empty");
            } else {
                assert!(moves, "{name} moves nothing on the face");
                with_content += 1;
            }
        }
        assert_eq!(with_content, 43);
        assert_eq!(EMPTY.len(), 9);
    }

    #[test]
    fn a_shape_stays_on_the_face_and_a_sided_one_stays_on_its_side() {
        // The chest is well outside every landmark's reach.
        assert!(field("jawOpen", Vec3::new(0.0, 1.30, -0.10)).length() < 1e-6);
        let left = crate::figure::HEAD_CENTRE + Vec3::new(-0.028, -0.072, -0.078);
        let right = crate::figure::HEAD_CENTRE + Vec3::new(0.028, -0.072, -0.078);
        assert!(field("mouthSmileLeft", left).length() > field("mouthSmileLeft", right).length());
        assert!(field("mouthSmileRight", right).length() > field("mouthSmileRight", left).length());
        // A smile pulls its corner up and outward.
        let delta = field("mouthSmileLeft", left);
        assert!(delta.y > 0.0 && delta.x < 0.0, "{delta:?}");
    }
}
