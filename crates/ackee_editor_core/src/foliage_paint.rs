//! Painting foliage (Phase 77f): instanced meshes brushed onto any surface the scene view can
//! hit -- a terrain's ground, a cliff model, a roof -- and erased again, kept in a painted
//! foliage file rather than as entities ([`ackee_engine::scene::foliage_paint`]).
//!
//! The brush works as the terrain's tree brush does, and as Phase 78d's scatter brush does
//! where it can: placements come from a lattice fixed in the world, one candidate a lattice
//! cell for each foliage type, seeded by the cell and the brush's seed
//! ([`lattice_hash`]), so where an instance lands depends on where it is and not on how the
//! stroke was dabbed, and painting over a spot twice adds nothing the first stroke did not.
//! Each candidate inside the dab is dropped straight down onto whatever surface is below it
//! ([`Editor::raycast_surface`], every visible mesh and terrain) and kept when its type's slope
//! and height rules accept the surface there, its spacing from instances of its type allows,
//! and its cell's draw is under the brush's strength. Density is per type: a type of 4 per
//! hundred square metres has lattice cells five metres across.
//!
//! A stroke is one undoable edit of the file (an `Edit::File` merged by the stroke's key). A
//! procedural foliage volume fills its box the same way with its own seed, all at once, and
//! filling it again replaces exactly what it placed before.

use std::path::{Path, PathBuf};

use ackee_engine::ecs::Entity;
use ackee_engine::prelude::{Quat, Vec3};
use ackee_engine::scene::foliage_paint::{
    FoliageTypeDesc, PaintedFoliage, PaintedInstance, lattice_hash, unit,
};

use crate::Editor;
use crate::history::Edit;
use crate::picking::Ray;

/// How a dab paints or erases.
#[derive(Debug, Clone, PartialEq)]
pub struct FoliageBrush {
    /// The painted foliage file, relative to the asset directory.
    pub file: String,
    /// The types it paints or erases, by index; empty is every type.
    pub types: Vec<u16>,
    /// Metres from the dab's centre on the ground plane.
    pub radius: f32,
    /// 0 to 1: the share of each type's density placed.
    pub strength: f32,
    pub seed: u64,
}

impl Default for FoliageBrush {
    fn default() -> Self {
        Self {
            file: String::new(),
            types: Vec::new(),
            radius: 8.0,
            strength: 1.0,
            seed: 0,
        }
    }
}

/// The lattice cell side for a type: one candidate a cell gives its density.
pub fn lattice_side(kind: &FoliageTypeDesc) -> f32 {
    (100.0 / kind.density.max(1e-3)).sqrt().max(0.05)
}

/// One candidate of a type's lattice: where it is on the ground plane, and its hash.
fn candidates(
    kind: usize,
    desc: &FoliageTypeDesc,
    seed: u64,
    center: Vec3,
    radius: f32,
) -> Vec<(f32, f32, u64)> {
    let side = lattice_side(desc);
    let seed = seed ^ ((kind as u64 + 1) << 56);
    let lo = ((center.x - radius) / side).floor() as i64;
    let hi = ((center.x + radius) / side).ceil() as i64;
    let lo_z = ((center.z - radius) / side).floor() as i64;
    let hi_z = ((center.z + radius) / side).ceil() as i64;
    let mut out = Vec::new();
    for x in lo..=hi {
        for z in lo_z..=hi_z {
            let h = lattice_hash(x, z, seed);
            let px = (x as f32 + unit(h, 1)) * side;
            let pz = (z as f32 + unit(h, 2)) * side;
            let (dx, dz) = (px - center.x, pz - center.z);
            if dx * dx + dz * dz <= radius * radius {
                out.push((px, pz, h));
            }
        }
    }
    out
}

/// An instance's rotation: a yaw from its hash, leaning `align` of the way to the surface's
/// normal.
fn rotation(hash: u64, normal: Vec3, align: f32) -> Quat {
    let yaw = Quat::from_rotation_y(unit(hash, 4) * std::f32::consts::TAU);
    let lean = Quat::from_rotation_arc(Vec3::Y, normal.normalize_or(Vec3::Y));
    Quat::IDENTITY.slerp(lean, align.clamp(0.0, 1.0)) * yaw
}

