//! Placement (Phase 78d) beyond the transform gizmo: a scatter brush that drops a model or a
//! prefab on whatever surface is under it with random turns and sizes, and pivot editing
//! that moves an entity's origin without moving what it holds.
//!
//! Snapping to surfaces and normals, vertex snapping and the measuring tool were built in
//! the editor's level-editing pass (the scene view's `Surface snapping` and `Measure`); the
//! snap presets are the scene view's too (`crate::level` in the editor).
//!
//! A scatter goes into a group entity of its own ("Scatter: rock"), one child per instance,
//! so it can be moved, hidden, erased from or deleted as one. Each dab is an edit of the
//! group, and a stroke's dabs share a merge key: one stroke is one undo step. The random
//! numbers come from the settings' seed and the dab's number, so the same strokes over the
//! same scene place the same instances.

use ackee_engine::core::math::{Quat, Vec3};
use ackee_engine::ecs::Entity;
use ackee_engine::scene::Transform;
use ackee_engine::scene::format::{EntityDesc, MeshDesc, TransformDesc};
use ackee_geometry::exact::Sequence;

use crate::editor::{Editor, transform_desc};
use crate::history::{self, Edit};
use crate::picking::Ray;

/// What the scatter brush places, and how.
#[derive(Debug, Clone, PartialEq)]
pub struct ScatterSettings {
    /// A glTF model or a prefab (`.ron`), relative to the asset directory.
    pub asset: String,
    /// Metres.
    pub radius: f32,
    /// Instances tried per dab.
    pub count: u32,
    /// No two instances closer than this, in metres.
    pub spacing: f32,
    /// A random scale in this range.
    pub scale: [f32; 2],
    /// A random turn about up of up to this many degrees either way (180: any way).
    pub yaw: f32,
    /// Stand each instance on the surface's normal rather than upright.
    pub align_to_normal: bool,
    /// Metres each instance is sunk into the surface, so a rock does not perch on its tip.
    pub sink: f32,
    pub seed: u64,
}

impl Default for ScatterSettings {
    fn default() -> Self {
        Self {
            asset: String::new(),
            radius: 4.0,
            count: 6,
            spacing: 1.0,
            scale: [0.8, 1.2],
            yaw: 180.0,
            align_to_normal: false,
            sink: 0.0,
            seed: 1,
        }
    }
}

