//! The material editor: material files read, written as undo steps (the scene's copies of the
//! material hot-reload from the file), made new, and previewed on a sphere, a cube or a plane
//! in a small world of their own, lit by the scene's sky and a sun, drawn by a second renderer
//! on the same GPU.
//!
//! The same small world previews a model for the asset inspector (Phase 24): orbited, over an
//! HDRI of the project's, lit or unlit or as its normals, with its wireframe and its UV layout
//! worked out here for the panel to draw. And it makes the content browser's thumbnails of
//! models and materials, one at a time, read back from the GPU without waiting for it.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ackee_engine::core::Time;
use ackee_engine::core::math::{Quat, Vec3};
use ackee_engine::ecs::{Entity, World};
use ackee_engine::game::{
    GameAssets, GamePlugin, apply_environment, attach_entity_tree, despawn_entity,
};
use ackee_engine::platform::Input;
use ackee_engine::render::{Camera, Renderer};
use ackee_engine::scene::Transform;
use ackee_engine::scene::format::{EntityDesc, EnvironmentDesc, MaterialDesc, MeshDesc};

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

/// How the preview draws what it shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PreviewView {
    /// Lit by the sky and a sun.
    #[default]
    Lit,
    /// Base colour only.
    Unlit,
    /// The lit model with its triangles' edges over it.
    Wireframe,
    /// Shading normals as colours.
    Normals,
    /// The first UV set's layout, flat.
    Uv,
}

impl PreviewView {
    pub const ALL: [Self; 5] = [
        Self::Lit,
        Self::Unlit,
        Self::Wireframe,
        Self::Normals,
        Self::Uv,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Lit => "Lit",
            Self::Unlit => "Unlit",
            Self::Wireframe => "Wireframe",
            Self::Normals => "Normals",
            Self::Uv => "UV",
        }
    }

    fn debug_view(self) -> ackee_engine::render::DebugView {
        use ackee_engine::render::DebugView;
        match self {
            Self::Unlit => DebugView::Albedo,
            Self::Normals => DebugView::Normals,
            Self::Lit | Self::Wireframe | Self::Uv => DebugView::None,
        }
    }
}

/// What the preview world holds.
#[derive(Debug, Clone, PartialEq)]
enum Subject {
    Material(Box<MaterialDesc>, PreviewShape),
    /// A model, relative to the asset root.
    Model(String),
}

/// A line of a wireframe or a UV layout, its ends in the unit square (0, 0 at the top left).
pub type Line2 = [[f32; 2]; 2];

/// The most edges a wireframe or a UV layout draws; a denser model shows its first ones.
const MAX_LINES: usize = 60_000;