impl Editor {
    /// A painted foliage file as it is on disk (or empty, where there is none yet).
    pub fn painted_foliage(&self, file: &str) -> Result<PaintedFoliage, String> {
        let path = self.asset_root().join(file);
        if !path.exists() {
            return Ok(PaintedFoliage::default());
        }
        PaintedFoliage::load(&path).map_err(|e| e.to_string())
    }

    /// Entities that hold painted foliage or a foliage volume: looked through by the brush,
    /// which paints onto surfaces, not onto their boxes.
    fn foliage_holders(&self) -> Vec<Entity> {
        self.hierarchy()
            .into_iter()
            .map(|row| row.entity)
            .filter(|&e| {
                self.description(e)
                    .is_some_and(|d| d.painted_foliage.is_some() || d.foliage_volume.is_some())
            })
            .collect()
    }

    /// The surface straight below a point on the ground plane, from `top` down.
    fn surface_below(&mut self, x: f32, z: f32, top: f32, skip: &[Entity]) -> Option<(Vec3, Vec3)> {
        let ray = Ray {
            origin: Vec3::new(x, top, z),
            direction: Vec3::NEG_Y,
        };
        self.raycast_surface(&ray, skip).map(|hit| {
            // Facing the ray means facing up from above, except on an overhang's underside,
            // which a ray from above never meets first.
            (hit.point, hit.normal)
        })
    }

    /// Places the brush's types around `center`: the instances added. `bottom` is how far
    /// below the centre a surface may be, `top` how far above it the drop starts.
    #[allow(clippy::too_many_arguments)]
    fn place(
        &mut self,
        foliage: &mut PaintedFoliage,
        brush: &FoliageBrush,
        center: Vec3,
        radius: f32,
        span: (f32, f32),
        volume: u64,
        inside: &dyn Fn(Vec3) -> bool,
    ) -> usize {
        let skip = self.foliage_holders();
        let types: Vec<usize> = match brush.types.is_empty() {
            true => (0..foliage.types.len()).collect(),
            false => brush
                .types
                .iter()
                .map(|&t| usize::from(t))
                .filter(|&t| t < foliage.types.len())
                .collect(),
        };
        let mut added = 0;
        for kind in types {
            let desc = foliage.types[kind].clone();
            for (x, z, hash) in candidates(kind, &desc, brush.seed, center, radius) {
                if unit(hash, 3) >= brush.strength.clamp(0.0, 1.0) {
                    continue;
                }
                let Some((point, normal)) = self.surface_below(x, z, center.y + span.0, &skip)
                else {
                    continue;
                };
                if point.y < center.y - span.1
                    || !inside(point)
                    || !desc.accepts(point.y, normal.to_array())
                {
                    continue;
                }
                let spacing = desc.spacing.max(0.0);
                let crowded = foliage.instances.iter().any(|i| {
                    usize::from(i.kind) == kind
                        && Vec3::from(i.position).distance_squared(point) < spacing * spacing
                });
                if crowded {
                    continue;
                }
                let scale = desc.scale[0] + (desc.scale[1] - desc.scale[0]) * unit(hash, 5);
                let rotation = rotation(hash, normal, desc.align_to_normal);
                let position = point - rotation * Vec3::Y * desc.sink;
                foliage.instances.push(PaintedInstance {
                    kind: kind as u16,
                    position: position.to_array(),
                    rotation: rotation.to_array(),
                    scale,
                    volume,
                });
                added += 1;
            }
        }
        added
    }

    fn write_foliage(
        &mut self,
        file: &str,
        before: &PaintedFoliage,
        after: &PaintedFoliage,
        label: &str,
        merge_key: Option<String>,
    ) -> Result<(), String> {
        let path = self.asset_root().join(file);
        let before_text = path.exists().then(|| before.to_ron());
        self.perform(
            Edit::File {
                path: PathBuf::from(file),
                before: before_text,
                after: Some(after.to_ron()),
            },
            label,
            merge_key,
        )
    }

