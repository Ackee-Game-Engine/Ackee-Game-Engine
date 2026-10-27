//! The level designer's tools (Phase 78a–c): blockout shapes, splines and per-instance vertex
//! paint, built from the sections `ackee_scene::level_design` describes.
//!
//! **The section is the source; the editor writes what it builds.** Every edit that reaches
//! the history passes through [`Editor::derive_level_design`] first, which builds the meshes
//! the entity's `blockout`, `spline` and `vertex_paint` sections describe and writes them into
//! its ordinary sections in the same edit: a `mesh` naming a generated `.glb`, a `TriMesh`
//! collider of the same file, a spline's instances as children. So the inspector, the MCP
//! server's `set_section`, a paste and an undo all keep the mesh in step with its section,
//! and a game sees only static meshes and colliders it already knows how to load.
//!
//! **Generated files are named by what they were built from.** A file's name is a hash of
//! the section's text, the generator's version and (for paint and bends) the source model's
//! bytes, under `generated/<kind>/` in the asset directory. The same section always names the
//! same file, so undo needs nothing written back, a changed section never shows a stale mesh
//! (the renderer caches meshes by path), and a missing file is rebuilt from the section when
//! an edit that names it is applied. Files written for the intermediate steps of a drag, and
//! named by nothing when it ends, are removed.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ackee_engine::asset::{MeshData, ModelData, Primitive, export_glb, load_gltf};
use ackee_engine::core::math::{DVec3, Mat4, Quat, Vec3};
use ackee_engine::ecs::Entity;
use ackee_engine::scene::Transform;
use ackee_engine::scene::format::{EntityDesc, MeshDesc, ShapeDesc, TransformDesc};
use ackee_engine::scene::level_design::{
    BlockoutCut, BlockoutDesc, BlockoutOrigin, BlockoutShape, GENERATED_DIR, SPLINE_INSTANCE_NAME,
    SplineAxis, SplineDesc, SplineInstancesDesc, SplineMeshDesc, SplinePointDesc, VertexPaintDesc,
};
use ackee_geometry::blockout::{self, Cut, Origin, Shape, TriangleMesh};
use ackee_geometry::exact::Fnv;
use ackee_geometry::spline::{self, Axis, Deform, Placing, Spline, SplinePoint};

use crate::editor::{Editor, transform_desc};
use crate::history::{self, Edit};

/// Goes into every generated file's name: bump it when a builder's output changes, so old
/// names are not taken for new meshes.
pub const GENERATOR_VERSION: u32 = 1;

/// The editor's memory of what it has built.
#[derive(Debug, Default)]
pub(crate) struct LevelDesignState {
    /// Source models read for paint and bends, by full path, with the length and time they
    /// were read at and a hash of their bytes.
    sources: HashMap<PathBuf, Arc<SourceModel>>,
    /// Generated files (relative to the asset directory) written since the current
    /// interaction began.
    written: BTreeSet<String>,
    /// While set, a spline's bend and instances wait (a handle being dragged): the scene view
    /// draws the curve, and [`Editor::rebuild_spline`] builds the rest when the drag ends.
    pub(crate) defer_splines: bool,
}

#[derive(Debug)]
struct SourceModel {
    stamp: (u64, Option<std::time::SystemTime>),
    hash: u64,
    model: ModelData,
}

// ----- Conversions -----------------------------------------------------------------------------

fn shape(shape: &BlockoutShape) -> Shape {
    let size = |s: [f32; 3]| s.map(f64::from);
    match *shape {
        BlockoutShape::Box { size: s } => Shape::Box { size: size(s) },
        BlockoutShape::Stairs { size: s, steps } => Shape::Stairs {
            size: size(s),
            steps,
        },
        BlockoutShape::Ramp { size: s } => Shape::Ramp { size: size(s) },
        BlockoutShape::Arch {
            size: s,
            radius,
            spring,
            segments,
        } => Shape::Arch {
            size: size(s),
            radius: radius.into(),
            spring: spring.into(),
            segments,
        },
        BlockoutShape::Cylinder {
            radius,
            height,
            segments,
        } => Shape::Cylinder {
            radius: radius.into(),
            height: height.into(),
            segments,
        },
    }
}

fn origin(origin: BlockoutOrigin) -> Origin {
    match origin {
        BlockoutOrigin::Bottom => Origin::Bottom,
        BlockoutOrigin::Center => Origin::Center,
        BlockoutOrigin::Corner => Origin::Corner,
    }
}

fn axis(axis: SplineAxis) -> Axis {
    match axis {
        SplineAxis::X => Axis::X,
        SplineAxis::Y => Axis::Y,
        SplineAxis::Z => Axis::Z,
        SplineAxis::NegX => Axis::NegX,
        SplineAxis::NegY => Axis::NegY,
        SplineAxis::NegZ => Axis::NegZ,
    }
}

/// The triangles a blockout section describes, in the entity's space.
pub fn blockout_mesh(desc: &BlockoutDesc) -> Result<TriangleMesh, String> {
    let cuts: Vec<Cut> = desc
        .cuts
        .iter()
        .map(|c| Cut {
            shape: shape(&c.shape),
            origin: origin(c.origin),
            offset: c.offset.map(f64::from),
            yaw: c.yaw.into(),
        })
        .collect();
    blockout::build(
        &shape(&desc.shape),
        origin(desc.origin),
        &cuts,
        desc.uv_scale.into(),
    )
}

