//! Vertex animation textures (Phase 63b): a baked frame drawn on an instance is the pose the
//! skeleton gives, and a crowd of ten thousand is one draw.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use std::path::PathBuf;
use std::sync::Arc;

use ackee_asset::animation::{AnimationClip, Channel, Joint, JointPose, Keyframes, Skeleton};
use ackee_asset::vat::{bake, palette_at, skin};
use ackee_asset::{ImageData, MeshData};
use ackee_core::math::{Mat4, Quat, Vec3};
use ackee_ecs::World;
use ackee_render::{
    Camera, DirectionalLight, MaterialDesc, MeshRenderer, RenderError, Renderer, Tier, VatInstance,
    VatRenderer,
};
use ackee_scene::Transform;

const WIDTH: u32 = 160;
const HEIGHT: u32 = 160;

fn headless_renderer() -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(WIDTH, HEIGHT)) {
        Ok(renderer) => Some(renderer),
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

fn save(image: &ImageData, name: &str) {
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        image.save_png(PathBuf::from(dir).join(name)).unwrap();
    }
}

fn tiers(renderer: &Renderer) -> &'static [Tier] {
    if renderer.info().tier == Tier::Full {
        &[Tier::Full, Tier::Downlevel]
    } else {
        &[Tier::Downlevel]
    }
}

/// A square post two metres tall, its lower half on the root joint and its upper half on an
/// elbow at y = 1 that the clip bends by ninety degrees over a second. Each side is its own
/// strip, so its normals are flat.
fn post() -> (MeshData, Skeleton, AnimationClip) {
    let mut mesh = MeshData::default();
    let r = 0.2;
    let sides = [
        (Vec3::Z, Vec3::X),
        (Vec3::X, -Vec3::Z),
        (-Vec3::Z, -Vec3::X),
        (-Vec3::X, Vec3::Z),
    ];
    for (normal, across) in sides {
        let base = mesh.positions.len() as u32;
        for row in 0..=4 {
            let y = row as f32 * 0.5;
            for side in [-1.0, 1.0] {
                let p = normal * r + across * (side * r) + Vec3::Y * y;
                mesh.positions.push(p.to_array());
                mesh.normals.push(normal.to_array());
                mesh.uvs.push([0.0, 0.0]);
                mesh.joints.push([u16::from(y > 1.0), 0, 0, 0]);
                mesh.weights.push([1.0, 0.0, 0.0, 0.0]);
            }
        }
        for row in 0..4 {
            let a = base + row * 2;
            mesh.indices.extend([a, a + 1, a + 3, a, a + 3, a + 2]);
        }
    }
    let skeleton = Skeleton {
        joints: vec![
            Joint {
                name: "root".into(),
                parent: None,
                rest: JointPose::default(),
            },
            Joint {
                name: "elbow".into(),
                parent: Some(0),
                rest: JointPose {
                    translation: Vec3::Y,
                    ..Default::default()
                },
            },
        ],
        inverse_bind: vec![Mat4::IDENTITY, Mat4::from_translation(-Vec3::Y)],
        root: Mat4::IDENTITY,
    };
    let clip = AnimationClip {
        name: "bend".into(),
        duration: 1.0,
        channels: vec![Channel {
            joint: 1,
            times: vec![0.0, 1.0],
            values: Keyframes::Rotation(vec![
                Quat::IDENTITY,
                Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
            ]),
            step: false,
        }],
        morph_channels: Vec::new(),
    };
    (mesh, skeleton, clip)
}

/// The mesh with no skin, as the renderer draws a static mesh.
fn unskinned(mesh: &MeshData) -> MeshData {
    MeshData {
        joints: Vec::new(),
        weights: Vec::new(),
        ..mesh.clone()
    }
}

fn scene(renderer_entity: impl FnOnce(&mut World)) -> World {
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_translation(Vec3::new(0.0, 1.2, 4.0))
            .looking_at(Vec3::new(0.0, 1.2, 0.0), Vec3::Y),
        Camera {
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.3, -0.6, -1.0), Vec3::Y),
        DirectionalLight::default(),
    ));
    renderer_entity(&mut world);
    world
}

