//! Water in the editor (Phase 52h): bodies made from the preset library and changed as one
//! undo step each; what the world draws and floats on follows the file.

use std::path::{Path, PathBuf};

use ackee_engine::core::math::Vec3;
use ackee_engine::ecs::Entity;
use ackee_engine::scene::format::{EntityDesc, TransformDesc};
use ackee_engine::scene::water::WaterBodyDesc;
use ackee_engine::water::WaterBodyComponent;
use ackee_engine::water_core::WaterBody;

use ackee_engine::water_core::Shape;

use crate::editor::Editor;
use crate::gizmos::{GizmoLine, GizmoShape};
use crate::history::Edit;

/// A water body's outline and point handles, placed at `origin` (Phase 52h). An ocean has no
/// outline: it is everywhere.
pub fn water_lines(origin: Vec3, body: &WaterBody) -> Vec<GizmoLine> {
    let mut lines = Vec::new();
    let mut segment = |a: Vec3, b: Vec3, shape: GizmoShape| {
        lines.push(GizmoLine {
            from: origin + a,
            to: origin + b,
            shape,
        });
    };
    let mut handles = Vec::new();
    match &body.shape {
        Shape::Ocean => {}
        Shape::Lake { shore } => {
            let at = |p: [f32; 2]| Vec3::new(p[0], body.level, p[1]);
            for i in 0..shore.len() {
                segment(
                    at(shore[i]),
                    at(shore[(i + 1) % shore.len()]),
                    GizmoShape::WaterOutline,
                );
                handles.push(at(shore[i]));
            }
        }
        Shape::River { points, width } => {
            for w in points.windows(2) {
                let (a, b) = (Vec3::from_array(w[0]), Vec3::from_array(w[1]));
                let along = Vec3::new(b.x - a.x, 0.0, b.z - a.z).normalize_or_zero();
                let side = Vec3::new(-along.z, 0.0, along.x) * (width * 0.5);
                segment(a + side, b + side, GizmoShape::WaterOutline);
                segment(a - side, b - side, GizmoShape::WaterOutline);
            }
            handles.extend(points.iter().map(|p| Vec3::from_array(*p)));
        }
        Shape::Custom { min, max } => {
            let corners = [
                Vec3::new(min[0], body.level, min[1]),
                Vec3::new(max[0], body.level, min[1]),
                Vec3::new(max[0], body.level, max[1]),
                Vec3::new(min[0], body.level, max[1]),
            ];
            for i in 0..4 {
                segment(corners[i], corners[(i + 1) % 4], GizmoShape::WaterOutline);
            }
            handles.extend([corners[0], corners[2]]);
        }
    }
    for h in handles {
        for axis in [Vec3::X, Vec3::Z] {
            segment(h - axis * 0.5, h + axis * 0.5, GizmoShape::WaterHandle);
        }
    }
    lines
}

impl Editor {
    /// Writes `water/<name>.water.ron` and adds an entity placing it at `at`: one undo step.
    pub fn create_water(
        &mut self,
        name: &str,
        body: &WaterBody,
        at: Vec3,
    ) -> Result<Entity, String> {
        self.require_editing()?;
        if name.is_empty() || name.contains(['/', '\\', '.']) {
            return Err(format!("`{name}` is not a water body's name"));
        }
        let relative = PathBuf::from(format!("water/{name}.water.ron"));
        let full = self.asset_root().join(&relative);
        if full.exists() {
            return Err(format!("`{}` already exists", relative.display()));
        }
        self.perform(
            Edit::File {
                path: relative.clone(),
                before: None,
                after: Some(body.to_ron()),
            },
            &format!("Create water {name}"),
            None,
        )?;
        let desc = EntityDesc {
            name: Some(name.to_owned()),
            transform: TransformDesc {
                translation: at.to_array(),
                ..Default::default()
            },
            water_body: Some(WaterBodyDesc {
                asset: relative.to_string_lossy().replace('\\', "/"),
            }),
            ..Default::default()
        };
        let entity = self.create(desc, &format!("Place water {name}"))?;
        self.history.seal();
        Ok(entity)
    }

    /// An entity's water body, as its file says.
    pub fn water_body(&self, entity: Entity) -> Option<(String, WaterBody)> {
        let water = self.world().get::<WaterBodyComponent>(entity)?;
        Some((water.asset.clone(), water.body.clone()))
    }

    /// Rewrites an entity's water file: one undo step, and the world follows. Changes with the
    /// same `merge` key in a row (a drag in the inspector) make one step between them.
    pub fn set_water(
        &mut self,
        entity: Entity,
        body: &WaterBody,
        merge: Option<String>,
    ) -> Result<(), String> {
        self.require_editing()?;
        let (asset, _) = self
            .water_body(entity)
            .ok_or("the entity is not a body of water")?;
        let relative = PathBuf::from(&asset);
        let before = std::fs::read_to_string(self.asset_root().join(&relative)).ok();
        self.perform(
            Edit::File {
                path: relative,
                before,
                after: Some(body.to_ron()),
            },
            "Change water",
            merge.clone(),
        )?;
        if merge.is_none() {
            self.history.seal();
        }
        Ok(())
    }

    /// After a water file was written (or undone): every entity placing it takes the new
    /// body, and its surface is drawn anew.
    pub(crate) fn refresh_water(&mut self, path: &Path) {
        let asset = path.to_string_lossy().replace('\\', "/");
        let Ok(text) = std::fs::read_to_string(self.asset_root().join(path)) else {
            return;
        };
        let Ok(body) = WaterBody::parse(&text) else {
            return;
        };
        let entities: Vec<Entity> = self
            .world()
            .query_ref::<(Entity, &WaterBodyComponent)>()
            .filter(|(_, water)| water.asset == asset)
            .map(|(entity, _)| entity)
            .collect();
        for entity in entities {
            let world = self.world_mut();
            let _ = world.insert(
                entity,
                WaterBodyComponent {
                    asset: asset.clone(),
                    body: body.clone(),
                },
            );
            let _ = world.remove::<ackee_engine::render::water::WaterSurface>(entity);
        }
    }
}
