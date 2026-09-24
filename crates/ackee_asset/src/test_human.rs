//! A generated human for tests and benchmarks: everything a production character file has
//! that the eleven-joint robot does not.
//!
//! 150 joints (a humanoid with fingers, twist bones, forty face bones and a chain of helper
//! bones), six primitives over five materials, eight influences on the body and the head,
//! the fifty-two ARKit morph targets on the head, vertex colours on the hair, a material
//! variant on the clothes, and clips with linear, cubic-spline and morph weight keys. It is
//! no beauty -- tubes, spheres and a box -- but it is shaped like the data, which is what the
//! import, cooking, skinning and crowd tests need, and it is made of arithmetic, so it costs
//! the repository nothing and carries no licence.
//!
//! It stands 1.75 m tall with its feet on y = 0, arms out in a T along X, facing -Z (its
//! left is -X), in metres.

use glam::{Mat4, Quat, Vec3};

use crate::animation::{
    AnimationClip, Channel, Joint, JointPose, Keyframes, MorphChannel, Skeleton,
};
use crate::face::ARKIT_SHAPES;
use crate::mesh::{ImageData, MaterialData, MeshData, ModelData, MorphTarget, Primitive};
use crate::{TextureData, TextureRef};

/// The joints the figure always has; [`TestHumanOptions::joints`] below this is raised to it.
pub const CORE_JOINTS: usize = 103;

/// Material indices of the generated model.
pub const SKIN: usize = 0;
pub const EYES: usize = 1;
pub const TEETH: usize = 2;
pub const HAIR: usize = 3;
pub const CLOTH: usize = 4;

#[derive(Debug, Clone, Copy)]
pub struct TestHumanOptions {
    /// The total joint count: the figure's own plus a chain of helper bones down its back.
    pub joints: usize,
    /// Vertices around each tube and sphere; 8 is coarse, 24 is a mesh worth timing.
    pub segments: u32,
    /// Whether the helper bones carry geometry. Off, they hang weightless down the back, the
    /// way a rig's helpers usually do, and no vertex names one. On, they coil around the body
    /// as a helix and a seventh primitive, a harness tube along the coil, is bound to them --
    /// so a skeleton of a thousand joints has vertices weighted to joint 1,000, which is what a
    /// palette test needs and what a figure whose deep joints are all weightless never shows.
    pub helper_harness: bool,
    /// Joints the body and the head are bound to per vertex: eight, what Phase 20 imported, or
    /// up to twelve, what Unreal allows by default and the Full tier skins since Phase 25.
    pub influences: usize,
}

impl Default for TestHumanOptions {
    fn default() -> Self {
        Self {
            joints: 150,
            segments: 8,
            helper_harness: false,
            influences: 8,
        }
    }
}

/// Material index of the harness, where the figure has one: it wears the cloth.
pub const HARNESS: usize = CLOTH;

const IDENTITY: [[f32; 4]; 4] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

