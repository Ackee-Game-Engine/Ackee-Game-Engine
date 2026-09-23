//! The material editor: material files read, written as undo steps (the scene's copies of the
//! material hot-reload from the file), made new, and previewed on a sphere, a cube or a plane
//! in a small world of their own, lit by the scene's sky and a sun, drawn by a second renderer
//! on the same GPU.

use std::path::{Path, PathBuf};

use ackee_engine::core::Time;
use ackee_engine::core::math::{Quat, Vec3};
use ackee_engine::ecs::{Entity, World};
use ackee_engine::game::{
    GameAssets, GamePlugin, apply_environment, attach_entity_tree, despawn_entity,
};
use ackee_engine::platform::Input;
use ackee_engine::render::{Camera, Renderer};
use ackee_engine::scene::Transform;
use ackee_engine::scene::format::{EntityDesc, MaterialDesc, MeshDesc};

use crate::editor::{Editor, Preset};
use crate::history::Edit;

/// What the preview shows the material on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PreviewShape {
    #[default]
    Sphere,
    Cube,
    Plane,
}

impl PreviewShape {
    pub const ALL: [Self; 3] = [Self::Sphere, Self::Cube, Self::Plane];

    pub fn label(self) -> &'static str {
        match self {
            Self::Sphere => "Sphere",
            Self::Cube => "Cube",
            Self::Plane => "Plane",
        }
    }

    fn mesh(self) -> MeshDesc {
        match self {
            Self::Sphere => MeshDesc::Sphere,
            Self::Cube => MeshDesc::Cube,
            Self::Plane => MeshDesc::Plane { uv_repeat: 1.0 },
        }
    }
}

/// A material on a shape, in a world of its own.
pub struct MaterialPreview {
    world: World,
    asset_root: PathBuf,
    entity: Option<Entity>,
    shown: Option<(MaterialDesc, PreviewShape)>,
    /// Turns the shape around its vertical axis, in radians.
    pub yaw: f32,
    /// Tilts the view up or down, in radians.
    pub pitch: f32,
}

impl std::fmt::Debug for MaterialPreview {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MaterialPreview")
            .field("shown", &self.shown)
            .finish_non_exhaustive()
    }
}

impl MaterialPreview {
    /// Shows `material` on `shape`, making the entity again only when either changed.
    pub fn show(&mut self, material: &MaterialDesc, shape: PreviewShape) {
        let wanted = (material.clone(), shape);
        if self.shown.as_ref() != Some(&wanted) {
            if let Some(entity) = self.entity.take() {
                despawn_entity(&mut self.world, entity);
            }
            let desc = EntityDesc {
                name: Some("Material Preview".into()),
                mesh: Some(shape.mesh()),
                material: Some(MaterialDesc {
                    asset: None,
                    ..material.clone()
                }),
                transform: match shape {
                    PreviewShape::Plane => ackee_engine::scene::format::TransformDesc {
                        rotation: [60.0, 0.0, 0.0],
                        scale: [1.6, 1.0, 1.6],
                        ..Default::default()
                    },
                    PreviewShape::Cube => ackee_engine::scene::format::TransformDesc {
                        scale: [0.9; 3],
                        ..Default::default()
                    },
                    PreviewShape::Sphere => Default::default(),
                },
                ..Default::default()
            };
            let entity = self.world.spawn();
            attach_entity_tree(&mut self.world, entity, &desc, &self.asset_root);
            self.entity = Some(entity);
            self.shown = Some(wanted);
        }
        if let Some(entity) = self.entity
            && let Some(transform) = self.world.get::<Transform>(entity).copied()
        {
            let base = match shape {
                PreviewShape::Plane => Quat::from_rotation_x(60f32.to_radians()),
                _ => Quat::IDENTITY,
            };
            let _ = self.world.insert(
                entity,
                Transform {
                    rotation: Quat::from_rotation_y(self.yaw) * base,
                    ..transform
                },
            );
        }
    }