fn mesh_data(mesh: &TriangleMesh) -> MeshData {
    MeshData {
        positions: mesh.positions.clone(),
        normals: mesh.normals.clone(),
        uvs: mesh.uvs.clone(),
        indices: mesh.indices.clone(),
        ..Default::default()
    }
}

/// A model of one primitive with the default material.
fn single_glb(mesh: MeshData) -> Vec<u8> {
    let model = ModelData {
        primitives: vec![Primitive::new(
            mesh,
            None,
            Mat4::IDENTITY.to_cols_array_2d(),
        )],
        ..Default::default()
    };
    export_glb(&model)
}

/// A blockout as the `.glb` the editor writes for it.
pub fn blockout_glb(desc: &BlockoutDesc) -> Result<Vec<u8>, String> {
    Ok(single_glb(mesh_data(&blockout_mesh(desc)?)))
}

/// The curve a spline section describes, in the entity's space.
pub fn spline_curve(desc: &SplineDesc) -> Result<Spline, String> {
    let points = desc
        .points
        .iter()
        .map(|p| SplinePoint {
            position: DVec3::from(p.position.map(f64::from)),
            handle: p.handle.map(|h| DVec3::from(h.map(f64::from))),
            roll: p.roll.into(),
        })
        .collect();
    Spline::new(points, desc.closed)
}