/// Builds the figure.
pub fn test_human(options: TestHumanOptions) -> ModelData {
    let skeleton = skeleton(options.joints.max(CORE_JOINTS), options.helper_harness);
    let globals = skeleton.global_poses(&skeleton.rest_pose());
    let origin = |name: &str| {
        let joint = skeleton.joint_index(name).expect("a joint of the figure");
        globals[joint].transform_point3(Vec3::ZERO)
    };
    let body_joints: Vec<usize> = (0..skeleton.joints.len())
        .filter(|&j| {
            let name = &skeleton.joints[j].name;
            !(name.starts_with("face")
                || name.starts_with("helper")
                || name.ends_with("Eye")
                || name == "jaw")
        })
        .collect();
    let head_joints: Vec<usize> = (0..skeleton.joints.len())
        .filter(|&j| {
            let name = &skeleton.joints[j].name;
            name.starts_with("face") || matches!(name.as_str(), "head" | "neck" | "jaw")
        })
        .collect();
    let bind = |mesh: &mut MeshData, candidates: &[usize], influences: usize| {
        bind_nearest(mesh, &globals, candidates, influences);
    };
    let segments = options.segments.max(3);

    // The body: a tube along every bone that has somewhere to go.
    let mut body = MeshData::default();
    let mut clothes = MeshData::default();
    for (index, joint) in skeleton.joints.iter().enumerate() {
        let Some(parent) = joint.parent else { continue };
        if !body_joints.contains(&index) || !body_joints.contains(&parent) {
            continue;
        }
        let (from, to) = (
            globals[parent].transform_point3(Vec3::ZERO),
            globals[index].transform_point3(Vec3::ZERO),
        );
        let name = joint.name.as_str();
        let radius = match name {
            "spine" | "chest" | "upperChest" => 0.13,
            "neck" | "head" => 0.05,
            n if n.contains("UpperLeg") || n.contains("LowerLeg") => 0.07,
            n if n.contains("Foot") || n.contains("Toes") => 0.045,
            n if n.contains("Arm") || n.contains("Shoulder") => 0.045,
            n if n.contains("Hand") => 0.035,
            _ => 0.012,
        };
        append(&mut body, tube(from, to, radius, segments, 3));
        if matches!(name, "spine" | "chest" | "upperChest")
            || name.contains("LowerLeg")
            || name.contains("UpperLegTwist")
        {
            append(&mut clothes, tube(from, to, radius * 1.18, segments, 3));
        }
    }
    let influences = options.influences.clamp(1, 12);
    bind(&mut body, &body_joints, influences);
    bind(&mut clothes, &body_joints, 4);
    // Painted for the cloth simulation below the waist, pinned above it.
    clothes.cloth = clothes
        .positions
        .iter()
        .map(|p| ((0.95 - p[1]) / 0.4).clamp(0.0, 1.0))
        .collect();

    // The head, with the fifty-two shapes.
    let head_centre = origin("head") + Vec3::new(0.0, 0.06, 0.0);
    let mut head = sphere_at(head_centre, 0.10, segments * 3, segments * 2);
    bind(&mut head, &head_joints, influences);
    head.morph_targets = ARKIT_SHAPES
        .iter()
        .enumerate()
        .map(|(index, name)| shape(&head, head_centre, index, name))
        .collect();

    let mut eyes = MeshData::default();
    for name in ["leftEye", "rightEye"] {
        let mut eye = sphere_at(origin(name), 0.012, segments, segments);
        let joint = skeleton.joint_index(name).expect("an eye");
        bind(&mut eye, &[joint], 1);
        append(&mut eyes, eye);
    }

    let mut teeth = MeshData::cube(0.03);
    let jaw = origin("jaw") + Vec3::new(0.0, 0.0, -0.05);
    teeth
        .positions
        .iter_mut()
        .for_each(|p| *p = (Vec3::from(*p) * Vec3::new(1.4, 0.4, 0.6) + jaw).to_array());
    bind(
        &mut teeth,
        &[skeleton.joint_index("jaw").expect("a jaw")],
        1,
    );

    // A cap of hair, darker at the roots: the vertex colours.
    let mut hair = sphere_at(head_centre, 0.107, segments * 2, segments * 2);
    keep_triangles(&mut hair, |p| p.y > head_centre.y + 0.02);
    hair.colors = hair
        .positions
        .iter()
        .map(|p| {
            let t = ((p[1] - head_centre.y) / 0.107).clamp(0.0, 1.0);
            [
                0.4 + 0.6 * (1.0 - t),
                0.4 + 0.6 * (1.0 - t),
                0.4 + 0.6 * (1.0 - t),
                1.0,
            ]
        })
        .collect();
    bind(
        &mut hair,
        &[skeleton.joint_index("head").expect("a head")],
        1,
    );

    let material = |name: &str, colour: [f32; 4], roughness: f32| MaterialData {
        name: Some(name.into()),
        base_color_factor: colour,
        metallic_factor: 0.0,
        roughness_factor: roughness,
        ..Default::default()
    };
    let mut skin = material("Skin", [1.0, 1.0, 1.0, 1.0], 0.55);
    skin.base_color_texture = Some(TextureRef::new(0));
    let named = |mesh: MeshData, material: usize, name: &str| Primitive {
        mesh,
        material: Some(material),
        transform: IDENTITY,
        name: Some(name.into()),
        variant_materials: Vec::new(),
    };
    let mut clothes = named(clothes, CLOTH, "Clothes");
    clothes.variant_materials = vec![(1, TEETH)];
    let mut primitives = vec![
        named(body, SKIN, "Body"),
        named(head, SKIN, "Head"),
        named(eyes, EYES, "Eyes"),
        named(teeth, TEETH, "Teeth"),
        named(hair, HAIR, "Hair"),
        clothes,
    ];
    if options.helper_harness {
        let helpers: Vec<usize> = (CORE_JOINTS..skeleton.joints.len()).collect();
        if helpers.len() > 1 {
            primitives.push(named(
                harness(&globals, &helpers, segments),
                HARNESS,
                "Harness",
            ));
        }
    }

    ModelData {
        primitives,
        materials: vec![
            skin,
            material("Eyes", [0.9, 0.9, 0.95, 1.0], 0.1),
            material("Teeth", [0.95, 0.93, 0.88, 1.0], 0.3),
            material("Hair", [0.25, 0.16, 0.1, 1.0], 0.6),
            material("Cloth", [0.2, 0.3, 0.5, 1.0], 0.85),
        ],
        images: vec![TextureData::Image(skin_image())],
        animations: clips(&skeleton),
        skeleton: Some(skeleton),
        morph_names: ARKIT_SHAPES.iter().map(|&name| name.to_owned()).collect(),
        morph_defaults: vec![0.0; ARKIT_SHAPES.len()],
        variants: vec!["Casual".into(), "Formal".into()],
        copyright: Some("Generated by Ackee Engine; no rights reserved (CC0)".into()),
    }
}