/// A material on a shape, or a model, in a world of its own.
pub struct MaterialPreview {
    world: World,
    asset_root: PathBuf,
    entity: Option<Entity>,
    shown: Option<Subject>,
    /// The model shown, loaded for its wireframe and its UVs.
    model: Option<Arc<ackee_engine::asset::ModelData>>,
    /// The middle of what is shown and how far the camera stands from it.
    center: Vec3,
    distance: f32,
    hdri: Option<String>,
    /// Turns the shape around its vertical axis, in radians (or, for a model, the camera
    /// around it).
    pub yaw: f32,
    /// Tilts the view up or down, in radians.
    pub pitch: f32,
    /// Moves the camera in (below 1) or out (above 1) from where it frames the subject.
    pub zoom: f32,
    pub view: PreviewView,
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
        let wanted = Subject::Material(Box::new(material.clone()), shape);
        if self.shown.as_ref() != Some(&wanted) {
            if let Some(entity) = self.entity.take() {
                despawn_entity(&mut self.world, entity);
            }
            self.model = None;
            self.center = Vec3::ZERO;
            self.distance = 2.6;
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

    /// Shows a model (a path relative to the asset root) on its own, framed, for the camera to
    /// orbit. Loads it again only when the path changed or [`Self::reload`] was called.
    pub fn show_model(&mut self, relative: &str) -> Result<(), String> {
        let wanted = Subject::Model(relative.to_owned());
        if self.shown.as_ref() == Some(&wanted) {
            return Ok(());
        }
        let data = ackee_engine::asset::load_gltf(self.asset_root.join(relative))
            .map_err(|e| e.to_string())?;
        if let Some(entity) = self.entity.take() {
            despawn_entity(&mut self.world, entity);
        }
        let (center, radius) = bounding_sphere(&data).unwrap_or((Vec3::ZERO, 0.5));
        self.center = center;
        // Far enough that the bounding sphere fills most of a 35-degree view.
        self.distance = radius / 17.5f32.to_radians().sin() * 1.1;
        let desc = EntityDesc {
            name: Some("Model Preview".into()),
            mesh: Some(MeshDesc::Gltf(relative.to_owned())),
            ..Default::default()
        };
        let entity = self.world.spawn();
        attach_entity_tree(&mut self.world, entity, &desc, &self.asset_root);
        self.entity = Some(entity);
        self.model = Some(Arc::new(data));
        self.shown = Some(wanted);
        Ok(())
    }

    /// Forgets what is shown, so the next [`Self::show`] or [`Self::show_model`] reads the
    /// file again: after a reimport.
    pub fn reload(&mut self) {
        self.shown = None;
    }

    /// Lights the preview with an equirectangular `.hdr` from the asset directory, or with the
    /// scene's own sky when `None`.
    pub fn set_hdri(&mut self, hdri: Option<String>, scene: &EnvironmentDesc) {
        if self.hdri == hdri {
            return;
        }
        let mut environment = scene.clone();
        if hdri.is_some() {
            environment.skybox.clone_from(&hdri);
        }
        apply_environment(&mut self.world, environment);
        self.hdri = hdri;
    }

    pub fn hdri(&self) -> Option<&str> {
        self.hdri.as_deref()
    }

    /// Where the camera is and what lens it has.
    fn camera(&self) -> (Transform, Camera) {
        let pitch = self.pitch.clamp(-1.4, 1.4);
        // A material's shape turns under a still camera; a model stays and the camera goes
        // round it, which is what orbiting a thing on a turntable looks like either way.
        let yaw = match &self.shown {
            Some(Subject::Model(_)) => self.yaw,
            _ => 0.0,
        };
        let distance = self.distance * self.zoom.clamp(0.2, 5.0);
        let camera = Transform::from_translation(
            self.center
                + Quat::from_euler(ackee_engine::core::math::EulerRot::YXZ, yaw, pitch, 0.0)
                    * Vec3::new(0.0, 0.0, distance),
        )
        .looking_at(self.center, Vec3::Y);
        let lens = Camera {
            fov_y_radians: 35f32.to_radians(),
            near: (distance * 0.01).max(0.001),
            far: (distance * 20.0).max(100.0),
            ..Default::default()
        };
        (camera, lens)
    }

    /// Draws the preview into its renderer's target, `size` pixels square. Without a GPU it
    /// does nothing.
    pub fn render(&mut self, size: u32) -> Result<(), String> {
        let (camera, lens) = self.camera();
        if let Some(time) = self.world.resource_mut::<Time>() {
            time.update_with_delta(std::time::Duration::from_secs_f64(1.0 / 60.0));
        }
        if ackee_engine::render::is_headless(&self.world) {
            return Ok(());
        }
        // A model rewritten on disk (a reimport) is drawn anew, as it is in the scene view.
        ackee_engine::game::reload_changed_render_assets(&mut self.world);
        let view = self.view.debug_view();
        self.world
            .resource_scope::<Renderer, _>(|world, renderer| {
                renderer.resize(size.max(16), size.max(16));
                renderer.set_debug_view(view);
                renderer.render_world_with_camera(world, Some((camera, lens)))
            })
            .map_err(|e| e.to_string())
    }

    /// The model's triangle edges as the camera sees them, in the unit square of a square
    /// view. Empty for a material.
    pub fn wireframe(&self) -> Vec<Line2> {
        let Some(model) = &self.model else {
            return Vec::new();
        };
        let (camera, lens) = self.camera();
        let view_projection = ackee_engine::core::math::camera::rh::proj::directx::perspective(
            lens.fov_y_radians,
            1.0,
            lens.near,
            lens.far,
        ) * camera.matrix().inverse();
        let project = |point: Vec3| -> Option<[f32; 2]> {
            let clip = view_projection * point.extend(1.0);
            (clip.w > lens.near).then(|| {
                let ndc = clip.truncate() / clip.w;
                [ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5]
            })
        };
        let mut lines = Vec::new();
        for primitive in &model.primitives {
            let matrix = ackee_engine::core::math::Mat4::from_cols_array_2d(&primitive.transform);
            let mesh = &primitive.mesh;
            let points: Vec<Option<[f32; 2]>> = mesh
                .positions
                .iter()
                .map(|&p| project(matrix.transform_point3(Vec3::from(p))))
                .collect();
            for_each_edge(mesh, |a, b| {
                if let (Some(Some(p)), Some(Some(q))) = (points.get(a), points.get(b)) {
                    lines.push([*p, *q]);
                }
                lines.len() < MAX_LINES
            });
        }
        lines
    }

    /// The model's first UV set, edge by edge, in the unit square (UVs wrap into it). Empty
    /// for a material or a model without UVs.
    pub fn uv_layout(&self) -> Vec<Line2> {
        let Some(model) = &self.model else {
            return Vec::new();
        };
        let mut lines = Vec::new();
        for primitive in &model.primitives {
            let uvs = &primitive.mesh.uvs;
            if uvs.is_empty() {
                continue;
            }
            for_each_edge(&primitive.mesh, |a, b| {
                if let (Some(p), Some(q)) = (uvs.get(a), uvs.get(b)) {
                    lines.push([
                        [p[0].rem_euclid(1.0), p[1].rem_euclid(1.0)],
                        [q[0].rem_euclid(1.0), q[1].rem_euclid(1.0)],
                    ]);
                }
                lines.len() < MAX_LINES
            });
        }
        lines
    }

    /// The renderer whose target holds the preview (none without a GPU).
    pub fn renderer(&self) -> Option<&Renderer> {
        self.world.resource::<Renderer>()
    }
}

/// Calls `edge` with each triangle's three edges as vertex indices, until it returns false.
fn for_each_edge(mesh: &ackee_engine::asset::MeshData, mut edge: impl FnMut(usize, usize) -> bool) {
    let triangles: Vec<[usize; 3]> = match mesh.indices.is_empty() {
        true => (0..mesh.vertex_count() / 3)
            .map(|t| [t * 3, t * 3 + 1, t * 3 + 2])
            .collect(),
        false => mesh
            .indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|&[a, b, c]| [a as usize, b as usize, c as usize])
            .collect(),
    };
    for [a, b, c] in triangles {
        if !(edge(a, b) && edge(b, c) && edge(c, a)) {
            return;
        }
    }
}