/// Whether a name is one the editor gives a spline's instances ("Spline Instance 3").
pub fn is_spline_instance_name(name: &str) -> bool {
    name.strip_prefix(SPLINE_INSTANCE_NAME)
        .and_then(|rest| rest.strip_prefix(' '))
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether a path names something under the generated directory.
pub fn is_generated(path: &str) -> bool {
    path.starts_with(&format!("{GENERATED_DIR}/"))
}

fn key(parts: &[&[u8]]) -> u64 {
    let mut fnv = Fnv::default();
    fnv.write(&GENERATOR_VERSION.to_le_bytes());
    for part in parts {
        fnv.write(&(part.len() as u64).to_le_bytes());
        fnv.write(part);
    }
    fnv.finish()
}

fn ron_text<T: serde::Serialize>(value: &T) -> Result<String, String> {
    ron::to_string(value).map_err(|e| e.to_string())
}

/// sRGB byte to linear.
fn linear(byte: u8) -> f32 {
    let c = f32::from(byte) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn mesh_path(desc: &EntityDesc) -> Option<&str> {
    desc.mesh.as_ref().and_then(|m| m.model())
}

fn collider_path(desc: &EntityDesc) -> Option<&str> {
    match desc.collider.as_ref().map(|c| &c.shape) {
        Some(ShapeDesc::TriMesh { mesh } | ShapeDesc::ConvexHull { mesh }) => Some(mesh),
        _ => None,
    }
}

/// Points the collider at a generated mesh, or takes off one that pointed at a generated
/// mesh. A collider the designer chose (a box, a hull of another model) is left alone.
fn set_collider(desc: &mut EntityDesc, mesh: Option<&str>) {
    let ours = desc.collider.is_none() || collider_path(desc).is_some_and(is_generated);
    if !ours {
        return;
    }
    match mesh {
        Some(mesh) => {
            let collider = desc.collider.get_or_insert_with(Default::default);
            collider.shape = ShapeDesc::TriMesh {
                mesh: mesh.to_owned(),
            };
        }
        None => {
            if collider_path(desc).is_some_and(is_generated) {
                desc.collider = None;
            }
        }
    }
}

// ----- Building -----------------------------------------------------------------------------

impl Editor {
    fn source_model(&mut self, relative: &str) -> Result<Arc<SourceModel>, String> {
        let full = self.asset_root().join(relative);
        let meta = std::fs::metadata(&full).map_err(|e| format!("`{relative}`: {e}"))?;
        let stamp = (meta.len(), meta.modified().ok());
        if let Some(source) = self.level_design.sources.get(&full)
            && source.stamp == stamp
        {
            return Ok(source.clone());
        }
        let bytes = std::fs::read(&full).map_err(|e| format!("`{relative}`: {e}"))?;
        let model = load_gltf(&full).map_err(|e| format!("`{relative}`: {e}"))?;
        if model.primitives.is_empty() {
            return Err(format!("`{relative}` has no mesh"));
        }
        let mut fnv = Fnv::default();
        fnv.write(&bytes);
        let source = Arc::new(SourceModel {
            stamp,
            hash: fnv.finish(),
            model,
        });
        self.level_design.sources.insert(full, source.clone());
        Ok(source)
    }

    /// Writes a generated file unless it is there already; returns its relative path.
    fn generated(
        &mut self,
        kind: &str,
        key: u64,
        build: impl FnOnce(&mut Self) -> Result<Vec<u8>, String>,
    ) -> Result<String, String> {
        let relative = format!("{GENERATED_DIR}/{kind}/{key:016x}.glb");
        let full = self.asset_root().join(&relative);
        if full.is_file() {
            return Ok(relative);
        }
        let bytes = build(self)?;
        if let Some(parent) = full.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create `{}`: {e}", parent.display()))?;
        }
        std::fs::write(&full, bytes)
            .map_err(|e| format!("cannot write `{}`: {e}", full.display()))?;
        self.level_design.written.insert(relative.clone());
        Ok(relative)
    }

    /// The generated file a blockout section's mesh is in, written if it is not there.
    pub fn blockout_file(&mut self, desc: &BlockoutDesc) -> Result<String, String> {
        let text = ron_text(desc)?;
        let k = key(&[b"blockout", text.as_bytes()]);
        self.generated("blockout", k, |_| blockout_glb(desc))
    }

    /// The generated file holding a copy of a paint section's source with its colours.
    pub fn paint_file(&mut self, paint: &VertexPaintDesc) -> Result<String, String> {
        let source = self.source_model(&paint.source)?;
        let vertices = source.model.primitives[0].mesh.positions.len();
        if vertices != paint.vertices as usize {
            return Err(format!(
                "`{}` has {vertices} vertices now and the paint is for {}; paint it again",
                paint.source, paint.vertices
            ));
        }
        let colors = paint.colors().ok_or_else(|| {
            format!(
                "the paint's runs do not cover the {} vertices it is for",
                paint.vertices
            )
        })?;
        let text = ron_text(paint)?;
        let k = key(&[b"paint", &source.hash.to_le_bytes(), text.as_bytes()]);
        self.generated("paint", k, move |_| {
            let mut model = source.model.clone();
            model.primitives[0].mesh.colors = colors
                .iter()
                .map(|c| {
                    [
                        linear(c[0]),
                        linear(c[1]),
                        linear(c[2]),
                        f32::from(c[3]) / 255.0,
                    ]
                })
                .collect();
            Ok(export_glb(&model))
        })
    }

    /// The generated file holding a spline's bent mesh.
    pub fn spline_mesh_file(
        &mut self,
        desc: &SplineDesc,
        mesh: &SplineMeshDesc,
    ) -> Result<String, String> {
        let curve = spline_curve(desc)?;
        let source = self.source_model(&mesh.mesh)?;
        let text = ron_text(&(&desc.points, desc.closed, mesh))?;
        let k = key(&[b"spline", &source.hash.to_le_bytes(), text.as_bytes()]);
        let how = Deform {
            forward: axis(mesh.forward),
            repeat: mesh.repeat,
        };
        self.generated("spline", k, move |_| {
            let first = &source.model.primitives[0];
            let triangles = TriangleMesh {
                positions: first.mesh.positions.clone(),
                normals: match first.mesh.normals.len() == first.mesh.positions.len() {
                    true => first.mesh.normals.clone(),
                    false => vec![[0.0; 3]; first.mesh.positions.len()],
                },
                uvs: first.mesh.uvs.clone(),
                indices: first.mesh.indices.clone(),
            };
            let bent = spline::deform(&triangles, &curve, how)?;
            let mut data = mesh_data(&bent);
            if triangles.uvs.is_empty() {
                data.uvs.clear();
            }
            let model = ModelData {
                primitives: vec![Primitive::new(
                    data,
                    first.material,
                    Mat4::IDENTITY.to_cols_array_2d(),
                )],
                materials: source.model.materials.clone(),
                images: source.model.images.clone(),
                ..Default::default()
            };
            Ok(export_glb(&model))
        })
    }

    /// The instances a spline places, as children (without ids), in order along it.
    pub fn spline_instance_children(
        &self,
        desc: &SplineDesc,
        instances: &SplineInstancesDesc,
    ) -> Result<Vec<EntityDesc>, String> {
        if instances.asset.is_empty() {
            return Ok(Vec::new());
        }
        let curve = spline_curve(desc)?;
        let placements = spline::place(
            &curve,
            &Placing {
                spacing: instances.spacing.into(),
                start: instances.start.into(),
                end: instances.end.into(),
                offset: instances.offset.map(f64::from),
                align: instances.align,
                yaw_jitter: instances.yaw_jitter.into(),
                scale: instances.scale.map(f64::from),
                seed: instances.seed,
            },
        )?;
        let is_prefab = instances.asset.ends_with(".ron");
        Ok(placements
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let transform = Transform {
                    translation: p.position.as_vec3(),
                    rotation: p.rotation.as_quat(),
                    scale: Vec3::splat(p.scale as f32),
                };
                EntityDesc {
                    name: Some(format!("{SPLINE_INSTANCE_NAME} {}", i + 1)),
                    prefab: is_prefab.then(|| instances.asset.clone()),
                    mesh: (!is_prefab).then(|| MeshDesc::Gltf(instances.asset.clone())),
                    transform: transform_desc(&TransformDesc::default(), &transform),
                    ..Default::default()
                }
            })
            .collect())
    }

    // ----- The hook every edit passes through ---------------------------------------------

    /// Builds what the level-design sections in an edit describe into the edit's ordinary
    /// sections (see the module's documentation).
    pub(crate) fn derive_level_design(&mut self, edit: Edit) -> Result<Edit, String> {
        Ok(match edit {
            Edit::Entity {
                path,
                before,
                mut after,
            } => {
                let mut next = self.next_local_id().max(max_id(&after) + 1);
                self.derive_entity(&mut after, Some(&before), &mut next)?;
                Edit::Entity {
                    path,
                    before,
                    after,
                }
            }
            Edit::Insert { path, mut entity } => {
                let mut next = self.next_local_id().max(max_id(&entity) + 1);
                self.derive_tree(&mut entity, &mut next)?;
                Edit::Insert { path, entity }
            }
            Edit::Batch(edits) => Edit::Batch(
                edits
                    .into_iter()
                    .map(|e| self.derive_level_design(e))
                    .collect::<Result<_, _>>()?,
            ),
            other => other,
        })
    }

    fn derive_tree(&mut self, desc: &mut EntityDesc, next: &mut u64) -> Result<(), String> {
        self.derive_entity(desc, None, next)?;
        for child in &mut desc.children {
            self.derive_tree(child, next)?;
        }
        Ok(())
    }

    fn derive_entity(
        &mut self,
        desc: &mut EntityDesc,
        before: Option<&EntityDesc>,
        next: &mut u64,
    ) -> Result<(), String> {
        let sections = [
            desc.blockout.is_some(),
            desc.spline.is_some(),
            desc.vertex_paint.is_some(),
        ];
        if sections.iter().filter(|s| **s).count() > 1 {
            return Err(
                "an entity can be a blockout, a spline or painted, but only one of them".into(),
            );
        }
        if let Some(blockout) = desc.blockout.clone() {
            let file = self.blockout_file(&blockout)?;
            desc.mesh = Some(MeshDesc::Gltf(file.clone()));
            set_collider(desc, blockout.collision.then_some(file.as_str()));
        }

        if let Some(paint) = desc.vertex_paint.clone() {
            let file = self.paint_file(&paint)?;
            desc.mesh = Some(MeshDesc::Gltf(file));
        } else if let Some(old) = before.and_then(|b| b.vertex_paint.as_ref())
            && mesh_path(desc).is_some_and(is_generated)
        {
            // Paint taken off: the model it was painted on comes back.
            desc.mesh = Some(MeshDesc::Gltf(old.source.clone()));
        }

        let Some(spline) = desc.spline.clone() else {
            return Ok(());
        };
        spline_curve(&spline)?;
        if self.level_design.defer_splines {
            return Ok(());
        }
        match &spline.mesh {
            Some(mesh) if !mesh.mesh.is_empty() => {
                let file = self.spline_mesh_file(&spline, mesh)?;
                desc.mesh = Some(MeshDesc::Gltf(file.clone()));
                set_collider(desc, mesh.collision.then_some(file.as_str()));
            }
            _ => {
                if mesh_path(desc).is_some_and(is_generated) {
                    desc.mesh = None;
                }
                set_collider(desc, None);
            }
        }
        let wanted = match &spline.instances {
            Some(instances) => self.spline_instance_children(&spline, instances)?,
            None => Vec::new(),
        };
        let generated = |c: &EntityDesc| c.name.as_deref().is_some_and(is_spline_instance_name);
        let old: Vec<EntityDesc> = desc
            .children
            .iter()
            .filter(|c| generated(c))
            .cloned()
            .collect();
        let mut children: Vec<EntityDesc> = desc
            .children
            .iter()
            .filter(|c| !generated(c))
            .cloned()
            .collect();
        for (i, mut child) in wanted.into_iter().enumerate() {
            // An instance where it already was keeps its id, so rebuilding a spline that did
            // not move them changes nothing in the scene file.
            match old.get(i) {
                Some(existing)
                    if EntityDesc {
                        id: None,
                        ..existing.clone()
                    } == child =>
                {
                    child.id = existing.id;
                }
                _ => {
                    child.id = Some(*next);
                    *next += 1;
                }
            }
            children.push(child);
        }
        desc.children = children;
        Ok(())
    }

    /// Rebuilds any generated file an edit names that is not on disk (a checkout without the
    /// generated folder, or a file removed after a drag that an undo now names again).
    pub(crate) fn ensure_level_files(&mut self, edit: &Edit) {
        let root = self.asset_root().to_path_buf();
        let mut missing: Vec<EntityDesc> = Vec::new();
        let mut collect = |e: &EntityDesc| {
            if (e.blockout.is_some() || e.spline.is_some() || e.vertex_paint.is_some())
                && mesh_path(e).is_some_and(|p| is_generated(p) && !root.join(p).is_file())
            {
                missing.push(e.without_children());
            }
        };
        match edit {
            Edit::Entity { after, .. } => after.visit(&mut collect),
            Edit::Insert { entity, .. } => entity.visit(&mut collect),
            _ => return,
        }
        let defer = std::mem::replace(&mut self.level_design.defer_splines, false);
        for mut desc in missing {
            let mut next = u64::MAX / 2;
            if let Err(error) = self.derive_entity(&mut desc, None, &mut next) {
                ackee_engine::core::log::warn!(%error, "cannot rebuild a level-design mesh");
            }
        }
        self.level_design.defer_splines = defer;
    }

    /// Removes the generated files written during the interaction that just ended (the
    /// frames of a drag) that the scene no longer names.
    pub(crate) fn sweep_level_files(&mut self) {
        let written = std::mem::take(&mut self.level_design.written);
        if written.is_empty() {
            return;
        }
        let mut named = BTreeSet::new();
        for entity in &self.document().entities {
            entity.visit(&mut |e| {
                named.extend(mesh_path(e).map(str::to_owned));
                named.extend(collider_path(e).map(str::to_owned));
            });
        }
        for file in written.difference(&named) {
            let _ = std::fs::remove_file(self.asset_root().join(file));
        }
    }

    /// Writes every generated file the scene names that is missing; returns how many.
    pub fn rebuild_level_design(&mut self) -> Result<usize, String> {
        let mut count = 0;
        let entities = self.document().entities.clone();
        for entity in entities {
            let edit = Edit::Insert {
                path: vec![0],
                entity,
            };
            let before = self.level_design.written.len();
            self.ensure_level_files(&edit);
            count += self.level_design.written.len() - before;
        }
        // Rebuilt files are the scene's, not a drag's.
        self.level_design.written.clear();
        Ok(count)
    }

    /// Splines wait for [`Self::rebuild_spline`] while this is on (a handle being dragged).
    pub fn set_defer_splines(&mut self, defer: bool) {
        self.level_design.defer_splines = defer;
    }

    // ----- 78a: blockouts ------------------------------------------------------------------

    /// Places a blockout standing at `at`, its size and position snapped to `grid` metres
    /// when given.
    pub fn create_blockout(
        &mut self,
        shape: BlockoutShape,
        at: Vec3,
        grid: Option<f32>,
    ) -> Result<Entity, String> {
        let (shape, at) = match grid {
            Some(step) if step > 0.0 => (shape.snapped(step), (at / step).round() * step),
            _ => (shape, at),
        };
        let desc = EntityDesc {
            name: Some(format!("Blockout {}", shape.label())),
            transform: TransformDesc {
                translation: at.to_array(),
                ..Default::default()
            },
            blockout: Some(BlockoutDesc {
                shape,
                ..Default::default()
            }),
            ..Default::default()
        };
        self.create(desc, "Place blockout")
    }

    /// The blockout section of an entity.
    pub fn blockout(&self, entity: Entity) -> Option<BlockoutDesc> {
        self.description(entity)?.blockout
    }

    /// Replaces an entity's blockout section (and so its mesh and collider).
    pub fn set_blockout(
        &mut self,
        entity: Entity,
        blockout: BlockoutDesc,
        merge_key: Option<String>,
    ) -> Result<(), String> {
        self.modify(entity, "Blockout", merge_key, |desc| {
            desc.blockout = Some(blockout);
        })
    }

    /// Cuts a door-sized opening through the middle of a blockout's base, across its
    /// thinnest side.
    pub fn cut_doorway(&mut self, entity: Entity) -> Result<(), String> {
        let mut blockout = self
            .blockout(entity)
            .ok_or("the entity is not a blockout")?;
        let [w, h, d] = blockout.shape.size();
        let base = match blockout.origin {
            BlockoutOrigin::Bottom => [0.0, 0.0, 0.0],
            BlockoutOrigin::Center => [0.0, -h / 2.0, 0.0],
            BlockoutOrigin::Corner => [w / 2.0, 0.0, d / 2.0],
        };
        let mut cut = BlockoutCut::doorway(base, w.min(d));
        if w < d {
            cut.yaw = 90.0;
        }
        blockout.cuts.push(cut);
        self.modify(entity, "Cut doorway", None, |desc| {
            desc.blockout = Some(blockout);
        })
    }

    /// Takes the other selected blockouts away from the primary one, as cuts, and deletes
    /// them: one undo step. Cutters may be moved, turned about Y and scaled along their own
    /// axes (a cylinder evenly across), which is what a doorway or a window needs.
    pub fn subtract_selection(&mut self) -> Result<usize, String> {
        let target = self.selection().ok_or("select the blockout to cut, last")?;
        let mut blockout = self
            .blockout(target)
            .ok_or("the primary selection is not a blockout")?;
        let target_world = self.world_transform(target).ok_or("no such entity")?;
        let cutters: Vec<Entity> = self
            .selected()
            .into_iter()
            .filter(|&e| e != target)
            .collect();
        if cutters.is_empty() {
            return Err("select the blockouts to take away, and then the one to cut".into());
        }
        for &cutter in &cutters {
            let cut_desc = self
                .blockout(cutter)
                .ok_or("every other selected entity must be a blockout")?;
            let world = self.world_transform(cutter).ok_or("no such entity")?;
            let local = target_world.relative(&world);
            blockout.cuts.push(cut_from(&cut_desc, &local)?);
        }
        let path = self.authored_path(target)?;
        let paths = self.topmost_paths(&cutters)?;
        let mut steps = Vec::new();
        let edit = self.entity_edit(target, |desc| desc.blockout = Some(blockout))?;
        self.apply_step(&mut steps, edit)?;
        for p in paths.into_iter().rev() {
            let entity = history::entity_at(self.document(), &p)
                .expect("the document has the entity")
                .clone();
            self.apply_step(&mut steps, Edit::Remove { path: p, entity })?;
        }
        self.commit(steps, "Subtract");
        if let Some(entity) = self.entity_at_path(&path) {
            self.select(Some(entity));
        }
        Ok(cutters.len())
    }

    /// Sends blockouts to Blender through the live link's import (Phase 24j): their triangles,
    /// merged in the first entity's space, are kept as
    /// `.ackee/livelink/<name>/<name>.glb` — the file to open in Blender — and imported as
    /// `<folder>/<name>.glb`. When the Blender add-on later sends a model of the same name, it
    /// is a reimport of that file, and every entity using it shows the final art.
    ///
    /// With `replace`, the first entity takes the imported model as its mesh (and collider)
    /// in place of its blockout, and the others are deleted.
    pub fn export_blockouts_to_blender(
        &mut self,
        entities: &[Entity],
        name: &str,
        folder: &str,
        replace: bool,
    ) -> Result<crate::live_link::LiveLinkImport, String> {
        let (&first, _) = entities
            .split_first()
            .ok_or("select the blockouts to send")?;
        let base = self.world_transform(first).ok_or("no such entity")?;
        let mut merged = TriangleMesh::default();
        for &entity in entities {
            let desc = self
                .blockout(entity)
                .ok_or("every entity sent must be a blockout")?;
            let mesh = blockout_mesh(&desc)?;
            let world = self.world_transform(entity).ok_or("no such entity")?;
            let matrix = base.relative(&world).matrix();
            let normal_matrix = matrix.inverse().transpose();
            let offset = merged.positions.len() as u32;
            merged.positions.extend(
                mesh.positions
                    .iter()
                    .map(|p| matrix.transform_point3(Vec3::from(*p)).to_array()),
            );
            merged.normals.extend(mesh.normals.iter().map(|n| {
                normal_matrix
                    .transform_vector3(Vec3::from(*n))
                    .normalize_or(Vec3::Y)
                    .to_array()
            }));
            merged.uvs.extend_from_slice(&mesh.uvs);
            merged
                .indices
                .extend(mesh.indices.iter().map(|i| i + offset));
        }
        let project = self
            .project()
            .map(|p| p.dir.clone())
            .or_else(|| self.asset_root().parent().map(Path::to_path_buf))
            .ok_or("the editor has no project to keep the live link's files in")?;
        let send = crate::live_link::LiveLinkSend {
            name: name.to_owned(),
            folder: folder.to_owned(),
            place: false,
            files: vec![(format!("{name}.glb"), single_glb(mesh_data(&merged)))],
        };
        let import = self.receive_live_link(&project, &send)?;
        if replace {
            let model = import.model_reference.clone();
            let path = self.authored_path(first)?;
            let others: Vec<Entity> = entities[1..].to_vec();
            let mut paths = self.topmost_paths(&others)?;
            paths.retain(|p| *p != path);
            let mut steps = Vec::new();
            let edit = self.entity_edit(first, |desc| {
                desc.blockout = None;
                desc.mesh = Some(MeshDesc::Gltf(model.clone()));
                set_collider(desc, Some(model.as_str()));
            })?;
            self.apply_step(&mut steps, edit)?;
            for p in paths.into_iter().rev() {
                let entity = history::entity_at(self.document(), &p)
                    .expect("the document has the entity")
                    .clone();
                self.apply_step(&mut steps, Edit::Remove { path: p, entity })?;
            }
            self.commit(steps, "Replace blockout with model");
            self.history
                .combine_last(2, format!("Send {name} to Blender"));
            self.history.seal();
        }
        Ok(import)
    }

    // ----- 78b: splines --------------------------------------------------------------------

    /// Places a spline of two points, five metres long, starting at `at`.
    pub fn create_spline(&mut self, at: Vec3) -> Result<Entity, String> {
        let desc = EntityDesc {
            name: Some("Spline".into()),
            transform: TransformDesc {
                translation: at.to_array(),
                ..Default::default()
            },
            spline: Some(SplineDesc {
                points: vec![
                    SplinePointDesc::default(),
                    SplinePointDesc {
                        position: [0.0, 0.0, -5.0],
                        ..Default::default()
                    },
                ],
                ..Default::default()
            }),
            ..Default::default()
        };
        self.create(desc, "Place spline")
    }

    pub fn spline(&self, entity: Entity) -> Option<SplineDesc> {
        self.description(entity)?.spline
    }

    /// An entity's spline as a curve, and the matrix that puts it in the world.
    pub fn spline_world(&self, entity: Entity) -> Option<(Spline, Mat4)> {
        let desc = self.spline(entity)?;
        let curve = spline_curve(&desc).ok()?;
        Some((curve, self.world_transform(entity)?.matrix()))
    }

    pub fn set_spline(
        &mut self,
        entity: Entity,
        spline: SplineDesc,
        merge_key: Option<String>,
    ) -> Result<(), String> {
        self.modify(entity, "Spline", merge_key, |desc| {
            desc.spline = Some(spline)
        })
    }

    fn to_spline_space(&self, entity: Entity, world: Vec3) -> Result<[f32; 3], String> {
        let matrix = self
            .world_transform(entity)
            .ok_or("no such entity")?
            .matrix();
        let local = matrix.inverse().transform_point3(world);
        Ok(local.to_array().map(|x| (x * 10_000.0).round() / 10_000.0))
    }

    /// Adds a point at `world`: after point `after`, or at the end.
    pub fn add_spline_point(
        &mut self,
        entity: Entity,
        world: Vec3,
        after: Option<usize>,
    ) -> Result<usize, String> {
        let mut spline = self.spline(entity).ok_or("the entity is not a spline")?;
        let position = self.to_spline_space(entity, world)?;
        let index = match after {
            Some(i) if i < spline.points.len() => i + 1,
            _ => spline.points.len(),
        };
        spline.points.insert(
            index,
            SplinePointDesc {
                position,
                ..Default::default()
            },
        );
        self.modify(entity, "Add spline point", None, |desc| {
            desc.spline = Some(spline)
        })?;
        Ok(index)
    }

    /// Moves point `index` to `world`.
    pub fn move_spline_point(
        &mut self,
        entity: Entity,
        index: usize,
        world: Vec3,
        merge_key: Option<String>,
    ) -> Result<(), String> {
        let mut spline = self.spline(entity).ok_or("the entity is not a spline")?;
        let position = self.to_spline_space(entity, world)?;
        let point = spline.points.get_mut(index).ok_or("no such point")?;
        point.position = position;
        self.modify(entity, "Move spline point", merge_key, |desc| {
            desc.spline = Some(spline)
        })
    }

    /// Sets point `index`'s handle so that its tip is at `world` (`None`: automatic).
    pub fn set_spline_handle(
        &mut self,
        entity: Entity,
        index: usize,
        world: Option<Vec3>,
        merge_key: Option<String>,
    ) -> Result<(), String> {
        let mut spline = self.spline(entity).ok_or("the entity is not a spline")?;
        let tip = world.map(|w| self.to_spline_space(entity, w)).transpose()?;
        let point = spline.points.get_mut(index).ok_or("no such point")?;
        point.handle = tip.map(|t| std::array::from_fn(|k| t[k] - point.position[k]));
        self.modify(entity, "Spline handle", merge_key, |desc| {
            desc.spline = Some(spline)
        })
    }

    /// Removes point `index` (a spline keeps at least two).
    pub fn remove_spline_point(&mut self, entity: Entity, index: usize) -> Result<(), String> {
        let mut spline = self.spline(entity).ok_or("the entity is not a spline")?;
        if spline.points.len() <= 2 {
            return Err("a spline keeps at least two points".into());
        }
        if index >= spline.points.len() {
            return Err("no such point".into());
        }
        spline.points.remove(index);
        self.modify(entity, "Remove spline point", None, |desc| {
            desc.spline = Some(spline)
        })
    }

    /// Builds a spline's bend and instances now, as part of the undo step `merge_key` names
    /// (the drag that deferred them).
    pub fn rebuild_spline(
        &mut self,
        entity: Entity,
        merge_key: Option<String>,
    ) -> Result<(), String> {
        self.require_editing()?;
        self.level_design.defer_splines = false;
        let path = self.authored_path(entity)?;
        let before = history::entity_at(self.document(), &path)
            .ok_or("no such entity")?
            .clone();
        let edit = self.derive_level_design(Edit::Entity {
            path,
            after: before.clone(),
            before,
        })?;
        self.perform(edit, "Spline", merge_key)
    }

    // ----- 78c: vertex paint ---------------------------------------------------------------

    /// Starts painting an entity's model: its colours so far (white where unpainted), and its
    /// vertices in the world for the brush.
    pub fn begin_vertex_paint(&mut self, entity: Entity) -> Result<PaintStroke, String> {
        let desc = self.description(entity).ok_or("no such entity")?;
        if desc.blockout.is_some() || desc.spline.is_some() {
            return Err(
                "blockouts and splines are rebuilt from their sections; paint a model".into(),
            );
        }
        let (source, colors) = match &desc.vertex_paint {
            Some(paint) => {
                let colors = paint.colors();
                (paint.source.clone(), colors)
            }
            None => match &desc.mesh {
                Some(MeshDesc::Gltf(path)) => (path.clone(), None),
                Some(MeshDesc::Virtual(_)) => {
                    return Err("virtual geometry has no vertex colours to paint".into());
                }
                _ => return Err("only a model (a glTF file) can be painted".into()),
            },
        };
        let model = self.source_model(&source)?;
        let positions = &model.model.primitives[0].mesh.positions;
        let colors = match colors {
            Some(colors) if colors.len() == positions.len() => colors,
            _ => vec![[255; 4]; positions.len()],
        };
        let matrix = self
            .world_transform(entity)
            .ok_or("no such entity")?
            .matrix();
        Ok(PaintStroke {
            entity,
            scene_id: self.scene_id(entity),
            source,
            world: positions
                .iter()
                .map(|p| matrix.transform_point3(Vec3::from(*p)))
                .collect(),
            colors,
            changed: false,
        })
    }

    /// Records a stroke's colours on its entity: one undo step.
    pub fn commit_vertex_paint(&mut self, stroke: &PaintStroke) -> Result<(), String> {
        if !stroke.changed {
            return Ok(());
        }
        // An edit since the stroke began may have spawned the entity again.
        let entity = stroke
            .scene_id
            .and_then(|id| self.entity_with_scene_id(id))
            .unwrap_or(stroke.entity);
        let mut paint = self
            .description(entity)
            .and_then(|d| d.vertex_paint)
            .unwrap_or_else(|| VertexPaintDesc::blank(&stroke.source, 0));
        paint.source.clone_from(&stroke.source);
        paint.set_colors(&stroke.colors);
        self.modify(entity, "Paint vertices", None, |desc| {
            desc.vertex_paint = Some(paint)
        })
    }

    /// Takes an entity's paint off: its model comes back unpainted.
    pub fn clear_vertex_paint(&mut self, entity: Entity) -> Result<(), String> {
        self.modify(entity, "Clear vertex paint", None, |desc| {
            desc.vertex_paint = None
        })
    }
}

