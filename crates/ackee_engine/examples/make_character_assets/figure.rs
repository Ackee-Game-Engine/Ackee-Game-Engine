//! The figure itself: the skeleton, the surfaces that make up the body, and where the atlas
//! puts each of them.
//!
//! The character is 1.75 m tall, stands with its feet on y = 0 and faces -Z (the direction an
//! entity with no rotation faces), in a relaxed A-pose. Lengths are metres throughout, and the
//! proportions are an adult figure's: the head is about an eighth of the height, the elbow
//! sits at the waist and the fingertips reach mid-thigh.

use std::f32::consts::{PI, TAU};
use std::sync::OnceLock;

use ackee_engine::core::math::Vec3;

use crate::mesh::{Bone, Chart, Mesh, Part, curve, falloff, ring, smoothstep, superellipse};

// ----- Skeleton --------------------------------------------------------------------------

pub const HIPS: usize = 0;
pub const SPINE: usize = 1;
pub const CHEST: usize = 2;
pub const NECK: usize = 3;
pub const HEAD: usize = 4;
pub const LID_L: usize = 5;
pub const LID_R: usize = 6;
pub const SHOULDER_L: usize = 7;
pub const UPPERARM_L: usize = 8;
pub const FOREARM_L: usize = 9;
pub const HAND_L: usize = 10;
pub const SHOULDER_R: usize = 11;
pub const UPPERARM_R: usize = 12;
pub const FOREARM_R: usize = 13;
pub const HAND_R: usize = 14;
pub const THIGH_L: usize = 15;
pub const SHIN_L: usize = 16;
pub const FOOT_L: usize = 17;
pub const THIGH_R: usize = 18;
pub const SHIN_R: usize = 19;
pub const FOOT_R: usize = 20;

/// Where the limbs bend and how far they reach, shared by the skeleton and the surfaces built
/// around it.
const SHOULDER: Vec3 = Vec3::new(0.172, 1.398, 0.0);
const ELBOW: Vec3 = Vec3::new(0.206, 1.135, -0.004);
const WRIST: Vec3 = Vec3::new(0.232, 0.886, 0.006);
const KNUCKLES: Vec3 = Vec3::new(0.238, 0.790, 0.010);
const HIP_JOINT: Vec3 = Vec3::new(0.092, 0.930, 0.0);
const KNEE: Vec3 = Vec3::new(0.098, 0.505, 0.004);
const ANKLE: Vec3 = Vec3::new(0.100, 0.085, -0.010);

/// The head's centre and the radii of the ellipsoid the face is sculpted out of.
pub const HEAD_CENTRE: Vec3 = Vec3::new(0.0, 1.638, 0.004);
const HEAD_RADII: Vec3 = Vec3::new(0.0765, 0.1120, 0.0965);
/// The left eye's centre, relative to [`HEAD_CENTRE`] (mirrored for the right).
pub const EYE: Vec3 = Vec3::new(0.0315, 0.0000, -0.0672);
pub const EYE_RADIUS: f32 = 0.0122;
/// How far round the eyeball the opening between the lids reaches, as a fraction of half a
/// turn: the upper lid's margin sits here and the lower lid's at `1 - LID_OPEN`.
const LID_OPEN: f32 = 0.360;

/// Mirrors a left-side point to the right.
pub fn mirror(p: Vec3) -> Vec3 {
    Vec3::new(-p.x, p.y, p.z)
}

