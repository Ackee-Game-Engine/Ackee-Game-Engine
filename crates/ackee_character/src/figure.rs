//! The figure the creator starts from: a humanoid skeleton and the surfaces built around it.
//!
//! The base human is 1.75 m tall, stands with its feet on y = 0 and faces -Z, which is the
//! direction an entity with no rotation faces; its left is therefore -X, the convention
//! `ackee_asset::test_human` already uses and `ackee_anim::humanoid` reads. Lengths are metres
//! and the proportions are an adult figure's: the head is about an eighth of the height, the
//! elbow sits at the waist and the fingertips reach mid-thigh.
//!
//! The head is sculpted rather than assembled: an ellipsoid pushed about by a few dozen soft
//! bumps and hollows, which is what gives the creator something to slide. The body is stacks
//! and sweeps of rings. Both are adapted from
//! `crates/ackee_engine/examples/make_character_assets/figure.rs`, this repository's own code,
//! with the head cut at the neck so that the head and the body **share** that ring of
//! vertices: the seam is watertight by construction, and stays watertight through any morph
//! because every displacement is a function of position alone.

use std::f32::consts::{PI, TAU};

use ackee_asset::MeshData;
use ackee_asset::animation::{Joint, JointPose, Skeleton};
use glam::{Mat4, Vec3};

use crate::surface::{
    Build, Chart, bind, curve, falloff, limb, ring, smoothstep, superellipse, sweep,
};

// ----- Skeleton ---------------------------------------------------------------------------

pub const HIPS: usize = 0;
pub const SPINE: usize = 1;
pub const CHEST: usize = 2;
pub const UPPER_CHEST: usize = 3;
pub const NECK: usize = 4;
pub const HEAD: usize = 5;
pub const JAW: usize = 6;
pub const EYE_L: usize = 7;
pub const EYE_R: usize = 8;
/// The first joint of the left arm; the right arm's four follow, then the legs' four each.
pub const SHOULDER_L: usize = 9;
pub const UPPER_ARM_L: usize = 10;
pub const LOWER_ARM_L: usize = 11;
pub const HAND_L: usize = 12;
pub const SHOULDER_R: usize = 13;
pub const UPPER_ARM_R: usize = 14;
pub const LOWER_ARM_R: usize = 15;
pub const HAND_R: usize = 16;
pub const UPPER_LEG_L: usize = 17;
pub const LOWER_LEG_L: usize = 18;
pub const FOOT_L: usize = 19;
pub const TOES_L: usize = 20;
pub const UPPER_LEG_R: usize = 21;
pub const LOWER_LEG_R: usize = 22;
pub const FOOT_R: usize = 23;
pub const TOES_R: usize = 24;
/// How many joints the base has.
pub const JOINTS: usize = 25;

/// The head's centre and the radii of the ellipsoid the face is sculpted out of.
pub const HEAD_CENTRE: Vec3 = Vec3::new(0.0, 1.638, 0.004);
/// The generated head's half-extents. A mesh head is carried into this one's space so that
/// the hairline and the ears land where they would on a head of that size.
pub const HEAD_RADII: Vec3 = Vec3::new(0.0765, 0.1120, 0.0965);
/// The left eye's centre relative to [`HEAD_CENTRE`]; the right is mirrored.
pub const EYE: Vec3 = Vec3::new(-0.0315, 0.0000, -0.0672);
pub const EYE_RADIUS: f32 = 0.0122;
/// How far round the eyeball the opening between the lids reaches, as a fraction of half a
/// turn: the upper lid's margin sits here and the lower lid's at `1 - LID_OPEN`.
const LID_OPEN: f32 = 0.360;
/// Where along the head's grid the sculpted head gives way to the neck. The row at this `v`
/// is the seam: it is emitted twice, once into each chart, so the two surfaces meet vertex
/// for vertex at the same positions and the seam cannot open.
const V_UNDER: f32 = 0.88;

/// Mirrors a left-side point to the right.
pub fn mirror(p: Vec3) -> Vec3 {
    Vec3::new(-p.x, p.y, p.z)
}

/// Each joint's name, parent, model-space origin and the point its bone reaches towards. The
/// tail is what skin weights measure distance to, so a bone is a segment rather than a point.
#[allow(clippy::type_complexity)]
fn joint_table() -> Vec<(&'static str, Option<usize>, Vec3, Vec3)> {
    let v = Vec3::new;
    let mut table: Vec<(&'static str, Option<usize>, Vec3, Vec3)> = vec![
        ("hips", None, v(0.0, 0.982, 0.0), v(0.0, 1.090, -0.004)),
        (
            "spine",
            Some(HIPS),
            v(0.0, 1.090, -0.004),
            v(0.0, 1.232, 0.0),
        ),
        (
            "chest",
            Some(SPINE),
            v(0.0, 1.232, 0.0),
            v(0.0, 1.352, 0.002),
        ),
        (
            "upperChest",
            Some(CHEST),
            v(0.0, 1.352, 0.002),
            v(0.0, 1.432, 0.008),
        ),
        (
            "neck",
            Some(UPPER_CHEST),
            v(0.0, 1.432, 0.008),
            v(0.0, 1.530, 0.004),
        ),
        (
            "head",
            Some(NECK),
            v(0.0, 1.530, 0.004),
            v(0.0, 1.700, 0.004),
        ),
        (
            "jaw",
            Some(HEAD),
            v(0.0, 1.600, -0.018),
            v(0.0, 1.548, -0.072),
        ),
    ];
    for (name, eye) in [("leftEye", EYE), ("rightEye", mirror(EYE))] {
        let centre = HEAD_CENTRE + eye;
        table.push((name, Some(HEAD), centre, centre + v(0.0, 0.0, -0.02)));
    }
    for side in [-1.0f32, 1.0] {
        let x = |value: f32| value * side;
        let left = side < 0.0;
        let names: [&'static str; 4] = if left {
            ["leftShoulder", "leftUpperArm", "leftLowerArm", "leftHand"]
        } else {
            [
                "rightShoulder",
                "rightUpperArm",
                "rightLowerArm",
                "rightHand",
            ]
        };
        let first = table.len();
        table.push((
            names[0],
            Some(UPPER_CHEST),
            v(x(0.038), 1.401, 0.0),
            v(x(0.172), 1.398, 0.0),
        ));
        table.push((
            names[1],
            Some(first),
            v(x(0.172), 1.398, 0.0),
            v(x(0.206), 1.135, -0.004),
        ));
        table.push((
            names[2],
            Some(first + 1),
            v(x(0.206), 1.135, -0.004),
            v(x(0.232), 0.886, 0.006),
        ));
        table.push((
            names[3],
            Some(first + 2),
            v(x(0.232), 0.886, 0.006),
            v(x(0.242), 0.712, 0.014),
        ));
    }
    for side in [-1.0f32, 1.0] {
        let x = |value: f32| value * side;
        let left = side < 0.0;
        let names: [&'static str; 4] = if left {
            ["leftUpperLeg", "leftLowerLeg", "leftFoot", "leftToes"]
        } else {
            ["rightUpperLeg", "rightLowerLeg", "rightFoot", "rightToes"]
        };
        let first = table.len();
        table.push((
            names[0],
            Some(HIPS),
            v(x(0.092), 0.930, 0.0),
            v(x(0.098), 0.505, 0.004),
        ));
        table.push((
            names[1],
            Some(first),
            v(x(0.098), 0.505, 0.004),
            v(x(0.100), 0.085, -0.010),
        ));
        table.push((
            names[2],
            Some(first + 1),
            v(x(0.100), 0.085, -0.010),
            v(x(0.100), 0.018, -0.115),
        ));
        table.push((
            names[3],
            Some(first + 2),
            v(x(0.100), 0.018, -0.115),
            v(x(0.100), 0.014, -0.160),
        ));
    }
    table
}