/// The same figure as a binary glTF, which is how the importer meets it.
pub fn test_human_glb(options: TestHumanOptions) -> Vec<u8> {
    crate::export_glb(&test_human(options))
}

fn skeleton(total: usize, helix: bool) -> Skeleton {
    let mut joints: Vec<Joint> = Vec::new();
    // By name, through a map: a skeleton of seventy thousand joints is one of the tests, and a
    // search from the front for each parent would make building it quadratic.
    let mut index: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut add = |name: String, parent: Option<&str>, offset: Vec3, joints: &mut Vec<Joint>| {
        let parent = parent.map(|p| *index.get(p).expect("parents are added first"));
        index.insert(name.clone(), joints.len());
        joints.push(Joint {
            name,
            parent,
            rest: JointPose {
                translation: offset,
                ..Default::default()
            },
        });
    };
    let v = Vec3::new;
    add("hips".into(), None, v(0.0, 0.95, 0.0), &mut joints);
    for (name, parent, offset) in [
        ("spine", "hips", v(0.0, 0.10, 0.0)),
        ("chest", "spine", v(0.0, 0.15, 0.0)),
        ("upperChest", "chest", v(0.0, 0.15, 0.0)),
        ("neck", "upperChest", v(0.0, 0.15, 0.0)),
        ("head", "neck", v(0.0, 0.10, 0.0)),
        ("jaw", "head", v(0.0, 0.03, -0.03)),
        ("leftEye", "head", v(-0.032, 0.08, -0.088)),
        ("rightEye", "head", v(0.032, 0.08, -0.088)),
    ] {
        add(name.into(), Some(parent), offset, &mut joints);
    }
    for (side, x) in [("left", -1.0f32), ("right", 1.0)] {
        let n = |part: &str| format!("{side}{part}");
        let limb = [
            ("Shoulder", "upperChest".to_owned(), v(0.05 * x, 0.10, 0.0)),
            ("UpperArm", n("Shoulder"), v(0.12 * x, 0.0, 0.0)),
            ("UpperArmTwist", n("UpperArm"), v(0.14 * x, 0.0, 0.0)),
            ("LowerArm", n("UpperArm"), v(0.28 * x, 0.0, 0.0)),
            ("LowerArmTwist", n("LowerArm"), v(0.13 * x, 0.0, 0.0)),
            ("Hand", n("LowerArm"), v(0.26 * x, 0.0, 0.0)),
            ("UpperLeg", "hips".to_owned(), v(0.09 * x, -0.05, 0.0)),
            ("UpperLegTwist", n("UpperLeg"), v(0.0, -0.21, 0.0)),
            ("LowerLeg", n("UpperLeg"), v(0.0, -0.42, 0.0)),
            ("LowerLegTwist", n("LowerLeg"), v(0.0, -0.21, 0.0)),
            ("Foot", n("LowerLeg"), v(0.0, -0.42, 0.0)),
            ("Toes", n("Foot"), v(0.0, -0.05, -0.12)),
        ];
        for (part, parent, offset) in limb {
            add(n(part), Some(&parent), offset, &mut joints);
        }
        for (f, finger) in ["Thumb", "Index", "Middle", "Ring", "Little"]
            .iter()
            .enumerate()
        {
            let z = (f as f32 - 2.0) * 0.02;
            let mut parent = n("Hand");
            for (s, segment) in ["Proximal", "Intermediate", "Distal"].iter().enumerate() {
                let offset = if s == 0 {
                    v(0.09 * x, 0.0, z)
                } else {
                    v(0.03 * x, 0.0, 0.0)
                };
                let name = n(&format!("{finger}{segment}"));
                add(name.clone(), Some(&parent), offset, &mut joints);
                parent = name;
            }
        }
    }
    // Forty face bones in rings on the front of the head.
    for i in 0..40 {
        let angle = i as f32 / 40.0 * std::f32::consts::TAU * 3.0;
        let radius = 0.02 + 0.06 * (i as f32 / 40.0);
        add(
            format!("face{i:02}"),
            Some("head"),
            v(angle.cos() * radius, 0.06 + angle.sin() * radius, -0.09),
            &mut joints,
        );
    }
    debug_assert_eq!(joints.len(), CORE_JOINTS);
    // Helper bones: a chain hanging down the back, the way a cape or a tail is rigged -- or,
    // for a harness, coiled around the body from the chest to the knees, six turns of it.
    //
    // A chain is at most HELPER_CHAIN joints deep before the next one starts again from the
    // upper chest: a skeleton tens of thousands of joints deep is not one anybody rigs, and
    // every tool that walks a hierarchy recursively (the importer included) would run out of
    // stack on it before the test got to count its joints.
    const HELPER_CHAIN: usize = 256;
    let upper_chest = v(0.0, 1.35, 0.0);
    let helpers = total.saturating_sub(CORE_JOINTS);
    let place = |i: usize| match helix {
        true => {
            let t = i as f32 / helpers.max(1) as f32;
            let angle = t * 6.0 * std::f32::consts::TAU;
            v(0.22 * angle.sin(), 1.35 - 0.9 * t, 0.22 * angle.cos())
        }
        false => upper_chest + v(0.0, -0.006 * i as f32, 0.14),
    };
    for i in 0..helpers {
        let (parent, from) = match i % HELPER_CHAIN {
            0 => ("upperChest".to_owned(), upper_chest),
            _ => (format!("helper{:03}", i - 1), place(i - 1)),
        };
        // The hanging chain's steps are written as they always were, so the figure below a
        // chain's length is the one the older tests were written against, to the bit.
        let offset = match (helix, i) {
            (false, 0) => v(0.0, 0.0, 0.14),
            (false, i) if i % HELPER_CHAIN != 0 => v(0.0, -0.006, 0.0),
            _ => place(i) - from,
        };
        let name = format!("helper{i:03}");
        add(name, Some(&parent), offset, &mut joints);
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

/// An open tube from `from` to `to`.
fn tube(from: Vec3, to: Vec3, radius: f32, segments: u32, rings: u32) -> MeshData {
    let axis = (to - from).normalize_or(Vec3::Y);
    let side = axis.any_orthonormal_vector();
    let other = axis.cross(side);
    let mut mesh = MeshData::default();
    for ring in 0..=rings {
        let t = ring as f32 / rings as f32;
        for segment in 0..=segments {
            let angle = segment as f32 / segments as f32 * std::f32::consts::TAU;
            let normal = side * angle.cos() + other * angle.sin();
            mesh.positions
                .push((from.lerp(to, t) + normal * radius).to_array());
            mesh.normals.push(normal.to_array());
            mesh.uvs.push([segment as f32 / segments as f32, t]);
        }
    }
    let columns = segments + 1;
    for ring in 0..rings {
        for segment in 0..segments {
            let a = ring * columns + segment;
            let b = a + columns;
            mesh.indices
                .extend_from_slice(&[a, a + 1, b, a + 1, b + 1, b]);
        }
    }
    mesh
}

fn sphere_at(centre: Vec3, radius: f32, segments: u32, rings: u32) -> MeshData {
    let mut mesh = MeshData::sphere(radius, segments, rings);
    mesh.positions
        .iter_mut()
        .for_each(|p| *p = (Vec3::from(*p) + centre).to_array());
    mesh.tangents.clear();
    mesh
}

/// Keeps the triangles whose three corners pass `keep` (vertices stay; a few go unused).
fn keep_triangles(mesh: &mut MeshData, keep: impl Fn(Vec3) -> bool) {
    let positions = &mesh.positions;
    mesh.indices = mesh
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .filter(|tri| tri.iter().all(|&i| keep(Vec3::from(positions[i as usize]))))
        .flatten()
        .copied()
        .collect();
}

/// A tube along a chain of joints, a stretch between each two: the ring at joint `k` is bound
/// wholly to `k` and the ring at `k + 1` to `k + 1`, so the stretch between them follows both.
/// Bound here rather than by [`bind_nearest`], which would compare every vertex with every joint
/// of a chain a thousand long.
fn harness(globals: &[Mat4], chain: &[usize], segments: u32) -> MeshData {
    let mut mesh = MeshData::default();
    for pair in chain.windows(2) {
        let [from, to] = [pair[0], pair[1]].map(|j| globals[j].transform_point3(Vec3::ZERO));
        let piece = tube(from, to, 0.012, segments.min(6), 1);
        let rings = piece.positions.len() / 2;
        mesh.joints.extend(std::iter::repeat_n(
            [pair[0] as u16, pair[1] as u16, 0, 0],
            piece.positions.len(),
        ));
        mesh.weights
            .extend((0..piece.positions.len()).map(|vertex| {
                if vertex < rings {
                    [1.0, 0.0, 0.0, 0.0]
                } else {
                    [0.0, 1.0, 0.0, 0.0]
                }
            }));
        append(&mut mesh, piece);
    }
    mesh.tangents =
        crate::generate_tangents(&mesh.positions, &mesh.normals, &mesh.uvs, &mesh.indices);
    mesh
}

fn append(into: &mut MeshData, mesh: MeshData) {
    let base = into.positions.len() as u32;
    into.positions.extend(mesh.positions);
    into.normals.extend(mesh.normals);
    into.tangents.extend(mesh.tangents);
    into.uvs.extend(mesh.uvs);
    into.joints.extend(mesh.joints);
    into.weights.extend(mesh.weights);
    into.indices.extend(mesh.indices.iter().map(|i| i + base));
}

/// Binds every vertex to its `influences` nearest joints among `candidates`, by inverse
/// square distance, and finishes the mesh (tangents).
fn bind_nearest(mesh: &mut MeshData, globals: &[Mat4], candidates: &[usize], influences: usize) {
    let origins: Vec<(usize, Vec3)> = candidates
        .iter()
        .map(|&j| (j, globals[j].transform_point3(Vec3::ZERO)))
        .collect();
    let eight = influences > 4;
    let twelve = influences > 8;
    mesh.joints.clear();
    mesh.weights.clear();
    for position in &mesh.positions {
        let p = Vec3::from(*position);
        let mut nearest: Vec<(usize, f32)> = origins
            .iter()
            .map(|&(joint, origin)| (joint, 1.0 / (p.distance_squared(origin) + 1e-4)))
            .collect();
        nearest.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        nearest.truncate(influences.min(12));
        let sum: f32 = nearest.iter().map(|(_, w)| w).sum();
        let mut joints = [0u16; 12];
        let mut weights = [0.0f32; 12];
        for (slot, (joint, weight)) in nearest.into_iter().enumerate() {
            joints[slot] = joint as u16;
            weights[slot] = weight / sum;
        }
        mesh.joints
            .push([joints[0], joints[1], joints[2], joints[3]]);
        mesh.weights
            .push([weights[0], weights[1], weights[2], weights[3]]);
        if eight {
            mesh.joints1
                .push([joints[4], joints[5], joints[6], joints[7]]);
            mesh.weights1
                .push([weights[4], weights[5], weights[6], weights[7]]);
        }
        if twelve {
            mesh.joints2
                .push([joints[8], joints[9], joints[10], joints[11]]);
            mesh.weights2
                .push([weights[8], weights[9], weights[10], weights[11]]);
        }
    }
    mesh.tangents =
        crate::generate_tangents(&mesh.positions, &mesh.normals, &mesh.uvs, &mesh.indices);
}

/// Where on the face a shape acts and which way it pushes, from its ARKit name: brows high,
/// eyes below them, the nose in the middle, the mouth and jaw low; `Left` on the figure's
/// left (-X). The smiles pull the mouth corners up and out, and `jawOpen` drops the chin,
/// which is what the face tests look for.
fn shape(head: &MeshData, centre: Vec3, index: usize, name: &str) -> MorphTarget {
    let side = if name.ends_with("Left") {
        -1.0
    } else if name.ends_with("Right") {
        1.0
    } else {
        0.0
    };
    let (height, spread, push) = if name.starts_with("brow") {
        (0.045, 0.03, Vec3::new(0.0, 0.006, 0.0))
    } else if name.starts_with("eye") {
        (0.02, 0.032, Vec3::new(0.0, -0.004, 0.0))
    } else if name.starts_with("nose") || name.starts_with("cheek") {
        (-0.01, 0.025, Vec3::new(0.0, 0.003, -0.003))
    } else if name.starts_with("jaw") || name == "tongueOut" {
        (-0.075, 0.0, Vec3::new(0.0, -0.02, 0.0))
    } else if name.starts_with("mouthSmile") {
        (-0.045, 0.035, Vec3::new(0.006 * side, 0.008, 0.0))
    } else {
        (-0.045, 0.02, Vec3::new(0.0, 0.004, -0.004))
    };
    // A little of the index in the push, so no two shapes are the same target.
    let push = push * (1.0 + index as f32 * 0.01);
    let anchor = centre + Vec3::new(spread * side, height, -0.09);
    let reach = 0.035f32;
    let deltas: Vec<[f32; 3]> = head
        .positions
        .iter()
        .map(|p| {
            let distance = Vec3::from(*p).distance(anchor);
            if distance >= reach {
                return [0.0; 3];
            }
            let t = 1.0 - distance / reach;
            (push * (t * t * (3.0 - 2.0 * t))).to_array()
        })
        .collect();
    // One shape carries normal deltas too, so that stream is exercised end to end.
    let normals: Option<Vec<[f32; 3]>> = (name == "jawOpen").then(|| {
        deltas
            .iter()
            .map(|d| [0.0, d[1] * 2.0, 0.0])
            .collect::<Vec<_>>()
    });
    MorphTarget::from_dense(name, &deltas, normals.as_deref(), None)
}

fn skin_image() -> ImageData {
    let mut rgba8 = Vec::with_capacity(4 * 4 * 4);
    for i in 0..16u8 {
        let shade = 200 + (i % 4) * 8;
        rgba8.extend_from_slice(&[shade, shade - 40, shade - 70, 255]);
    }
    ImageData {
        width: 4,
        height: 4,
        rgba8,
    }
}

fn clips(skeleton: &Skeleton) -> Vec<AnimationClip> {
    let joint = |name: &str| skeleton.joint_index(name).expect("a joint of the figure");
    let swing = |name: &str, degrees: f32| Channel {
        joint: joint(name),
        times: vec![0.0, 0.5, 1.0],
        values: Keyframes::Rotation(vec![
            Quat::from_rotation_x(degrees.to_radians()),
            Quat::from_rotation_x(-degrees.to_radians()),
            Quat::from_rotation_x(degrees.to_radians()),
        ]),
        step: false,
    };
    let still = Quat::from_xyzw(0.0, 0.0, 0.0, 0.0);
    let walk = AnimationClip {
        name: "Walk".into(),
        duration: 1.0,
        channels: vec![
            swing("leftUpperLeg", 30.0),
            swing("rightUpperLeg", -30.0),
            swing("leftUpperArm", -20.0),
            swing("rightUpperArm", 20.0),
            Channel {
                joint: joint("spine"),
                times: vec![0.0, 1.0],
                values: Keyframes::CubicRotation(vec![
                    [still, Quat::from_rotation_y(0.1), still],
                    [still, Quat::from_rotation_y(-0.1), still],
                ]),
                step: false,
            },
            Channel {
                joint: joint("hips"),
                times: vec![0.0, 0.5],
                values: Keyframes::Translation(vec![
                    Vec3::new(0.0, 0.95, 0.0),
                    Vec3::new(0.0, 0.93, 0.0),
                ]),
                step: true,
            },
        ],
        morph_channels: Vec::new(),
    };
    let morph = |shape: &str, peak: f32| MorphChannel {
        target: ARKIT_SHAPES
            .iter()
            .position(|s| *s == shape)
            .expect("an ARKit shape"),
        times: vec![0.0, 0.5, 1.0],
        values: vec![0.0, peak, 0.0],
        tangents: Vec::new(),
        step: false,
    };
    let talk = AnimationClip {
        name: "Talk".into(),
        duration: 1.0,
        channels: Vec::new(),
        morph_channels: vec![morph("jawOpen", 0.75), morph("mouthSmileLeft", 0.5)],
    };
    vec![walk, talk]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_figure_is_what_it_says() {
        let model = test_human(TestHumanOptions::default());
        let skeleton = model.skeleton.as_ref().unwrap();
        assert_eq!(skeleton.joints.len(), 150);
        assert_eq!(model.materials.len(), 5);
        assert_eq!(model.primitives.len(), 6);
        assert_eq!(model.primitives[0].mesh.max_influences(), 8);
        assert_eq!(model.primitives[5].mesh.max_influences(), 4);
        let head = &model.primitives[1].mesh;
        assert_eq!(head.morph_targets.len(), 52);
        assert!(
            head.morph_targets
                .iter()
                .all(|t| !t.indices.is_empty() && t.indices.len() < head.positions.len() / 2),
            "every shape moves something, and none moves most of the head"
        );
        for primitive in &model.primitives {
            let mesh = &primitive.mesh;
            assert!(mesh.is_skinned());
            assert!((mesh.max_joint().unwrap() as usize) < skeleton.joints.len());
            for vertex in 0..mesh.positions.len() {
                let sum: f32 = mesh.weights[vertex].iter().sum::<f32>()
                    + mesh.weights1.get(vertex).map_or(0.0, |w| w.iter().sum());
                assert!((sum - 1.0).abs() < 1e-5, "{sum}");
            }
        }
        // Bound at rest: the palette leaves the vertices where they are.
        for matrix in skeleton.palette(&skeleton.rest_pose()) {
            assert!(matrix.abs_diff_eq(Mat4::IDENTITY, 1e-5));
        }
        let top = head.positions.iter().map(|p| p[1]).fold(f32::MIN, f32::max);
        assert!((1.7..1.8).contains(&top), "about 1.75 m tall: {top}");
        assert_eq!(
            test_human(TestHumanOptions::default()),
            model,
            "deterministic"
        );
    }
}