/// The middle of a model and the radius that holds it, primitives placed where the file puts
/// them.
fn bounding_sphere(model: &ackee_engine::asset::ModelData) -> Option<(Vec3, f32)> {
    let points: Vec<Vec3> = model
        .primitives
        .iter()
        .flat_map(|primitive| {
            let matrix = ackee_engine::core::math::Mat4::from_cols_array_2d(&primitive.transform);
            primitive
                .mesh
                .positions
                .iter()
                .map(move |&p| matrix.transform_point3(Vec3::from(p)))
        })
        .collect();
    let first = *points.first()?;
    let (min, max) = points
        .iter()
        .fold((first, first), |(min, max), &p| (min.min(p), max.max(p)));
    Some(((min + max) * 0.5, ((max - min).length() * 0.5).max(0.01)))
}

/// The side of a content browser thumbnail rendered offscreen, in pixels.
pub const THUMBNAIL_SIZE: u32 = 128;

/// Renders thumbnails of models and materials offscreen, one at a time, and reads each back
/// without waiting for the GPU: [`Self::start`] draws and asks for the pixels, and
/// [`Self::poll`] hands them over a frame or two later. The caller decides how many to start a
/// frame; drawing happens on the calling thread because the GPU work has to.
pub struct ThumbnailRenderer {
    preview: MaterialPreview,
    job: Option<(PathBuf, ackee_engine::render::Readback)>,
}

impl std::fmt::Debug for ThumbnailRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ThumbnailRenderer")
            .field("job", &self.job.as_ref().map(|(path, _)| path))
            .finish_non_exhaustive()
    }
}