/// The base's skeleton: twenty-five joints under the names `ackee_anim::humanoid` reads, each
/// at rest with no rotation, so the rest palette is the identity.
pub fn skeleton() -> Skeleton {
    let table = joint_table();
    let mut joints: Vec<Joint> = Vec::with_capacity(table.len());
    for (index, &(name, parent, origin, _)) in table.iter().enumerate() {
        let parent_origin = parent.map_or(Vec3::ZERO, |p| table[p].2);
        debug_assert!(parent.is_none_or(|p| p < index), "parents come first");
        joints.push(Joint {
            name: name.to_owned(),
            parent,
            rest: JointPose {
                translation: origin - parent_origin,
                ..Default::default()
            },
        });
    }
    let mut skeleton = Skeleton {
        joints,
        inverse_bind: Vec::new(),
        root: Mat4::IDENTITY,
    };
    skeleton.inverse_bind = skeleton
        .global_poses(&skeleton.rest_pose())
        .iter()
        .map(Mat4::inverse)
        .collect();
    skeleton
}

/// Every bone as the segment from its joint to the point it reaches towards.
pub fn bone_segments() -> Vec<(Vec3, Vec3)> {
    joint_table()
        .into_iter()
        .map(|(_, _, origin, tail)| (origin, tail))
        .collect()
}

// ----- Texture atlas ----------------------------------------------------------------------

const fn chart(u0: f32, v0: f32, u1: f32, v1: f32) -> Chart {
    Chart::new(u0, v0, u1, v1)
}

/// The head takes a quarter of the atlas to itself, and the sampling of the sphere it is
/// sculpted from bunches up around the face, so most of that quarter is the face.
pub const HEAD_CHART: Chart = chart(0.005, 0.005, 0.425, 0.425);
pub const TORSO_CHART: Chart = chart(0.430, 0.005, 0.750, 0.425);
pub const HIPS_CHART: Chart = chart(0.755, 0.005, 0.995, 0.245);
pub const NECK_CHART: Chart = chart(0.755, 0.250, 0.915, 0.410);
/// The eyes have a material and a texture of their own, so their chart is the whole image: the
/// eyeball seen **face on**, with the pupil in the middle of it and the back of the ball spread
/// around the rim. [`eye_uv`] is the projection and [`eye_direction`] its inverse.
///
/// It is drawn this way rather than as a longitude and a latitude, and the reason is the whole
/// of why the eyes read as boiled eggs before: the `Eye` template measures the iris as a
/// **circle** in the mesh's own texture coordinates -- `iris_radius` is one number, and the
/// shader compares it against `length(uv - iris_centre)`. A longitude-latitude chart covers
/// twice as much of the eyeball per unit of `u` as it does per unit of `v`, so a circle in it
/// is an ellipse twice as wide as it is tall on the ball itself. The mask that was meant to be
/// the iris swallowed the whole of the white, and the iris somebody painted came out as a flat
/// smear across it with no pupil in the middle. A chart that is the same scale whichever way
/// round you leave the pupil is a chart the template's one number is true of.
pub const EYE_CHART: Chart = chart(0.0, 0.0, 1.0, 1.0);
/// Where the iris sits in the eye's chart, and how far it reaches.
///
/// The middle, because that is where the pupil is. The two radii are equal because the chart is
/// the same scale in every direction; they stay a pair so that a chart which is not can still be
/// described.
pub const IRIS_CENTRE: [f32; 2] = [0.5, 0.5];
pub const IRIS_RADIUS: [f32; 2] = [IRIS_CHART_RADIUS, IRIS_CHART_RADIUS];

/// How far off the pupil the edge of the iris is, in degrees around the eyeball.
///
/// An iris is about 11.7 mm across and MakeHuman's eyeball is 22.7 mm, so the rim of the iris
/// sits `asin(5.85 / 11.36)` -- a shade over thirty degrees -- off the way the eye looks. The
/// figure this crate generates is built to the same measurement.
pub const IRIS_ANGLE: f32 = 30.0;

/// Where the rim of the iris falls in the chart, and so what a material's `iris_radius` is.
pub const IRIS_CHART_RADIUS: f32 = 0.2;

/// How much of the chart the front of the eyeball takes.
///
/// [`eye_uv`] is linear in the angle off the pupil near the pupil and slows down away from it,
/// so that the back of the ball -- which is inside the head in every frame there will ever be --
/// is squeezed into the rim and the iris gets the texels instead. `EYE_CHART_SPREAD` is what
/// sets the rate: it is chosen so that the iris's thirty degrees land exactly on
/// [`IRIS_CHART_RADIUS`].
const EYE_CHART_SPREAD: f32 = 2.333_333_3;