pub fn skeleton() -> Vec<Bone> {
    let arm = |side: f32, first: usize| {
        let flip = |p: Vec3| Vec3::new(p.x * side, p.y, p.z);
        let left = side > 0.0;
        [
            Bone {
                name: if left { "shoulder.L" } else { "shoulder.R" },
                parent: Some(CHEST),
                head: flip(Vec3::new(0.038, 1.401, 0.0)),
                tail: flip(SHOULDER),
            },
            Bone {
                name: if left { "upperarm.L" } else { "upperarm.R" },
                parent: Some(first),
                head: flip(SHOULDER),
                tail: flip(ELBOW),
            },
            Bone {
                name: if left { "forearm.L" } else { "forearm.R" },
                parent: Some(first + 1),
                head: flip(ELBOW),
                tail: flip(WRIST),
            },
            Bone {
                name: if left { "hand.L" } else { "hand.R" },
                parent: Some(first + 2),
                head: flip(WRIST),
                tail: flip(Vec3::new(0.242, 0.712, 0.014)),
            },
        ]
    };
    let leg = |side: f32, first: usize| {
        let flip = |p: Vec3| Vec3::new(p.x * side, p.y, p.z);
        let left = side > 0.0;
        [
            Bone {
                name: if left { "thigh.L" } else { "thigh.R" },
                parent: Some(HIPS),
                head: flip(HIP_JOINT),
                tail: flip(KNEE),
            },
            Bone {
                name: if left { "shin.L" } else { "shin.R" },
                parent: Some(first),
                head: flip(KNEE),
                tail: flip(ANKLE),
            },
            Bone {
                name: if left { "foot.L" } else { "foot.R" },
                parent: Some(first + 1),
                head: flip(ANKLE),
                tail: flip(Vec3::new(0.100, 0.018, -0.115)),
            },
        ]
    };
    let mut bones = vec![
        Bone {
            name: "hips",
            parent: None,
            head: Vec3::new(0.0, 0.982, 0.0),
            tail: Vec3::new(0.0, 1.090, 0.0),
        },
        Bone {
            name: "spine",
            parent: Some(HIPS),
            head: Vec3::new(0.0, 1.090, -0.004),
            tail: Vec3::new(0.0, 1.232, 0.0),
        },
        Bone {
            name: "chest",
            parent: Some(SPINE),
            head: Vec3::new(0.0, 1.232, 0.0),
            tail: Vec3::new(0.0, 1.420, 0.004),
        },
        Bone {
            name: "neck",
            parent: Some(CHEST),
            head: Vec3::new(0.0, 1.432, 0.008),
            tail: Vec3::new(0.0, 1.530, 0.004),
        },
        Bone {
            name: "head",
            parent: Some(NECK),
            head: Vec3::new(0.0, 1.530, 0.004),
            tail: Vec3::new(0.0, 1.700, 0.004),
        },
        Bone {
            name: "lid.L",
            parent: Some(HEAD),
            head: HEAD_CENTRE + EYE,
            tail: HEAD_CENTRE + EYE + Vec3::new(0.0, 0.006, -0.012),
        },
        Bone {
            name: "lid.R",
            parent: Some(HEAD),
            head: HEAD_CENTRE + mirror(EYE),
            tail: HEAD_CENTRE + mirror(EYE) + Vec3::new(0.0, 0.006, -0.012),
        },
    ];
    bones.extend(arm(1.0, SHOULDER_L));
    bones.extend(arm(-1.0, SHOULDER_R));
    bones.extend(leg(1.0, THIGH_L));
    bones.extend(leg(-1.0, THIGH_R));
    bones
}

// ----- Texture atlas ----------------------------------------------------------------------

const fn chart(u0: f32, v0: f32, u1: f32, v1: f32) -> Chart {
    Chart { u0, v0, u1, v1 }
}

/// The head takes a quarter of the atlas to itself, and the sampling of the sphere it is
/// sculpted from bunches up around the face, so most of that quarter is the face.
const HEAD_CHART: Chart = chart(0.005, 0.005, 0.425, 0.425);
const TORSO_CHART: Chart = chart(0.430, 0.005, 0.750, 0.425);
const HIPS_CHART: Chart = chart(0.755, 0.005, 0.995, 0.245);
const NECK_CHART: Chart = chart(0.755, 0.250, 0.915, 0.410);
const EYE_CHART: Chart = chart(0.920, 0.250, 0.985, 0.315);
const LID_CHART: Chart = chart(0.920, 0.320, 0.985, 0.385);
const ARM_CHART: [Chart; 2] = [
    chart(0.005, 0.430, 0.205, 0.830),
    chart(0.210, 0.430, 0.410, 0.830),
];
const SLEEVE_CHART: [Chart; 2] = [
    chart(0.415, 0.430, 0.520, 0.630),
    chart(0.415, 0.635, 0.520, 0.835),
];
const LEG_CHART: [Chart; 2] = [
    chart(0.525, 0.430, 0.725, 0.830),
    chart(0.730, 0.430, 0.930, 0.830),
];
const HAND_CHART: [Chart; 2] = [
    chart(0.005, 0.835, 0.135, 0.995),
    chart(0.140, 0.835, 0.270, 0.995),
];
const FINGER_CHART: Chart = chart(0.275, 0.835, 0.475, 0.945);
const SHOE_CHART: [Chart; 2] = [
    chart(0.480, 0.840, 0.610, 0.995),
    chart(0.615, 0.840, 0.745, 0.995),
];
const HAIR_CHART: Chart = chart(0.750, 0.840, 0.995, 0.995);