/// A paint stroke in progress: the colours change in memory, dab by dab, and the scene view
/// draws them over the model; [`Editor::commit_vertex_paint`] writes them when the stroke
/// ends, so a stroke is one undo step and one generated file.
#[derive(Debug, Clone)]
pub struct PaintStroke {
    pub entity: Entity,
    scene_id: Option<u64>,
    source: String,
    world: Vec<Vec3>,
    colors: Vec<[u8; 4]>,
    changed: bool,
}

impl PaintStroke {
    /// Paints `color` over the vertices within `radius` of `center`, `strength` of the way
    /// (0 to 1) at the middle and fading to nothing at the edge. Returns how many changed.
    pub fn dab(&mut self, center: Vec3, radius: f32, color: [u8; 4], strength: f32) -> usize {
        let radius = radius.max(1e-4);
        let mut count = 0;
        for (p, c) in self.world.iter().zip(&mut self.colors) {
            let d = p.distance(center) / radius;
            if d >= 1.0 {
                continue;
            }
            let x = 1.0 - d;
            let weight = strength.clamp(0.0, 1.0) * x * x * (3.0 - 2.0 * x);
            let next: [u8; 4] = std::array::from_fn(|k| {
                let a = f32::from(c[k]);
                (a + (f32::from(color[k]) - a) * weight).round() as u8
            });
            if next != *c {
                *c = next;
                count += 1;
            }
        }
        self.changed |= count > 0;
        count
    }