/// Where a direction out of the middle of an eyeball lands in the eye chart.
///
/// `direction` is in the figure's own space, where an eye looks along -Z. The pupil is the
/// middle of the chart, +X is to the right of it and +Y is up, which in a texture is towards
/// `v = 0`.
pub fn eye_uv(direction: Vec3) -> [f32; 2] {
    let angle = (-direction.z).clamp(-1.0, 1.0).acos() / PI;
    let radius = 0.5 * eye_chart_spread(angle);
    let sideways = glam::Vec2::new(direction.x, direction.y).normalize_or(glam::Vec2::X);
    [0.5 + radius * sideways.x, 0.5 - radius * sideways.y]
}

/// Which direction out of the middle of an eyeball a point of the eye chart is.
pub fn eye_direction(uv: [f32; 2]) -> Vec3 {
    let sideways = glam::Vec2::new(uv[0] - 0.5, 0.5 - uv[1]);
    let angle = eye_chart_gather((sideways.length() * 2.0).min(1.0)) * PI;
    let (sin, cos) = angle.sin_cos();
    let round = sideways.normalize_or(glam::Vec2::X);
    Vec3::new(round.x * sin, round.y * sin, -cos)
}

/// The chart's own easing and its inverse: `0` at the pupil and `1` at the back of the ball,
/// both ways round. `angle` and what comes back are fractions of half a turn.
fn eye_chart_spread(angle: f32) -> f32 {
    let k = EYE_CHART_SPREAD;
    angle * (1.0 + k) / (1.0 + k * angle)
}

fn eye_chart_gather(radius: f32) -> f32 {
    let k = EYE_CHART_SPREAD;
    radius / (1.0 + k - k * radius)
}
pub const LID_CHART: Chart = chart(0.920, 0.320, 0.985, 0.385);
pub const ARM_CHART: [Chart; 2] = [
    chart(0.005, 0.430, 0.205, 0.830),
    chart(0.210, 0.430, 0.410, 0.830),
];
pub const LEG_CHART: [Chart; 2] = [
    chart(0.525, 0.430, 0.725, 0.830),
    chart(0.730, 0.430, 0.930, 0.830),
];
pub const HAND_CHART: [Chart; 2] = [
    chart(0.005, 0.835, 0.135, 0.995),
    chart(0.140, 0.835, 0.270, 0.995),
];
pub const FINGER_CHART: Chart = chart(0.275, 0.835, 0.475, 0.945);
pub const FOOT_CHART: [Chart; 2] = [
    chart(0.480, 0.840, 0.610, 0.995),
    chart(0.615, 0.840, 0.745, 0.995),
];
pub const TEETH_CHART: Chart = chart(0.750, 0.840, 0.868, 0.915);
pub const LASH_CHART: Chart = chart(0.873, 0.840, 0.995, 0.915);

// ----- The head ----------------------------------------------------------------------------

/// Where a longitude and latitude fall on the head. `u` runs around (0 at +X, a quarter at +Z
/// and three quarters at the face) and `v` from the crown (0) towards the chin. Both are
/// warped so that samples bunch up around the face, where the sculpting is finest.
pub fn head_direction(u: f32, v: f32) -> Vec3 {
    let longitude = TAU * u - 0.30 * (TAU * (u - 0.75)).sin();
    let latitude = PI * v - 0.17 * (TAU * (v - 0.42)).sin();
    let (sin_lat, cos_lat) = latitude.sin_cos();
    let (sin_lon, cos_lon) = longitude.sin_cos();
    Vec3::new(cos_lon * sin_lat, cos_lat, sin_lon * sin_lat)
}