/// The post drawn from its VAT at a frame matches the post skinned on the CPU at that frame's
/// time and drawn as a plain mesh, on both tiers; and the frames differ from each other.
#[test]
fn a_vat_frame_matches_the_skinned_pose() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let (mesh, skeleton, clip) = post();
    let vat = bake(&mesh, &skeleton, &[(&clip, 30.0)]).unwrap();
    let handle = renderer.create_vat(&vat);
    assert_eq!(renderer.vat(handle).unwrap().frame_count(), 31);
    let drawn = renderer.upload_mesh(&unskinned(&mesh));
    let material = renderer.create_material(MaterialDesc {
        base_color: [0.8, 0.5, 0.3, 1.0],
        roughness: 0.6,
        ..Default::default()
    });
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        let mut frames = Vec::new();
        for frame in [0u32, 15, 30] {
            let world = scene(|world| {
                world.spawn_bundle((
                    Transform::default(),
                    VatRenderer {
                        vat: handle,
                        mesh: drawn,
                        material,
                        shadows: false,
                        instances: Arc::new(vec![VatInstance::new(
                            Vec3::ZERO,
                            Quat::IDENTITY,
                            1.0,
                            (frame, frame, 0.0),
                        )]),
                    },
                ));
            });
            renderer.render_world(&world).unwrap();
            let from_vat = renderer.read_pixels().unwrap();
            assert_eq!(renderer.stats().vat_draws, 1);
            assert_eq!(renderer.stats().vat_instances, 1);
            // The same pose, skinned on the CPU and drawn as a mesh.
            let (positions, normals) =
                skin(&mesh, &palette_at(&skeleton, &clip, frame as f32 / 30.0));
            let posed = renderer.upload_mesh(&MeshData {
                positions: positions.iter().map(|p| p.to_array()).collect(),
                normals: normals.iter().map(|n| n.to_array()).collect(),
                ..unskinned(&mesh)
            });
            let world = scene(|world| {
                world.spawn_bundle((
                    Transform::default(),
                    MeshRenderer {
                        mesh: posed,
                        material,
                    },
                ));
            });
            renderer.render_world(&world).unwrap();
            let from_mesh = renderer.read_pixels().unwrap();
            save(&from_vat, &format!("vat_{tier:?}_{frame}.png"));
            save(&from_mesh, &format!("vat_{tier:?}_{frame}_skinned.png"));
            let error = ackee_render::testing::mean_error(&from_vat, &from_mesh);
            assert!(error < 0.5, "{tier:?} frame {frame}: mean error {error}");
            let lit = from_vat.rgba8.chunks(4).filter(|p| p[0] > 20).count();
            assert!(
                lit > 200,
                "{tier:?} frame {frame}: the post is drawn ({lit} pixels)"
            );
            frames.push(from_vat);
        }
        assert!(
            ackee_render::testing::mean_error(&frames[0], &frames[2]) > 1.0,
            "{tier:?}: the post bends"
        );
    }
}

/// Ten thousand instances on a grid are one instanced draw, counted as such.
#[test]
fn ten_thousand_instances_are_one_draw() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let (mesh, skeleton, clip) = post();
    let vat = bake(&mesh, &skeleton, &[(&clip, 30.0)]).unwrap();
    let handle = renderer.create_vat(&vat);
    let drawn = renderer.upload_mesh(&unskinned(&mesh));
    let material = renderer.create_material(MaterialDesc::default());
    let instances: Vec<VatInstance> = (0..10_000u32)
        .map(|i| {
            let (x, z) = ((i % 100) as f32 - 50.0, -((i / 100) as f32) - 2.0);
            VatInstance::new(
                Vec3::new(x, 0.0, z),
                Quat::from_rotation_y(i as f32),
                0.5,
                (i % 31, (i + 1) % 31, 0.5),
            )
        })
        .collect();
    let world = scene(|world| {
        world.spawn_bundle((
            Transform::default(),
            VatRenderer {
                vat: handle,
                mesh: drawn,
                material,
                shadows: true,
                instances: Arc::new(instances),
            },
        ));
    });
    renderer.render_world(&world).unwrap();
    let image = renderer.read_pixels().unwrap();
    save(&image, "vat_crowd.png");
    let stats = renderer.stats();
    assert_eq!(stats.vat_draws, 1);
    assert!(stats.vat_instances > 500, "{}", stats.vat_instances);
    assert_eq!(stats.vat_shadow_instances, 10_000);
    let lit = image.rgba8.chunks(4).filter(|p| p[0] > 10).count();
    assert!(lit > 1000, "the crowd is drawn ({lit} pixels)");
}