    /// Paints one dab: the instances added. A stroke's dabs share `merge_key`, so the stroke
    /// undoes as one.
    pub fn paint_foliage(
        &mut self,
        center: Vec3,
        brush: &FoliageBrush,
        merge_key: Option<String>,
    ) -> Result<usize, String> {
        if brush.file.is_empty() {
            return Err("the brush names no painted foliage file".into());
        }
        let before = self.painted_foliage(&brush.file)?;
        if before.types.is_empty() {
            return Err(format!("`{}` has no foliage types to paint", brush.file));
        }
        let mut after = before.clone();
        let radius = brush.radius.max(0.01);
        let added = self.place(
            &mut after,
            brush,
            center,
            radius,
            (radius * 2.0 + 50.0, radius * 2.0 + 50.0),
            0,
            &|_| true,
        );
        if added > 0 {
            self.write_foliage(&brush.file, &before, &after, "Paint Foliage", merge_key)?;
        }
        Ok(added)
    }

    /// Erases the brush's types within its radius of `center` (on the ground plane): the
    /// instances removed.
    pub fn erase_foliage(
        &mut self,
        center: Vec3,
        brush: &FoliageBrush,
        merge_key: Option<String>,
    ) -> Result<usize, String> {
        let before = self.painted_foliage(&brush.file)?;
        let mut after = before.clone();
        let r2 = brush.radius.max(0.0).powi(2);
        after.instances.retain(|i| {
            let typed = brush.types.is_empty() || brush.types.contains(&i.kind);
            let (dx, dz) = (i.position[0] - center.x, i.position[2] - center.z);
            !(typed && dx * dx + dz * dz <= r2)
        });
        let removed = before.instances.len() - after.instances.len();
        if removed > 0 {
            self.write_foliage(&brush.file, &before, &after, "Erase Foliage", merge_key)?;
        }
        Ok(removed)
    }

    /// Fills an entity's foliage volume: what it placed before goes, and its box is scattered
    /// afresh with its types and seed. The instances placed.
    pub fn fill_foliage_volume(&mut self, entity: Entity) -> Result<usize, String> {
        let desc = self.description(entity).ok_or("no such entity")?;
        let volume = desc
            .foliage_volume
            .clone()
            .ok_or("the entity has no foliage volume")?;
        let id = desc.id.ok_or("the volume has no id")?;
        let transform = self
            .world_transform(entity)
            .ok_or("the volume is not placed")?;
        let before = self.painted_foliage(&volume.file)?;
        let mut after = before.clone();
        after.instances.retain(|i| i.volume != id);
        let types = volume
            .types
            .iter()
            .filter_map(|name| after.kind(name))
            .collect::<Vec<_>>();
        if !volume.types.is_empty() && types.is_empty() {
            return Err(format!("`{}` has none of the volume's types", volume.file));
        }
        // The density multiplier scales every type's lattice the same.
        for kind in &mut after.types {
            kind.density *= volume.density.max(0.0);
        }
        let half = Vec3::from(volume.half_extents).abs() * transform.scale.abs();
        let inverse = transform.matrix().inverse();
        let local_half = Vec3::from(volume.half_extents).abs();
        let inside = move |p: Vec3| {
            let local = inverse.transform_point3(p);
            local.abs().cmple(local_half + Vec3::splat(1e-4)).all()
        };
        let brush = FoliageBrush {
            file: volume.file.clone(),
            types,
            radius: half.x.hypot(half.z),
            strength: 1.0,
            seed: volume.seed,
        };
        let center = transform.translation;
        let reach = half.length();
        let placed = self.place(
            &mut after,
            &brush,
            center,
            brush.radius,
            (reach, reach),
            id,
            &inside,
        );
        after.types = before.types.clone();
        self.write_foliage(&volume.file, &before, &after, "Fill Foliage Volume", None)?;
        self.history.seal();
        Ok(placed)
    }

    /// Where a painted foliage file lives on disk.
    pub fn painted_foliage_path(&self, file: &str) -> PathBuf {
        self.asset_root().join(Path::new(file))
    }
}