/// The head's surface in the direction `dir`: an ellipsoid shaped into a skull and then
/// sculpted with a few dozen soft bumps and hollows. The result is in model space.
///
/// The proportions are the ones a life drawing would use: the head is 0.224 m from the chin to
/// the crown and 0.153 m across, the eyes sit halfway down it, the base of the nose halfway
/// again from the eyes to the chin, and the mouth a third of the way on from there.
pub fn head_surface(dir: Vec3) -> Vec3 {
    let mut q = dir * HEAD_RADII;
    // The skull: the crown draws in, the jaw narrows below the cheekbones, and the back of the
    // head is fuller behind the ears than above them.
    let crown = smoothstep(0.035, 0.112, q.y);
    q.x *= 1.0 - 0.13 * crown;
    q.z *= 1.0 - 0.09 * crown;
    let jaw = smoothstep(-0.020, -0.112, q.y);
    q.x *= 1.0 - 0.22 * jaw * jaw;
    if q.z > 0.0 {
        q.z *= 1.0 + 0.04 * falloff((q.y + 0.005).abs(), 0.075) - 0.30 * jaw * jaw;
    } else {
        // The face is a flatter plane than a sphere from the brow down to the chin.
        q.z *= 1.0
            - 0.15 * smoothstep(0.075, -0.030, q.y) * smoothstep(0.060, 0.010, q.x.abs())
            - 0.10 * jaw * jaw;
    }

    let normal = (q / (HEAD_RADII * HEAD_RADII)).normalize_or(Vec3::Y);
    let front = smoothstep(0.0, -0.02, q.z);
    let mirrored = Vec3::new(q.x.abs(), q.y, q.z);
    let mut displacement = 0.0;

    // The brow ridge, heaviest over the eyes and fading away at the temples.
    displacement += 0.0070
        * front
        * falloff((q.y - 0.0225).abs(), 0.024)
        * falloff((q.x.abs() - 0.024).max(0.0), 0.038);
    // The eye sockets: small and deep, so that each eyeball sits in a hollow between the brow
    // above it and the cheekbone below.
    for eye in [EYE, mirror(EYE)] {
        let to_eye = q - eye;
        displacement -= 0.0105 * falloff(to_eye.with_z(to_eye.z * 0.4).length(), 0.031);
        // The crease above the lid.
        displacement -= 0.0030 * falloff((to_eye - Vec3::new(0.0, 0.0165, 0.0)).length(), 0.016);
    }
    // The nose: the bridge falls from between the brows to the tip, then the wings and base.
    let nose_line = curve(
        &[
            (-0.030, 0.0040),
            (0.004, 0.0085),
            (0.028, 0.0215),
            (0.040, 0.0185),
            (0.048, 0.0060),
        ],
        -q.y,
    );
    let nose_width = curve(&[(-0.030, 0.0080), (0.020, 0.0092), (0.045, 0.0150)], -q.y);
    displacement += front
        * nose_line
        * falloff(q.x.abs(), nose_width * 1.7)
        * smoothstep(0.042, 0.026, q.y)
        * smoothstep(-0.052, -0.046, q.y);
    // The wings of the nose, and the base cutting back under it.
    displacement +=
        0.0090 * front * falloff((mirrored - Vec3::new(0.0180, -0.0400, 0.0)).length(), 0.018);
    displacement -= 0.0080 * front * falloff((q - Vec3::new(0.0, -0.0500, 0.0)).length(), 0.017);
    // The philtrum's groove, between the nose and the lip.
    displacement -=
        0.0018 * front * falloff(q.x.abs(), 0.007) * falloff((q.y + 0.0590).abs(), 0.010);

    // Cheekbones, and the hollow under them.
    displacement += 0.0046
        * falloff(
            (mirrored - Vec3::new(0.0530, -0.0150, -0.0280)).length(),
            0.036,
        );
    displacement -= 0.0044
        * falloff(
            (mirrored - Vec3::new(0.0475, -0.0520, -0.0310)).length(),
            0.031,
        );

    // Lips: two soft rolls with the mouth line between them, and the corners tucked in.
    let lip = |centre: Vec3, half_width: f32, height: f32, amount: f32| {
        amount
            * falloff(
                ((q - centre) / Vec3::new(half_width, height, 0.030)).length(),
                1.0,
            )
    };
    displacement += lip(Vec3::new(0.0, -0.0665, 0.0), 0.026, 0.0090, 0.0082);
    displacement += lip(Vec3::new(0.0, -0.0790, 0.0), 0.024, 0.0100, 0.0086);
    displacement -= lip(Vec3::new(0.0, -0.0722, 0.0), 0.029, 0.0035, 0.0050);
    displacement -=
        0.0032 * front * falloff((mirrored - Vec3::new(0.0280, -0.0722, 0.0)).length(), 0.013);
    // The crease between the lower lip and the chin, then the chin itself.
    displacement -= 0.0034 * front * falloff((q - Vec3::new(0.0, -0.0930, 0.0)).length(), 0.019);
    displacement += 0.0105 * front * falloff((q - Vec3::new(0.0, -0.1015, 0.004)).length(), 0.030);
    // The jawline: a ridge running from the chin back to under the ear.
    let along = smoothstep(0.010, 0.062, mirrored.x);
    let jaw_line = Vec3::new(
        0.012 + 0.052 * along,
        -0.0985 + 0.030 * along * along,
        -0.060 + 0.080 * along,
    );
    displacement += 0.0052 * falloff((mirrored - jaw_line).length(), 0.021);
    // The temples pull in a little.
    displacement -= 0.0030
        * falloff(
            (mirrored - Vec3::new(0.0620, 0.0420, -0.0280)).length(),
            0.026,
        );
    let mut p = q + normal * displacement;

    // The ears, behind the hinge of the jaw and between the brow and the base of the nose: a
    // lobe with a hollow in it.
    for side in [1.0f32, -1.0] {
        let centre = Vec3::new(side * 0.0640, -0.0180, 0.0230);
        let lobe = falloff(
            ((p - centre) / Vec3::new(0.013, 0.033, 0.021)).length(),
            1.0,
        );
        p.x += side * 0.0235 * lobe;
        let hollow = falloff(
            ((p - centre) / Vec3::new(0.022, 0.019, 0.014)).length(),
            1.0,
        );
        p.x -= side * 0.0115 * hollow;
    }
    HEAD_CENTRE + p
}

/// The point of the sculpted face nearest to a height and a width, which is to say where the
/// skin is at `(x, y)`. Both are in the head's own space; the answer is in model space.
///
/// Anything that has to sit *on* the face — an expression's landmark, the root of an eyebrow —
/// asks for it here rather than writing down a `z` that the next change to the sculpt would
/// make wrong.
pub fn face_point(x: f32, y: f32) -> Vec3 {
    const STEPS: usize = 96;
    let mut best = (f32::MAX, HEAD_CENTRE);
    for i in 0..=STEPS {
        // The face is three quarters of the way round; a third of the circumference covers it
        // from ear to ear.
        let u = 0.58 + 0.34 * i as f32 / STEPS as f32;
        for j in 0..=STEPS {
            let v = 0.22 + 0.72 * j as f32 / STEPS as f32;
            let p = head_surface(head_direction(u, v));
            let q = p - HEAD_CENTRE;
            let distance = (q.x - x).powi(2) + (q.y - y).powi(2);
            if distance < best.0 {
                best = (distance, p);
            }
        }
    }
    best.1
}

/// A point on the margin of an upper lid, `angle` around the eye: where a lash grows from.
pub fn lash_root(left: bool, angle: f32) -> Vec3 {
    let eye = if left { EYE } else { mirror(EYE) };
    let centre = HEAD_CENTRE + eye;
    let margin = lid_margin(angle, eye.x.signum(), true);
    let (sin, cos) = (PI * margin).sin_cos();
    let radius = EYE_RADIUS + 0.0016;
    centre
        + Vec3::new(
            angle.cos() * sin * radius,
            cos * radius,
            angle.sin() * sin * radius,
        )
}

/// The outward normal of the head's surface, by difference.
pub fn head_normal(u: f32, v: f32) -> Vec3 {
    let step = 0.002;
    let centre = head_surface(head_direction(u, v));
    let along = head_surface(head_direction(u + step, v)) - centre;
    let down = head_surface(head_direction(u, (v + step).min(1.0))) - centre;
    let normal = down.cross(along).normalize_or(Vec3::Y);
    if normal.dot(centre - HEAD_CENTRE) < 0.0 {
        -normal
    } else {
        normal
    }
}

/// How much hair covers a point on the scalp, 0 to 1: a hairline that runs high across the
/// forehead, dips at the temples and falls away behind the ears. The grooms root their strands
/// where this is high.
pub fn scalp_cover(p: Vec3) -> f32 {
    let q = p - HEAD_CENTRE;
    let hairline = curve(
        &[
            (-0.095, 0.0450),
            (-0.040, 0.0400),
            (0.010, -0.0060),
            (0.060, -0.0360),
            (0.100, -0.0520),
        ],
        q.z,
    );
    let temple = 0.016 * smoothstep(0.030, 0.070, q.x.abs()) * smoothstep(0.020, -0.050, q.z);
    let above = smoothstep(hairline - temple - 0.004, hairline - temple + 0.026, q.y);
    let ear = 1.0
        - falloff(
            ((q - Vec3::new(q.x.signum() * 0.070, -0.018, 0.023)) / Vec3::new(0.030, 0.042, 0.032))
                .length(),
            1.0,
        );
    (above * ear).clamp(0.0, 1.0)
}