// ----- The head ---------------------------------------------------------------------------

const HEAD_RINGS: usize = 112;
const HEAD_SIDES: usize = 160;

/// Where a longitude and latitude fall on the head. `u` runs around (0 at +X, a quarter at +Z
/// and three quarters at the face) and `v` from the crown (0) to under the chin (1). Both are
/// warped so that samples bunch up around the face, where the sculpting is finest.
fn head_direction(u: f32, v: f32) -> Vec3 {
    let longitude = TAU * u - 0.30 * (TAU * (u - 0.75)).sin();
    let latitude = PI * v - 0.17 * (TAU * (v - 0.42)).sin();
    let (sin_lat, cos_lat) = latitude.sin_cos();
    let (sin_lon, cos_lon) = longitude.sin_cos();
    Vec3::new(cos_lon * sin_lat, cos_lat, sin_lon * sin_lat)
}

/// The head's surface in the direction `dir`: an ellipsoid shaped into a skull and then
/// sculpted with a few dozen soft bumps and hollows. The result is in world space.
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

/// The sculpted head, sampled once on the grid the mesh uses. Placing anything on the face
/// looks it up here rather than inverting the sculpt.
fn head_grid() -> &'static Vec<Vec3> {
    static GRID: OnceLock<Vec<Vec3>> = OnceLock::new();
    GRID.get_or_init(|| {
        (0..=HEAD_RINGS)
            .flat_map(|i| {
                (0..HEAD_SIDES).map(move |j| {
                    head_surface(head_direction(
                        j as f32 / HEAD_SIDES as f32,
                        i as f32 / HEAD_RINGS as f32,
                    ))
                })
            })
            .collect()
    })
}