impl ThumbnailRenderer {
    /// Whether a thumbnail is on its way back from the GPU.
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    /// Draws `asset` (a model or a `*.material.ron`, absolute) and starts reading it back.
    pub fn start(&mut self, asset: &Path) -> Result<(), String> {
        if self.busy() {
            return Err("a thumbnail is already being made".into());
        }
        let relative = ackee_project::relative_to(asset, &self.preview.asset_root)
            .ok_or_else(|| format!("`{}` is outside the asset directory", asset.display()))?;
        match crate::assets::classify(asset) {
            crate::assets::AssetKind::Material => {
                let material = MaterialDesc::load(asset).map_err(|e| e.to_string())?;
                self.preview.reload();
                self.preview.show(&material, PreviewShape::Sphere);
            }
            crate::assets::AssetKind::Model | crate::assets::AssetKind::VirtualMesh => {
                self.preview.reload();
                self.preview.show_model(&relative)?;
            }
            kind => return Err(format!("no thumbnail is rendered for a {}", kind.label())),
        }
        self.preview.render(THUMBNAIL_SIZE)?;
        let readback = self
            .preview
            .renderer()
            .ok_or("no GPU to render thumbnails with")?
            .read_pixels_async()
            .map_err(|e| e.to_string())?;
        self.job = Some((asset.to_path_buf(), readback));
        Ok(())
    }

    /// The finished thumbnail, if the GPU has handed it back.
    #[allow(clippy::type_complexity)]
    pub fn poll(&mut self) -> Option<(PathBuf, Result<ackee_engine::asset::ImageData, String>)> {
        let (_, readback) = self.job.as_mut()?;
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        match std::pin::Pin::new(readback).poll(&mut context) {
            std::task::Poll::Pending => None,
            std::task::Poll::Ready(result) => {
                let (path, _) = self.job.take().expect("checked above");
                Some((path, result.map_err(|e| e.to_string())))
            }
        }
    }
}

/// The key a thumbnail is cached under: a hash of the asset's bytes, and of the buffers and
/// images a `.gltf` keeps beside it, so a changed file is a new thumbnail whatever its time.
pub fn thumbnail_key(asset: &Path) -> Option<String> {
    let mut bytes = std::fs::read(asset).ok()?;
    if asset
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("gltf"))
    {
        let dir = asset.parent().unwrap_or(Path::new("."));
        for dependency in ackee_import::external_files(asset).unwrap_or_default() {
            if let Ok(more) = std::fs::read(dir.join(dependency)) {
                bytes.extend_from_slice(&more);
            }
        }
    }
    Some(format!(
        "{}-{THUMBNAIL_SIZE}",
        ackee_import::hash_bytes(&bytes)
    ))
}

impl Editor {
    /// Where rendered thumbnails are kept between sessions: `.ackee/thumbnails` in the
    /// project, or beside the asset directory without one.
    pub fn thumbnail_dir(&self) -> PathBuf {
        match self.project() {
            Some(project) => project.dir.join(".ackee").join("thumbnails"),
            None => self.asset_root().join(".ackee").join("thumbnails"),
        }
    }

    /// A thumbnail renderer on the editor's GPU, or `None` without one.
    pub fn thumbnail_renderer(&self) -> Option<ThumbnailRenderer> {
        let preview = self.material_preview_sized(THUMBNAIL_SIZE);
        preview.renderer()?;
        Some(ThumbnailRenderer { preview, job: None })
    }

    /// A preview world lit like the open scene, with a second renderer on the editor's GPU.
    pub fn material_preview(&self) -> MaterialPreview {
        self.material_preview_sized(256)
    }

    fn material_preview_sized(&self, size: u32) -> MaterialPreview {
        let mut world = World::new();
        world.insert_resource(Time::default());
        world.insert_resource(ackee_engine::core::FixedTime::default());
        world.insert_resource(Input::default());
        if let Some(renderer) = self.world().resource::<Renderer>() {
            ackee_engine::render::insert_renderer(
                &mut world,
                renderer.offscreen_sharing(size, size),
            );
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
            model: None,
            center: Vec3::ZERO,
            distance: 2.6,
            hdri: None,
            yaw: 0.6,
            pitch: -0.3,
            zoom: 1.0,
            view: PreviewView::Lit,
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