/// How finely the figure is tessellated. The pack builds the default; a test builds
/// [`Detail::coarse`], which is the same figure in a twentieth of the vertices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Detail {
    /// Vertices around the head and around the body's stacks.
    pub sides: usize,
    /// Rings from the crown to the neck seam, and along each limb.
    pub rings: usize,
}

impl Default for Detail {
    fn default() -> Self {
        Self {
            sides: 64,
            rings: 44,
        }
    }
}

impl Detail {
    /// A figure coarse enough to build, morph, simplify and export inside a unit test.
    pub fn coarse() -> Self {
        Self {
            sides: 16,
            rings: 12,
        }
    }

    fn limb_sides(&self) -> usize {
        (self.sides / 2).max(6)
    }

    fn small_sides(&self) -> usize {
        (self.sides / 4).max(6)
    }
}

/// One row of the head's grid at a latitude.
fn head_row(detail: Detail, v: f32) -> Vec<Vec3> {
    (0..detail.sides)
        .map(|j| head_surface(head_direction(j as f32 / detail.sides as f32, v)))
        .collect()
}

/// The seam ring the head and the neck share.
pub fn seam_ring(detail: Detail) -> Vec<Vec3> {
    head_row(detail, V_UNDER)
}

/// The primitives the base is made of, before they are skinned.
#[derive(Debug, Default)]
pub struct Figure {
    pub body: Build,
    pub head: Build,
    pub eyes: Build,
    pub teeth: Build,
    pub lashes: Build,
    /// The candidate joints of each group a build refers to, shared by all five.
    pub groups: Vec<Vec<usize>>,
}

/// Builds every surface of the figure.
pub fn build(detail: Detail) -> Figure {
    let mut figure = Figure {
        groups: vec![
            vec![HEAD, NECK, JAW],                                           // 0: head
            vec![NECK, HEAD, UPPER_CHEST],                                   // 1: neck
            vec![HIPS, SPINE, CHEST, UPPER_CHEST, SHOULDER_L, SHOULDER_R],   // 2: torso
            vec![HIPS, SPINE, UPPER_LEG_L, UPPER_LEG_R],                     // 3: hips
            vec![HIPS, UPPER_LEG_L, LOWER_LEG_L, FOOT_L],                    // 4: left leg
            vec![HIPS, UPPER_LEG_R, LOWER_LEG_R, FOOT_R],                    // 5: right leg
            vec![FOOT_L, TOES_L],                                            // 6: left foot
            vec![FOOT_R, TOES_R],                                            // 7: right foot
            vec![UPPER_CHEST, SHOULDER_L, UPPER_ARM_L, LOWER_ARM_L, HAND_L], // 8: left arm
            vec![UPPER_CHEST, SHOULDER_R, UPPER_ARM_R, LOWER_ARM_R, HAND_R], // 9: right arm
            vec![HAND_L, LOWER_ARM_L],                                       // 10: left hand
            vec![HAND_R, LOWER_ARM_R],                                       // 11: right hand
            vec![EYE_L],                                                     // 12
            vec![EYE_R],                                                     // 13
            vec![HEAD], // 14: upper lid, lashes
            vec![JAW],  // 15: lower teeth
            vec![HEAD], // 16: upper teeth
        ],
        ..Default::default()
    };
    head(&mut figure.head, detail);
    neck(&mut figure.head, detail);
    eyelids(&mut figure.head, detail);
    torso(&mut figure.body, detail);
    hips(&mut figure.body, detail);
    legs(&mut figure.body, detail);
    arms(&mut figure.body, detail);
    eyes(&mut figure.eyes, detail);
    teeth(&mut figure.teeth, detail);
    lashes(&mut figure.lashes, detail);
    figure
}