/// The outward normal of the head's surface, by difference.
fn head_normal(u: f32, v: f32) -> Vec3 {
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

fn head(mesh: &mut Mesh, skeleton: &[Bone]) {
    let grid = head_grid();
    let rings: Vec<Vec<Vec3>> = (0..=HEAD_RINGS)
        .map(|i| grid[i * HEAD_SIDES..(i + 1) * HEAD_SIDES].to_vec())
        .collect();
    mesh.add_grid(&rings, HEAD_CHART, Part::Face, &[HEAD, NECK], skeleton);
}

/// How much hair covers a point on the scalp, 0 to 1: a short cut over the crown and down the
/// back of the head, with a hairline that runs high across the forehead, dips at the temples
/// and falls away behind the ears.
pub fn hair_cover(p: Vec3) -> f32 {
    let q = p - HEAD_CENTRE;
    // The hairline: high at the forehead, lower round the sides, lower still at the back.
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
    // The hairline dips towards the corner of the brow at each temple.
    let temple = 0.016 * smoothstep(0.030, 0.070, q.x.abs()) * smoothstep(0.020, -0.050, q.z);
    let above = smoothstep(hairline - temple - 0.004, hairline - temple + 0.026, q.y);
    // Nothing grows over an ear or in front of one.
    let ear = 1.0
        - falloff(
            ((q - Vec3::new(q.x.signum() * 0.070, -0.018, 0.023)) / Vec3::new(0.030, 0.042, 0.032))
                .length(),
            1.0,
        );
    (above * ear).clamp(0.0, 1.0)
}

/// How far the hair shell stands off the scalp: thickest at the crown, and thinning to nothing
/// where the texture's alpha cuts it away, so that the hairline never shows an edge.
fn hair_thickness(p: Vec3) -> f32 {
    let q = p - HEAD_CENTRE;
    let volume =
        0.0105 + 0.0065 * smoothstep(0.0, 0.075, q.y) + 0.0045 * smoothstep(0.0, 0.06, q.z);
    smoothstep(0.34, 0.78, hair_cover(p)) * volume
}

fn hair(mesh: &mut Mesh, skeleton: &[Bone]) {
    const RINGS: usize = 56;
    const SIDES: usize = 96;
    // The shell covers the top two thirds of the head; the alpha in the texture cuts the
    // strands out along the hairline, so the window only has to be generous enough.
    let rings: Vec<Vec<Vec3>> = (0..=RINGS)
        .map(|i| {
            let v = i as f32 / RINGS as f32 * 0.70;
            (0..SIDES)
                .map(|j| {
                    let u = j as f32 / SIDES as f32;
                    let surface = head_surface(head_direction(u, v));
                    surface + head_normal(u, v) * (0.0012 + hair_thickness(surface))
                })
                .collect()
        })
        .collect();
    mesh.add_grid(&rings, HAIR_CHART, Part::Hair, &[HEAD], skeleton);
}

fn eyes(mesh: &mut Mesh, skeleton: &[Bone]) {
    const RINGS: usize = 24;
    const SIDES: usize = 32;
    for (eye, lid) in [(EYE, LID_L), (mirror(EYE), LID_R)] {
        let centre = HEAD_CENTRE + eye;
        let rings: Vec<Vec<Vec3>> = (0..=RINGS)
            .map(|i| {
                let latitude = PI * i as f32 / RINGS as f32;
                let (sin, cos) = latitude.sin_cos();
                ring(
                    centre + Vec3::new(0.0, cos * EYE_RADIUS, 0.0),
                    Vec3::X,
                    Vec3::Z,
                    SIDES,
                    |angle| {
                        // The cornea: the front of the eye bulges very slightly.
                        let front = (-angle.sin()).max(0.0).powi(6) * sin.powi(4);
                        let radius = EYE_RADIUS * sin * (1.0 + 0.055 * front);
                        (radius, radius)
                    },
                )
            })
            .collect();
        mesh.add_grid(&rings, EYE_CHART, Part::Eye, &[HEAD, lid], skeleton);
    }
}

/// The eyelids: caps just outside the eyeball, the upper one on its own bone so that it can
/// blink. Each lid's margin meets the other's at the corners of the eye and opens widest over
/// the iris, which is what gives an eye its almond shape; the texture darkens the margins into
/// a lash line.
fn eyelids(mesh: &mut Mesh, skeleton: &[Bone]) {
    const RINGS: usize = 10;
    const SIDES: usize = 48;
    for (eye, lid) in [(EYE, LID_L), (mirror(EYE), LID_R)] {
        let centre = HEAD_CENTRE + eye;
        let outwards = eye.x.signum();
        for upper in [true, false] {
            let rings: Vec<Vec<Vec3>> = (0..=RINGS)
                .map(|i| {
                    let t = i as f32 / RINGS as f32;
                    (0..SIDES)
                        .map(|j| {
                            let angle = TAU * j as f32 / SIDES as f32;
                            // How far round the front of the eye this is: 1 over the middle
                            // of the opening, 0 at either corner and behind them.
                            let front = (-angle.sin()).max(0.0);
                            let across = angle.cos() * outwards;
                            // The outer corner sits a little lower than the inner one.
                            let tilt = 0.012 * across;
                            let open = (0.5 - LID_OPEN) * front.powf(0.65);
                            let margin = if upper {
                                0.5 - open + tilt
                            } else {
                                0.5 + open + tilt
                            };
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
            let bones: &[usize] = if upper { &[lid] } else { &[HEAD] };
            mesh.add_grid(&rings, LID_CHART, Part::Lid, bones, skeleton);
        }
    }
}

// ----- Body -------------------------------------------------------------------------------

/// A stack of rings along Y: `profile` gives the ring's centre, half width, half depth and how
/// square its cross section is at a height.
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

/// The shirt, from the hem to the collar, shaped by the ribcage, the chest and the shoulders,
/// and pinched shut at both ends inside the neck and the trousers.
fn torso(mesh: &mut Mesh, skeleton: &[Bone]) {
    let heights: Vec<f32> = (0..=40).map(|i| 0.898 + i as f32 * 0.0142).collect();
    let rings = stack(&heights, 64, |y| {
        // The spine's curve: the hips tip back, the waist comes forward, the chest leans back.
        let z = curve(
            &[(0.90, 0.006), (1.02, -0.008), (1.20, -0.002), (1.44, 0.010)],
            y,
        );
        let rx = curve(
            &[
                (0.898, 0.1620),
                (0.94, 0.1595),
                (0.98, 0.1455),
                (1.05, 0.1400),
                (1.16, 0.1495),
                (1.27, 0.1665),
                (1.35, 0.1775),
                (1.40, 0.1730),
                (1.440, 0.1000),
                (1.462, 0.0560),
                (1.468, 0.0330),
            ],
            y,
        );
        let rz = curve(
            &[
                (0.898, 0.1215),
                (0.94, 0.1195),
                (0.98, 0.1090),
                (1.05, 0.1025),
                (1.16, 0.1105),
                (1.27, 0.1210),
                (1.35, 0.1175),
                (1.40, 0.1060),
                (1.440, 0.0780),
                (1.462, 0.0540),
                (1.468, 0.0330),
            ],
            y,
        );
        let power = curve(&[(0.85, 2.6), (1.10, 2.8), (1.36, 3.0), (1.45, 2.2)], y);
        (Vec3::new(0.0, y, z), rx, rz, power)
    });
    mesh.add_grid(
        &rings,
        TORSO_CHART,
        Part::Shirt,
        &[HIPS, SPINE, CHEST, NECK, SHOULDER_L, SHOULDER_R],
        skeleton,
    );
}

/// The trousers from the waist to mid-thigh: a tube that pinches front and back as it falls,
/// which splits it into two legs.
fn hips(mesh: &mut Mesh, skeleton: &[Bone]) {
    let heights: Vec<f32> = (0..=26).map(|i| 1.010 - i as f32 * 0.0090).collect();
    let rings: Vec<Vec<Vec3>> = heights
        .iter()
        .map(|&y| {
            // 0 at the waist, 1 by the time the legs have separated.
            let split = smoothstep(0.895, 0.800, y);
            let rx = curve(
                &[
                    (0.80, 0.1360),
                    (0.86, 0.1455),
                    (0.94, 0.1520),
                    (1.01, 0.1390),
                ],
                y,
            );
            let rz = curve(
                &[
                    (0.80, 0.1000),
                    (0.86, 0.1080),
                    (0.94, 0.1135),
                    (1.01, 0.1010),
                ],
                y,
            );
            let z = curve(&[(0.80, 0.004), (0.94, 0.006), (1.01, -0.004)], y);
            ring(Vec3::new(0.0, y, z), Vec3::X, Vec3::Z, 64, |angle| {
                let (mut ex, mut ez) = superellipse(angle, rx, rz, 2.7);
                // Pinch the front and the back towards the middle so two legs emerge.
                let pinch = split * (1.0 - angle.cos().abs()).powi(2);
                let inner = split * (1.0 - angle.sin().abs());
                ex *= 1.0 - 0.34 * inner;
                ez *= 1.0 - 0.62 * pinch;
                (ex, ez)
            })
        })
        .collect();
    mesh.add_grid(
        &rings,
        HIPS_CHART,
        Part::Trousers,
        &[HIPS, SPINE, THIGH_L, THIGH_R],
        skeleton,
    );
}

/// A limb: rings swept along a path of (position, radius, depth ratio) samples. The rings turn
/// with the path, so elbows and knees stay round.
fn limb(path: &[(Vec3, f32, f32)], sides: usize, cap_start: bool, cap_end: bool) -> Vec<Vec<Vec3>> {
    let mut rings = Vec::new();
    for (index, &(centre, radius, depth)) in path.iter().enumerate() {
        let previous = path[index.saturating_sub(1)].0;
        let next = path[(index + 1).min(path.len() - 1)].0;
        let along = (next - previous).normalize_or(Vec3::NEG_Y);
        let x = along.cross(Vec3::Z).normalize_or(Vec3::X);
        let z = x.cross(along).normalize_or(Vec3::Z);
        let closed = (cap_start && index == 0) || (cap_end && index == path.len() - 1);
        let scale = if closed { 0.001 } else { 1.0 };
        rings.push(ring(centre, x, z, sides, |angle| {
            superellipse(angle, radius * scale, radius * depth * scale, 2.2)
        }));
    }
    rings
}

/// Samples a path through control points, each with a radius and a depth ratio.
fn sweep(points: &[(Vec3, f32, f32)], steps: usize) -> Vec<(Vec3, f32, f32)> {
    (0..=steps)
        .map(|step| {
            let t = step as f32 / steps as f32 * (points.len() - 1) as f32;
            let index = (t.floor() as usize).min(points.len() - 2);
            let f = t - index as f32;
            let eased = f * f * (3.0 - 2.0 * f);
            let (p0, r0, d0) = points[index];
            let (p1, r1, d1) = points[index + 1];
            (
                p0.lerp(p1, eased),
                r0 + (r1 - r0) * eased,
                d0 + (d1 - d0) * eased,
            )
        })
        .collect()
}

fn arms(mesh: &mut Mesh, skeleton: &[Bone]) {
    for (index, side) in [1.0f32, -1.0].into_iter().enumerate() {
        let flip = |p: Vec3| Vec3::new(p.x * side, p.y, p.z);
        let left = side > 0.0;
        let bones = [
            CHEST,
            if left { SHOULDER_L } else { SHOULDER_R },
            if left { UPPERARM_L } else { UPPERARM_R },
            if left { FOREARM_L } else { FOREARM_R },
            if left { HAND_L } else { HAND_R },
        ];
        // Shoulder to wrist: the deltoid, the taper to the elbow, the forearm's swell and the
        // narrow wrist.
        let path = sweep(
            &[
                (flip(Vec3::new(0.086, 1.404, 0.0)), 0.0380, 0.98),
                (flip(Vec3::new(0.146, 1.382, 0.0)), 0.0530, 0.95),
                (flip(Vec3::new(0.180, 1.298, -0.002)), 0.0480, 0.94),
                (flip(Vec3::new(0.198, 1.210, -0.003)), 0.0440, 0.93),
                (flip(ELBOW), 0.0405, 0.95),
                (flip(Vec3::new(0.213, 1.060, 0.0)), 0.0435, 0.90),
                (flip(Vec3::new(0.222, 0.975, 0.004)), 0.0365, 0.85),
                (flip(WRIST), 0.0275, 0.72),
            ],
            26,
        );
        // The sleeve of the shirt covers the shoulder and the upper arm; the hem turns back
        // onto the arm so that no one can see inside it.
        const HEM: usize = 12;
        let sleeve: Vec<(Vec3, f32, f32)> = path[..=HEM]
            .iter()
            .map(|&(centre, radius, depth)| (centre, radius + 0.0035, depth))
            .collect();
        let arm_rings = limb(&path, 32, true, false);
        let mut sleeve_rings = limb(&sleeve, 32, true, false);
        sleeve_rings.push(arm_rings[HEM].clone());
        mesh.add_grid(
            &sleeve_rings,
            SLEEVE_CHART[index],
            Part::Shirt,
            &bones,
            skeleton,
        );
        mesh.add_grid(
            &arm_rings[HEM..],
            ARM_CHART[index],
            Part::Skin,
            &bones,
            skeleton,
        );
        hand(mesh, skeleton, side, index);
    }
}

fn hand(mesh: &mut Mesh, skeleton: &[Bone], side: f32, index: usize) {
    let flip = |p: Vec3| Vec3::new(p.x * side, p.y, p.z);
    let left = side > 0.0;
    let bones = [
        if left { HAND_L } else { HAND_R },
        if left { FOREARM_L } else { FOREARM_R },
    ];
    // The palm: a flattened block from the wrist to the knuckles.
    let palm = sweep(
        &[
            (flip(WRIST), 0.0270, 0.72),
            (flip(Vec3::new(0.234, 0.845, 0.008)), 0.0330, 0.50),
            (flip(KNUCKLES), 0.0340, 0.46),
            (flip(Vec3::new(0.239, 0.772, 0.011)), 0.0300, 0.44),
        ],
        14,
    );
    mesh.add_grid(
        &limb(&palm, 28, false, true),
        HAND_CHART[index],
        Part::Skin,
        &bones,
        skeleton,
    );
    // Four fingers, slightly curled, and a thumb across the front of the palm.
    for finger in 0..4 {
        let across = (finger as f32 - 1.5) * 0.0175;
        let length = 0.0730 - (finger as f32 - 1.2).abs() * 0.0075;
        let radius = 0.0092 - finger as f32 * 0.0006;
        let root = flip(KNUCKLES) + Vec3::new(0.0, -0.004, across);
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
            10,
        );
        mesh.add_grid(
            &limb(&path, 16, false, true),
            FINGER_CHART,
            Part::Skin,
            &bones,
            skeleton,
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
        8,
    );
    mesh.add_grid(
        &limb(&thumb, 16, false, true),
        FINGER_CHART,
        Part::Skin,
        &bones,
        skeleton,
    );
}

fn legs(mesh: &mut Mesh, skeleton: &[Bone]) {
    for (index, side) in [1.0f32, -1.0].into_iter().enumerate() {
        let flip = |p: Vec3| Vec3::new(p.x * side, p.y, p.z);
        let left = side > 0.0;
        let bones = [
            HIPS,
            if left { THIGH_L } else { THIGH_R },
            if left { SHIN_L } else { SHIN_R },
            if left { FOOT_L } else { FOOT_R },
        ];
        // Hip to ankle: the thigh, the knee, the calf and the trouser hem.
        let path = sweep(
            &[
                (flip(Vec3::new(0.088, 0.940, 0.004)), 0.0900, 0.98),
                (flip(Vec3::new(0.092, 0.840, 0.004)), 0.0855, 0.97),
                (flip(Vec3::new(0.096, 0.680, 0.002)), 0.0730, 0.97),
                (flip(KNEE), 0.0625, 0.98),
                (flip(Vec3::new(0.100, 0.420, -0.004)), 0.0655, 0.96),
                (flip(Vec3::new(0.101, 0.300, -0.006)), 0.0570, 0.95),
                (flip(Vec3::new(0.100, 0.170, -0.010)), 0.0450, 0.94),
                (flip(Vec3::new(0.100, 0.110, -0.010)), 0.0425, 0.94),
            ],
            26,
        );
        mesh.add_grid(
            &limb(&path, 32, true, false),
            LEG_CHART[index],
            Part::Trousers,
            &bones,
            skeleton,
        );
        shoe(mesh, skeleton, side, index);
    }
}

fn shoe(mesh: &mut Mesh, skeleton: &[Bone], side: f32, index: usize) {
    let bone = if side > 0.0 { FOOT_L } else { FOOT_R };
    // Rings along the shoe, from the heel behind to the toe in front, standing on y = 0.
    let steps = 22;
    let rings: Vec<Vec<Vec3>> = (0..=steps)
        .map(|step| {
            let z = 0.058 - step as f32 / steps as f32 * 0.248;
            let height = curve(
                &[
                    (-0.20, 0.046),
                    (-0.16, 0.052),
                    (-0.04, 0.074),
                    (0.02, 0.098),
                    (0.060, 0.078),
                ],
                z,
            );
            let width = curve(
                &[
                    (-0.20, 0.038),
                    (-0.16, 0.045),
                    (-0.06, 0.049),
                    (0.02, 0.044),
                    (0.060, 0.033),
                ],
                z,
            );
            let lift = curve(
                &[(-0.24, 0.012), (-0.18, 0.004), (0.02, 0.0), (0.065, 0.006)],
                z,
            );
            let centre = Vec3::new(0.100 * side, lift, z);
            ring(centre, Vec3::X, Vec3::Y, 28, |angle| {
                superellipse(angle, width, height * 0.5, 3.4)
            })
            .into_iter()
            // A sole that flattens where it meets the ground.
            .map(|p| Vec3::new(p.x, (p.y + height * 0.5).max(0.0), p.z))
            .collect()
        })
        .collect();
    mesh.add_grid(&rings, SHOE_CHART[index], Part::Shoe, &[bone], skeleton);
}

fn neck(mesh: &mut Mesh, skeleton: &[Bone]) {
    let heights: Vec<f32> = (0..=18).map(|i| 1.335 + i as f32 * 0.0133).collect();
    let rings = stack(&heights, 32, |y| {
        let rx = curve(
            &[
                (1.335, 0.0690),
                (1.400, 0.0520),
                (1.480, 0.0445),
                (1.575, 0.0440),
            ],
            y,
        );
        let rz = curve(
            &[
                (1.335, 0.0680),
                (1.400, 0.0515),
                (1.480, 0.0465),
                (1.575, 0.0470),
            ],
            y,
        );
        let z = curve(&[(1.335, 0.004), (1.48, 0.008), (1.575, 0.006)], y);
        (Vec3::new(0.0, y, z), rx, rz, 2.3)
    });
    mesh.add_grid(
        &rings,
        NECK_CHART,
        Part::Skin,
        &[NECK, HEAD, CHEST],
        skeleton,
    );
}

/// Builds the whole figure.
pub fn build(skeleton: &[Bone]) -> Mesh {
    let mut mesh = Mesh::default();
    torso(&mut mesh, skeleton);
    hips(&mut mesh, skeleton);
    legs(&mut mesh, skeleton);
    arms(&mut mesh, skeleton);
    neck(&mut mesh, skeleton);
    head(&mut mesh, skeleton);
    eyes(&mut mesh, skeleton);
    eyelids(&mut mesh, skeleton);
    hair(&mut mesh, skeleton);
    mesh.smooth_normals();
    mesh
}