impl Editor {
    /// The group a scatter of `asset` goes into: the scene's top-level `"Scatter: <name>"`
    /// entity, made (at the origin) when there is none.
    pub fn scatter_group(&mut self, asset: &str) -> Result<Entity, String> {
        let stem = std::path::Path::new(asset)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "asset".into());
        let name = format!("Scatter: {stem}");
        let existing = self
            .document()
            .entities
            .iter()
            .position(|e| e.name.as_deref() == Some(name.as_str()) && e.prefab.is_none());
        if let Some(index) = existing
            && let Some(entity) = self.entity_at(index)
        {
            return Ok(entity);
        }
        let group = EntityDesc {
            name: Some(name),
            ..Default::default()
        };
        // Not through `create`, which would make the name unique and miss this one next time.
        let path = vec![self.document().entities.len()];
        let mut group = group;
        self.give_fresh_ids(&mut group);
        self.perform(
            Edit::Insert {
                path: path.clone(),
                entity: group,
            },
            "Scatter",
            None,
        )?;
        self.entity_at_path(&path)
            .ok_or_else(|| "the group was not made".into())
    }

    /// One dab of the scatter brush around `center`: up to `settings.count` instances dropped
    /// onto the surfaces below random points of the brush's disc, each kept `spacing` from the
    /// group's other instances. `dab` numbers the dab (for its random numbers) and
    /// `merge_key` names the stroke. Returns how many were placed.
    pub fn scatter_dab(
        &mut self,
        group: Entity,
        center: Vec3,
        settings: &ScatterSettings,
        dab: u64,
        merge_key: Option<String>,
    ) -> Result<usize, String> {
        if settings.asset.is_empty() {
            return Err("choose a model or a prefab to scatter".into());
        }
        let group_world = self.world_transform(group).ok_or("no such entity")?;
        let mut taken: Vec<Vec3> = self
            .children_of(group)
            .iter()
            .filter_map(|&c| self.world_transform(c))
            .map(|t| t.translation)
            .collect();
        let mut random = Sequence::new(settings.seed ^ dab.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let radius = settings.radius.max(0.01);
        let mut placed = Vec::new();
        for _ in 0..settings.count {
            // Every try draws the same five numbers, so a miss does not shift the next try's.
            let r = radius * random.unit().sqrt() as f32;
            let angle = random.range(0.0, 360.0);
            let yaw = random.range(-f64::from(settings.yaw), f64::from(settings.yaw)) as f32;
            let scale = random.range(settings.scale[0].into(), settings.scale[1].into()) as f32;
            let _spare = random.unit();
            let (s, c) = ackee_geometry::exact::sin_cos_degrees(angle);
            let at = center + Vec3::new(r * c as f32, 0.0, r * s as f32);
            let ray = Ray {
                origin: at + Vec3::Y * (radius * 2.0 + 50.0),
                direction: Vec3::NEG_Y,
            };
            let Some(hit) = self.raycast_surface(&ray, &[group]) else {
                continue;
            };
            if taken
                .iter()
                .any(|p| p.distance(hit.point) < settings.spacing)
            {
                continue;
            }
            let up = if settings.align_to_normal {
                hit.normal
            } else {
                Vec3::Y
            };
            let rotation =
                Quat::from_rotation_arc(Vec3::Y, up) * Quat::from_rotation_y(yaw.to_radians());
            let world = Transform {
                translation: hit.point - up * settings.sink,
                rotation,
                scale: Vec3::splat(scale),
            };
            taken.push(hit.point);
            placed.push(group_world.relative(&world));
        }
        if placed.is_empty() {
            return Ok(0);
        }
        let is_prefab = settings.asset.ends_with(".ron");
        let stem = std::path::Path::new(&settings.asset)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "instance".into());
        let count = placed.len();
        let path = self.authored_path(group)?;
        let before = history::entity_at(self.document(), &path)
            .ok_or("no such entity")?
            .clone();
        let mut after = before.clone();
        let first = before.children.len();
        let children = placed
            .iter()
            .enumerate()
            .map(|(i, local)| EntityDesc {
                name: Some(format!("{stem} {}", first + i + 1)),
                prefab: is_prefab.then(|| settings.asset.clone()),
                mesh: (!is_prefab).then(|| MeshDesc::Gltf(settings.asset.clone())),
                transform: transform_desc(&TransformDesc::default(), local),
                ..Default::default()
            })
            .collect();
        let mut fresh = EntityDesc {
            children,
            ..Default::default()
        };
        self.give_fresh_ids(&mut fresh);
        after.children.extend(fresh.children);
        self.perform(
            Edit::Entity {
                path,
                before,
                after,
            },
            "Scatter",
            merge_key,
        )?;
        Ok(count)
    }

    /// Takes the group's instances within `radius` of `center` (on the ground plane) away.
    /// Returns how many.
    pub fn erase_scatter(
        &mut self,
        group: Entity,
        center: Vec3,
        radius: f32,
        merge_key: Option<String>,
    ) -> Result<usize, String> {
        let children = self.children_of(group);
        let inside: Vec<bool> = children
            .iter()
            .map(|&c| {
                self.world_transform(c).is_some_and(|t| {
                    let d = t.translation - center;
                    Vec3::new(d.x, 0.0, d.z).length() < radius
                })
            })
            .collect();
        let count = inside.iter().filter(|i| **i).count();
        if count == 0 {
            return Ok(0);
        }
        let path = self.authored_path(group)?;
        let before = history::entity_at(self.document(), &path)
            .ok_or("no such entity")?
            .clone();
        let mut after = before.clone();
        // The document's children are the group's own; a prefab group's would differ.
        if after.children.len() != inside.len() {
            return Err("the scatter group's children are not its own to erase".into());
        }
        let mut keep = inside.iter().map(|i| !i);
        after.children.retain(|_| keep.next().unwrap_or(true));
        self.perform(
            Edit::Entity {
                path,
                before,
                after,
            },
            "Erase scatter",
            merge_key,
        )?;
        Ok(count)
    }

    /// Moves an entity's origin to `world` without moving its children in the world: a
    /// group's pivot, which the gizmo then turns and scales it around. Its turn and scale
    /// stay as they are. An entity that draws a mesh is refused, since a mesh's origin is its
    /// model's (set it in Blender, or group the entity and move the group's), and so is a
    /// prefab instance, whose children are the prefab's (open the prefab to move its root's).
    pub fn move_pivot(&mut self, entity: Entity, world: Vec3) -> Result<(), String> {
        let desc = self.description(entity).ok_or("no such entity")?;
        if desc.mesh.is_some() {
            return Err(
                "a mesh's origin is its model's: group the entity and move the group's pivot"
                    .into(),
            );
        }
        if self.prefab_template(entity).is_some() {
            return Err("open the prefab to move its root's pivot".into());
        }
        let old_world = self.world_transform(entity).ok_or("no such entity")?;
        let new_world = Transform {
            translation: world,
            ..old_world
        };
        let parent_world = self
            .parent_of(entity)
            .and_then(|p| self.world_transform(p))
            .unwrap_or_default();
        let path = self.authored_path(entity)?;
        let before = history::entity_at(self.document(), &path)
            .ok_or("no such entity")?
            .clone();
        let mut after = before.clone();
        after.transform = transform_desc(&before.transform, &parent_world.relative(&new_world));
        // Each child's place in the world stays: old_world * child = new_world * child'.
        for child in &mut after.children {
            let local = child.transform.to_transform();
            let child_world = old_world.mul_transform(&local);
            child.transform = transform_desc(&child.transform, &new_world.relative(&child_world));
        }
        self.perform(
            Edit::Entity {
                path,
                before,
                after,
            },
            "Move pivot",
            None,
        )
    }
}

/// The world position of a point the given number of metres along a ray, rounded to a grid
/// step when there is one: where a snapped placement lands.
pub fn snapped(point: Vec3, grid: Option<f32>) -> Vec3 {
    match grid {
        Some(step) if step > 0.0 => (point / step).round() * step,
        _ => point,
    }
}