    /// Draws the preview into its renderer's target, `size` pixels square. Without a GPU it
    /// does nothing.
    pub fn render(&mut self, size: u32) -> Result<(), String> {
        let (yaw, pitch) = (0.0f32, self.pitch.clamp(-1.2, 1.2));
        let camera = Transform::from_translation(
            Quat::from_euler(ackee_engine::core::math::EulerRot::YXZ, yaw, pitch, 0.0)
                * Vec3::new(0.0, 0.0, 2.6),
        )
        .looking_at(Vec3::ZERO, Vec3::Y);
        let lens = Camera {
            fov_y_radians: 35f32.to_radians(),
            near: 0.05,
            far: 100.0,
            ..Default::default()
        };
        if let Some(time) = self.world.resource_mut::<Time>() {
            time.update_with_delta(std::time::Duration::from_secs_f64(1.0 / 60.0));
        }
        if self.world.resource::<Renderer>().is_none() {
            return Ok(());
        }
        self.world
            .resource_scope::<Renderer, _>(|world, renderer| {
                renderer.resize(size.max(16), size.max(16));
                renderer.render_world_with_camera(world, Some((camera, lens)))
            })
            .map_err(|e| e.to_string())
    }

    /// The renderer whose target holds the preview (none without a GPU).
    pub fn renderer(&self) -> Option<&Renderer> {
        self.world.resource::<Renderer>()
    }
}

impl Editor {
    /// A preview world lit like the open scene, with a second renderer on the editor's GPU.
    pub fn material_preview(&self) -> MaterialPreview {
        let mut world = World::new();
        world.insert_resource(Time::default());
        world.insert_resource(ackee_engine::core::FixedTime::default());
        world.insert_resource(Input::default());
        if let Some(renderer) = self.world().resource::<Renderer>() {
            world.insert_resource(renderer.offscreen_sharing(256, 256));
        }
        let asset_root = self.asset_root().to_path_buf();
        GamePlugin {
            assets: GameAssets {
                root: asset_root.clone(),
                scene: asset_root.join("material-preview.ron"),
                save_dir: asset_root.join("saves"),
            },
            input_map: None,
            audio_output: false,
            hot_reload: false,
            physics_layers: self.collision_layers().unwrap_or_default(),
            net: Default::default(),
        }
        .insert_resources(&mut world);
        apply_environment(&mut world, self.environment());
        let sun = world.spawn();
        attach_entity_tree(
            &mut world,
            sun,
            &Preset::DirectionalLight.entity(),
            &asset_root,
        );
        MaterialPreview {
            world,
            asset_root,
            entity: None,
            shown: None,
            yaw: 0.6,
            pitch: -0.3,
        }
    }

    /// Reads a material file.
    pub fn load_material_file(&self, path: &Path) -> Result<MaterialDesc, String> {
        MaterialDesc::load(path).map_err(|e| e.to_string())
    }

    /// Writes a material file as an undo step of the scene's history; the scene's entities
    /// that use it pick the change up when the file is next read.
    pub fn save_material_file(
        &mut self,
        path: &Path,
        material: &MaterialDesc,
    ) -> Result<(), String> {
        let relative = path
            .strip_prefix(self.asset_root())
            .map_err(|_| "the material is outside the asset directory".to_owned())?
            .to_path_buf();
        let before = std::fs::read_to_string(path).ok();
        let after = MaterialDesc {
            asset: None,
            ..material.clone()
        }
        .to_ron();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.perform(
            Edit::File {
                path: relative,
                before,
                after: Some(after),
            },
            &format!("Save {name}"),
            None,
        )?;
        Ok(())
    }

    /// Makes a new material file (the default material) in `dir`, "New Material.material.ron"
    /// or the first free name like it, as an undo step, and returns it.
    pub fn new_material_file(&mut self, dir: &Path) -> Result<PathBuf, String> {
        let path = (1..)
            .map(|n| match n {
                1 => dir.join("New Material.material.ron"),
                n => dir.join(format!("New Material ({n}).material.ron")),
            })
            .find(|p| !p.exists())
            .expect("some name is free");
        self.save_material_file(&path, &MaterialDesc::default())?;
        self.history.relabel_last("New Material");
        Ok(path)
    }
}