/// The five primitives as meshes, skinned and with their tangents made.
pub fn meshes(figure: &Figure) -> [(&'static str, MeshData); 5] {
    let segments = bone_segments();
    let finish = |build: &Build| {
        let mut mesh = build.clone().into_mesh();
        bind(&mut mesh, &build.groups, &figure.groups, &segments);
        mesh
    };
    [
        ("Body", finish(&figure.body)),
        ("Head", finish(&figure.head)),
        ("Eyes", finish(&figure.eyes)),
        ("Teeth", finish(&figure.teeth)),
        ("Lashes", finish(&figure.lashes)),
    ]
}

fn head(build: &mut Build, detail: Detail) {
    let rings: Vec<Vec<Vec3>> = (0..=detail.rings)
        .map(|i| head_row(detail, i as f32 / detail.rings as f32 * V_UNDER))
        .collect();
    build.add_grid(&rings, HEAD_CHART, 0);
}

/// The neck, from the ring it shares with the head down into the chest.
///
/// Its first row **is** the head's last row, point for point, so the two charts meet without a
/// gap; the rows below ease out of the skull's underside into a plain column. Both rows exist
/// in the mesh — they carry different texture coordinates — and they share their positions,
/// which is the thing a morph must not break.
fn neck(build: &mut Build, detail: Detail) {
    let steps = (detail.rings / 3).max(4);
    let rings: Vec<Vec<Vec3>> = (0..=steps)
        .map(|i| {
            let s = i as f32 / steps as f32;
            // The sculpt carries on for a little under the chin before the column takes over.
            let under = head_row(detail, V_UNDER + (1.0 - V_UNDER) * (s * 1.6).min(1.0));
            let y = 1.536 - s * 0.141;
            let rx = curve(
                &[
                    (1.395, 0.0730),
                    (1.440, 0.0560),
                    (1.490, 0.0470),
                    (1.540, 0.0450),
                ],
                y,
            );
            let rz = curve(
                &[
                    (1.395, 0.0720),
                    (1.440, 0.0560),
                    (1.490, 0.0490),
                    (1.540, 0.0470),
                ],
                y,
            );
            let z = curve(&[(1.395, 0.004), (1.490, 0.008), (1.540, 0.006)], y);
            let column = ring(
                Vec3::new(0.0, y, z),
                Vec3::X,
                Vec3::Z,
                detail.sides,
                |angle| superellipse(angle, rx, rz, 2.3),
            );
            let blend = smoothstep(0.0, 0.55, s);
            under
                .iter()
                .zip(&column)
                .map(|(&from, &to)| from.lerp(to, blend))
                .collect()
        })
        .collect();
    build.add_grid(&rings, NECK_CHART, 1);
}

/// A stack of rings along Y: `profile` gives each ring's centre, half width, half depth and
/// how square its cross section is.
fn stack(
    heights: &[f32],
    sides: usize,
    profile: impl Fn(f32) -> (Vec3, f32, f32, f32),
) -> Vec<Vec<Vec3>> {
    heights
        .iter()
        .map(|&y| {
            let (centre, rx, rz, power) = profile(y);
            ring(centre, Vec3::X, Vec3::Z, sides, |angle| {
                superellipse(angle, rx, rz, power)
            })
        })
        .collect()
}

/// The torso from the waist to the shoulders, shaped by the ribcage and pinched shut at both
/// ends inside the neck and the hips.
fn torso(build: &mut Build, detail: Detail) {
    let steps = (detail.rings * 3 / 4).max(8);
    let heights: Vec<f32> = (0..=steps)
        .map(|i| 0.930 + i as f32 / steps as f32 * 0.510)
        .collect();
    let rings = stack(&heights, detail.sides, |y| {
        // The spine's curve: the hips tip back, the waist comes forward, the chest leans back.
        let z = curve(
            &[(0.90, 0.006), (1.02, -0.008), (1.20, -0.002), (1.44, 0.010)],
            y,
        );
        let rx = curve(
            &[
                (0.930, 0.1420),
                (0.98, 0.1330),
                (1.05, 0.1270),
                (1.16, 0.1370),
                (1.27, 0.1545),
                (1.35, 0.1665),
                (1.40, 0.1620),
                (1.425, 0.1000),
                (1.440, 0.0500),
            ],
            y,
        );
        let rz = curve(
            &[
                (0.930, 0.1075),
                (0.98, 0.0985),
                (1.05, 0.0925),
                (1.16, 0.1005),
                (1.27, 0.1110),
                (1.35, 0.1080),
                (1.40, 0.0970),
                (1.425, 0.0700),
                (1.440, 0.0400),
            ],
            y,
        );
        let power = curve(&[(0.85, 2.6), (1.10, 2.8), (1.36, 3.0), (1.45, 2.2)], y);
        (Vec3::new(0.0, y, z), rx, rz, power)
    });
    build.add_grid(&rings, TORSO_CHART, 2);
}

/// The hips from the waist to mid-thigh: a tube that pinches front and back as it falls, which
/// splits it into two legs.
fn hips(build: &mut Build, detail: Detail) {
    let steps = (detail.rings / 2).max(6);
    let heights: Vec<f32> = (0..=steps)
        .map(|i| 1.000 - i as f32 / steps as f32 * 0.220)
        .collect();
    let rings: Vec<Vec<Vec3>> = heights
        .iter()
        .map(|&y| {
            // 0 at the waist, 1 by the time the legs have separated.
            let split = smoothstep(0.885, 0.790, y);
            let rx = curve(
                &[
                    (0.78, 0.1290),
                    (0.86, 0.1385),
                    (0.94, 0.1440),
                    (1.00, 0.1300),
                ],
                y,
            );
            let rz = curve(
                &[
                    (0.78, 0.0955),
                    (0.86, 0.1030),
                    (0.94, 0.1080),
                    (1.00, 0.0960),
                ],
                y,
            );
            let z = curve(&[(0.78, 0.004), (0.94, 0.006), (1.00, -0.004)], y);
            ring(
                Vec3::new(0.0, y, z),
                Vec3::X,
                Vec3::Z,
                detail.sides,
                |angle| {
                    let (mut ex, mut ez) = superellipse(angle, rx, rz, 2.7);
                    let pinch = split * (1.0 - angle.cos().abs()).powi(2);
                    let inner = split * (1.0 - angle.sin().abs());
                    ex *= 1.0 - 0.34 * inner;
                    ez *= 1.0 - 0.62 * pinch;
                    (ex, ez)
                },
            )
        })
        .collect();
    build.add_grid(&rings, HIPS_CHART, 3);
}

fn legs(build: &mut Build, detail: Detail) {
    for (index, side) in [-1.0f32, 1.0].into_iter().enumerate() {
        let flip = |p: Vec3| Vec3::new(p.x * side, p.y, p.z);
        let path = sweep(
            &[
                (flip(Vec3::new(0.088, 0.945, 0.004)), 0.0855, 0.98),
                (flip(Vec3::new(0.092, 0.840, 0.004)), 0.0810, 0.97),
                (flip(Vec3::new(0.096, 0.680, 0.002)), 0.0690, 0.97),
                (flip(Vec3::new(0.098, 0.505, 0.004)), 0.0590, 0.98),
                (flip(Vec3::new(0.100, 0.420, -0.004)), 0.0620, 0.96),
                (flip(Vec3::new(0.101, 0.300, -0.006)), 0.0530, 0.95),
                (flip(Vec3::new(0.100, 0.170, -0.010)), 0.0400, 0.94),
                (flip(Vec3::new(0.100, 0.100, -0.010)), 0.0355, 0.94),
            ],
            detail.rings.max(8),
        );
        build.add_grid(
            &limb(&path, detail.limb_sides(), true, false),
            LEG_CHART[index],
            4 + index as u16,
        );
        foot(build, side, index);
    }
}

fn foot(build: &mut Build, side: f32, index: usize) {
    let steps = 14;
    let rings: Vec<Vec<Vec3>> = (0..=steps)
        .map(|step| {
            let z = 0.046 - step as f32 / steps as f32 * 0.228;
            let height = curve(
                &[
                    (-0.190, 0.030),
                    (-0.150, 0.042),
                    (-0.040, 0.062),
                    (0.010, 0.090),
                    (0.048, 0.072),
                ],
                z,
            );
            let width = curve(
                &[
                    (-0.190, 0.026),
                    (-0.150, 0.038),
                    (-0.060, 0.044),
                    (0.010, 0.038),
                    (0.048, 0.028),
                ],
                z,
            );
            let lift = curve(
                &[(-0.24, 0.010), (-0.18, 0.002), (0.01, 0.0), (0.050, 0.004)],
                z,
            );
            let centre = Vec3::new(0.100 * side, lift, z);
            ring(centre, Vec3::X, Vec3::Y, 20, |angle| {
                superellipse(angle, width, height * 0.5, 3.2)
            })
            .into_iter()
            // A sole that flattens where it meets the ground.
            .map(|p| Vec3::new(p.x, (p.y + height * 0.5).max(0.0), p.z))
            .collect()
        })
        .collect();
    build.add_grid(&rings, FOOT_CHART[index], 6 + index as u16);
}

fn arms(build: &mut Build, detail: Detail) {
    for (index, side) in [-1.0f32, 1.0].into_iter().enumerate() {
        let flip = |p: Vec3| Vec3::new(p.x * side, p.y, p.z);
        // Shoulder to wrist: the deltoid, the taper to the elbow, the forearm's swell and the
        // narrow wrist.
        let path = sweep(
            &[
                (flip(Vec3::new(0.070, 1.410, 0.0)), 0.0400, 0.98),
                (flip(Vec3::new(0.146, 1.382, 0.0)), 0.0510, 0.95),
                (flip(Vec3::new(0.180, 1.298, -0.002)), 0.0455, 0.94),
                (flip(Vec3::new(0.198, 1.210, -0.003)), 0.0415, 0.93),
                (flip(Vec3::new(0.206, 1.135, -0.004)), 0.0380, 0.95),
                (flip(Vec3::new(0.213, 1.060, 0.0)), 0.0410, 0.90),
                (flip(Vec3::new(0.222, 0.975, 0.004)), 0.0345, 0.85),
                (flip(Vec3::new(0.232, 0.886, 0.006)), 0.0265, 0.72),
            ],
            detail.rings.max(8),
        );
        build.add_grid(
            &limb(&path, detail.limb_sides(), true, false),
            ARM_CHART[index],
            8 + index as u16,
        );
        hand(build, detail, side, index);
    }
}

fn hand(build: &mut Build, detail: Detail, side: f32, index: usize) {
    let flip = |p: Vec3| Vec3::new(p.x * side, p.y, p.z);
    let group = 10 + index as u16;
    let palm = sweep(
        &[
            (flip(Vec3::new(0.232, 0.886, 0.006)), 0.0260, 0.72),
            (flip(Vec3::new(0.234, 0.845, 0.008)), 0.0320, 0.50),
            (flip(Vec3::new(0.238, 0.790, 0.010)), 0.0330, 0.46),
            (flip(Vec3::new(0.239, 0.772, 0.011)), 0.0290, 0.44),
        ],
        10,
    );
    build.add_grid(
        &limb(&palm, detail.limb_sides(), false, true),
        HAND_CHART[index],
        group,
    );
    // Four fingers, slightly curled, and a thumb across the front of the palm.
    for finger in 0..4 {
        let across = (finger as f32 - 1.5) * 0.0175;
        let length = 0.0730 - (finger as f32 - 1.2).abs() * 0.0075;
        let radius = 0.0092 - finger as f32 * 0.0006;
        let root = flip(Vec3::new(0.238, 0.790, 0.010)) + Vec3::new(0.0, -0.004, across);
        let path = sweep(
            &[
                (root, radius, 0.92),
                (
                    root + Vec3::new(0.0, -length * 0.42, -0.004),
                    radius * 0.95,
                    0.92,
                ),
                (
                    root + Vec3::new(0.0, -length * 0.78, -0.011),
                    radius * 0.86,
                    0.92,
                ),
                (root + Vec3::new(0.0, -length, -0.020), radius * 0.62, 0.92),
            ],
            8,
        );
        build.add_grid(
            &limb(&path, detail.small_sides(), false, true),
            FINGER_CHART,
            group,
        );
    }
    let thumb_root = flip(Vec3::new(0.222, 0.848, -0.018));
    let thumb = sweep(
        &[
            (thumb_root, 0.0115, 0.95),
            (
                thumb_root + flip(Vec3::new(-0.004, 0.0, 0.0)) + Vec3::new(0.0, -0.022, -0.016),
                0.0105,
                0.95,
            ),
            (
                thumb_root + flip(Vec3::new(-0.006, 0.0, 0.0)) + Vec3::new(0.0, -0.044, -0.026),
                0.0080,
                0.95,
            ),
        ],
        6,
    );
    build.add_grid(
        &limb(&thumb, detail.small_sides(), false, true),
        FINGER_CHART,
        group,
    );
}

fn eyes(build: &mut Build, detail: Detail) {
    let rings = (detail.rings / 3).max(6);
    let sides = detail.limb_sides();
    for (index, eye) in [EYE, mirror(EYE)].into_iter().enumerate() {
        let centre = HEAD_CENTRE + eye;
        let grid: Vec<Vec<Vec3>> = (0..=rings)
            .map(|i| {
                let latitude = PI * i as f32 / rings as f32;
                let (sin, cos) = latitude.sin_cos();
                ring(
                    centre + Vec3::new(0.0, cos * EYE_RADIUS, 0.0),
                    Vec3::X,
                    Vec3::Z,
                    sides,
                    |angle| {
                        // The cornea: the front of the eye bulges very slightly.
                        let front = (-angle.sin()).max(0.0).powi(6) * sin.powi(4);
                        let radius = EYE_RADIUS * sin * (1.0 + 0.055 * front);
                        (radius, radius)
                    },
                )
            })
            .collect();
        let first = build.positions.len();
        build.add_grid(&grid, EYE_CHART, 12 + index as u16);
        // The grid's own chart is a longitude and a latitude; the eye's is the ball seen face
        // on. Drawing it from the positions is the only way to get it, because a grid row is a
        // latitude and the chart's rings are not.
        for vertex in first..build.positions.len() {
            let direction = (build.positions[vertex] - centre).normalize_or(Vec3::NEG_Z);
            build.uvs[vertex] = eye_uv(direction);
        }
    }
}

/// Where the margin of a lid sits, as a latitude on the eyeball, for a point `angle` around it.
fn lid_margin(angle: f32, outwards: f32, upper: bool) -> f32 {
    let front = (-angle.sin()).max(0.0);
    let across = angle.cos() * outwards;
    // The outer corner sits a little lower than the inner one.
    let tilt = 0.012 * across;
    let open = (0.5 - LID_OPEN) * front.powf(0.65);
    if upper {
        0.5 - open + tilt
    } else {
        0.5 + open + tilt
    }
}

/// The eyelids: caps just outside each eyeball, part of the head so that a blink is a shape on
/// the same mesh as the rest of the face. The margins meet at the corners of the eye and open
/// widest over the iris, which is what gives an eye its almond shape.
fn eyelids(build: &mut Build, detail: Detail) {
    let rings = (detail.rings / 5).max(3);
    let sides = detail.sides.max(16);
    for eye in [EYE, mirror(EYE)] {
        let centre = HEAD_CENTRE + eye;
        let outwards = eye.x.signum();
        for upper in [true, false] {
            let grid: Vec<Vec<Vec3>> = (0..=rings)
                .map(|i| {
                    let t = i as f32 / rings as f32;
                    (0..sides)
                        .map(|j| {
                            let angle = TAU * j as f32 / sides as f32;
                            let margin = lid_margin(angle, outwards, upper);
                            let from = if upper { 0.02 } else { 0.98 };
                            let latitude = PI * (from + (margin - from) * t);
                            let (sin, cos) = latitude.sin_cos();
                            // Thick where it meets the socket, thin at the margin.
                            let radius = EYE_RADIUS + 0.0013 + 0.0050 * (1.0 - t) * (1.0 - t);
                            centre
                                + Vec3::new(
                                    angle.cos() * sin * radius,
                                    cos * radius,
                                    angle.sin() * sin * radius,
                                )
                        })
                        .collect()
                })
                .collect();
            build.add_grid(&grid, LID_CHART, 14);
        }
    }
}

/// The lashes: a narrow band standing off the margin of each upper lid, curving up and out.
/// They are their own primitive because they want a cut-out material, not skin.
fn lashes(build: &mut Build, detail: Detail) {
    let sides = detail.sides.max(16);
    for eye in [EYE, mirror(EYE)] {
        let centre = HEAD_CENTRE + eye;
        let outwards = eye.x.signum();
        let grid: Vec<Vec<Vec3>> = (0..=3)
            .map(|i| {
                let t = i as f32 / 3.0;
                (0..sides)
                    .map(|j| {
                        let angle = TAU * j as f32 / sides as f32;
                        let front = (-angle.sin()).max(0.0);
                        let margin = lid_margin(angle, outwards, true);
                        let latitude = PI * (margin - 0.085 * t * front);
                        let (sin, cos) = latitude.sin_cos();
                        let radius = EYE_RADIUS + 0.0016 + 0.0030 * t * front;
                        centre
                            + Vec3::new(
                                angle.cos() * sin * radius,
                                cos * radius,
                                angle.sin() * sin * radius,
                            )
                    })
                    .collect()
            })
            .collect();
        build.add_grid(&grid, LASH_CHART, 14);
    }
}

/// Two arcs of teeth behind the lips, the lower one on the jaw so that it opens with it.
fn teeth(build: &mut Build, detail: Detail) {
    let sides = detail.limb_sides().max(10);
    for (upper, group) in [(true, 16u16), (false, 15u16)] {
        let y = if upper { -0.0620 } else { -0.0835 };
        let grid: Vec<Vec<Vec3>> = (0..=2)
            .map(|i| {
                let t = i as f32 / 2.0;
                let height = if upper { -0.010 * t } else { 0.010 * t };
                (0..sides)
                    .map(|j| {
                        // Half a turn across the front of the mouth, from corner to corner.
                        let angle = PI * (0.1 + 0.8 * j as f32 / (sides - 1) as f32);
                        let x = -angle.cos() * 0.0245;
                        let z = -0.0680 - angle.sin() * 0.0180 + 0.0060 * t;
                        HEAD_CENTRE + Vec3::new(x, y + height, z)
                    })
                    .collect()
            })
            .collect();
        build.add_grid(&grid, TEETH_CHART, group);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_skeleton_is_a_humanoid_at_rest() {
        let skeleton = skeleton();
        assert_eq!(skeleton.joints.len(), JOINTS);
        for matrix in skeleton.palette(&skeleton.rest_pose()) {
            assert!(matrix.abs_diff_eq(Mat4::IDENTITY, 1e-5));
        }
        let profile = ackee_anim::RetargetProfile::detect(&skeleton);
        assert!(ackee_anim::retarget::is_humanoid(&profile));
        assert_eq!(
            profile.roles.get("leftHand").map(String::as_str),
            Some("leftHand")
        );
        // Its left is -X, which is what facing -Z with +Y up means.
        let globals = skeleton.global_poses(&skeleton.rest_pose());
        assert!(globals[HAND_L].transform_point3(Vec3::ZERO).x < 0.0);
    }

    #[test]
    fn the_head_and_the_neck_share_their_seam() {
        let detail = Detail::coarse();
        let figure = build(detail);
        let seam = seam_ring(detail);
        // Every point of the seam is in the mesh exactly twice: once in the head's chart and
        // once in the neck's. The wrap column makes it four times for the point at u = 0.
        for (index, point) in seam.iter().enumerate() {
            let shared = figure
                .head
                .positions
                .iter()
                .filter(|p| crate::surface::weld_key(**p) == crate::surface::weld_key(*point))
                .count();
            let wanted = if index == 0 { 4 } else { 2 };
            assert_eq!(shared, wanted, "seam point {index} appears {shared} times");
        }
    }

    #[test]
    fn the_figure_stands_on_the_ground_and_is_the_height_it_says() {
        let figure = build(Detail::coarse());
        let meshes = meshes(&figure);
        let ys = meshes
            .iter()
            .flat_map(|(_, mesh)| mesh.positions.iter().map(|p| p[1]));
        let (low, high) = ys.fold((f32::MAX, f32::MIN), |(lo, hi), y| (lo.min(y), hi.max(y)));
        assert!(low.abs() < 1e-4, "the feet are on the ground: {low}");
        assert!((1.72..1.79).contains(&high), "about 1.75 m tall: {high}");
        for (name, mesh) in &meshes {
            assert!(mesh.is_skinned(), "{name} is skinned");
            for weights in &mesh.weights {
                let sum: f32 = weights.iter().sum();
                assert!((sum - 1.0).abs() < 1e-5, "{name}: weights sum to {sum}");
            }
        }
    }
}