    /// Every vertex `color`.
    pub fn fill(&mut self, color: [u8; 4]) {
        for c in &mut self.colors {
            self.changed |= *c != color;
            *c = color;
        }
    }

    pub fn colors(&self) -> &[[u8; 4]] {
        &self.colors
    }

    /// The vertices in the world, for drawing the paint over the model while it is laid.
    pub fn vertices(&self) -> &[Vec3] {
        &self.world
    }

    pub fn is_changed(&self) -> bool {
        self.changed
    }
}

/// The largest id in a tree.
fn max_id(desc: &EntityDesc) -> u64 {
    let mut max = 0;
    desc.visit(&mut |e| max = max.max(e.id.unwrap_or(0)));
    max
}

/// A cutter's blockout as a cut, at `local` (its place in the target's space).
fn cut_from(desc: &BlockoutDesc, local: &Transform) -> Result<BlockoutCut, String> {
    let q: Quat = local.rotation;
    if q.x.abs() > 1e-4 || q.z.abs() > 1e-4 {
        return Err("a cutter may be turned about Y only".into());
    }
    if !desc.cuts.is_empty() {
        return Err("a cutter with cuts of its own cannot be taken away".into());
    }
    let s = local.scale;
    if s.min_element() <= 0.0 {
        return Err("a cutter must not be mirrored or flattened".into());
    }
    let size = |v: [f32; 3]| [v[0] * s.x, v[1] * s.y, v[2] * s.z];
    let shape = match desc.shape {
        BlockoutShape::Box { size: v } => BlockoutShape::Box { size: size(v) },
        BlockoutShape::Stairs { size: v, steps } => BlockoutShape::Stairs {
            size: size(v),
            steps,
        },
        BlockoutShape::Ramp { size: v } => BlockoutShape::Ramp { size: size(v) },
        BlockoutShape::Arch {
            size: v,
            radius,
            spring,
            segments,
        } => {
            if (s.x - s.y).abs() > 1e-4 {
                return Err("an arch cutter must be scaled evenly across and up".into());
            }
            BlockoutShape::Arch {
                size: size(v),
                radius: radius * s.x,
                spring: spring * s.y,
                segments,
            }
        }
        BlockoutShape::Cylinder {
            radius,
            height,
            segments,
        } => {
            if (s.x - s.z).abs() > 1e-4 {
                return Err("a cylinder cutter must be scaled evenly across".into());
            }
            BlockoutShape::Cylinder {
                radius: radius * s.x,
                height: height * s.y,
                segments,
            }
        }
    };
    let yaw = (2.0 * q.y.atan2(q.w)).to_degrees();
    let round = |x: f32| (x * 10_000.0).round() / 10_000.0;
    Ok(BlockoutCut {
        shape,
        origin: desc.origin,
        offset: local.translation.to_array().map(round),
        yaw: round(yaw),
    })
}

/// The generated files a tree names, for the scene's own bookkeeping and the tests.
pub fn generated_files(desc: &EntityDesc) -> BTreeMap<String, usize> {
    let mut files = BTreeMap::new();
    desc.visit(&mut |e| {
        for path in [mesh_path(e), collider_path(e)].into_iter().flatten() {
            if is_generated(path) {
                *files.entry(path.to_owned()).or_default() += 1;
            }
        }
    });
    files
}
