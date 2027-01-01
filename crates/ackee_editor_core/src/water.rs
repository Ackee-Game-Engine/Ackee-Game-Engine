//! Water in the editor (Phase 52h): bodies made from the preset library and changed as one
//! undo step each; what the world draws and floats on follows the file. The outline's points
//! are handles dragged in the viewport, and flow is painted over a body with a brush (Phase
//! 52b's painted corrections), each drag one undo step.

use std::path::{Path, PathBuf};

use ackee_engine::core::math::Vec3;
use ackee_engine::ecs::Entity;
use ackee_engine::scene::format::{EntityDesc, TransformDesc};
use ackee_engine::scene::water::WaterBodyDesc;
use ackee_engine::water::WaterBodyComponent;
use ackee_engine::water_core::WaterBody;

use ackee_engine::water_core::{FlowMap, Shape};

use crate::editor::Editor;
use crate::gizmos::{GizmoLine, GizmoShape};
use crate::history::Edit;
use crate::picking::Ray;

/// The merge key a handle drag's changes share, so the drag is one undo step.
pub const HANDLE_MERGE: &str = "water handle";
/// The merge key a flow stroke's dabs share.
pub const FLOW_MERGE: &str = "water flow";

/// A body's outline handles in its own space, in order: a lake's shore points, a river's
/// points (at their levels), a custom body's two corners. An ocean has none.
pub fn handles(body: &WaterBody) -> Vec<Vec3> {
    match &body.shape {
        // Poured water has the outline the ground gives it.
        Shape::Ocean | Shape::Basin(_) => Vec::new(),
        Shape::Lake { shore } => shore
            .iter()
            .map(|p| Vec3::new(p[0], body.level, p[1]))
            .collect(),
        Shape::River { points, .. } => points.iter().map(|p| Vec3::from_array(*p)).collect(),
        Shape::Custom { min, max } => vec![
            Vec3::new(min[0], body.level, min[1]),
            Vec3::new(max[0], body.level, max[1]),
        ],
    }
}

/// The body with handle `index` moved to `(x, z)` in its space: a river's point keeps its
/// level, and a custom body's corners stay its least and greatest whichever is dragged past the
/// other. `None` for a handle the body does not have.
pub fn move_handle(body: &WaterBody, index: usize, x: f32, z: f32) -> Option<WaterBody> {
    let mut moved = body.clone();
    match &mut moved.shape {
        Shape::Ocean | Shape::Basin(_) => return None,
        Shape::Lake { shore } => *shore.get_mut(index)? = [x, z],
        Shape::River { points, .. } => {
            let point = points.get_mut(index)?;
            *point = [x, point[1], z];
        }
        Shape::Custom { min, max } => {
            let (a, b) = match index {
                0 => ([x, z], *max),
                1 => (*min, [x, z]),
                _ => return None,
            };
            *min = [a[0].min(b[0]), a[1].min(b[1])];
            *max = [a[0].max(b[0]), a[1].max(b[1])];
        }
    }
    Some(moved)
}

/// The flow brush (Phase 52b): what a stroke over the water paints.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FlowBrush {
    /// Metres from the brush's centre to its edge.
    pub radius: f32,
    /// The flow painted along the stroke, m/s.
    pub speed: f32,
    /// How far each dab takes the cells toward it, 0 to 1.
    pub strength: f32,
    /// Wipe the painting back to the spline's flow instead.
    pub erase: bool,
    /// The cell size a body's first painting gives its map, metres.
    pub cell: f32,
}

impl Default for FlowBrush {
    fn default() -> Self {
        Self {
            radius: 4.0,
            speed: 1.5,
            strength: 0.5,
            erase: false,
            cell: 1.0,
        }
    }
}

/// `body` with one dab of `brush` at `(x, z)` in its space, painting the flow `direction`
/// (any length; only its way is used).
pub fn paint_flow(
    body: &WaterBody,
    x: f32,
    z: f32,
    direction: [f32; 2],
    brush: &FlowBrush,
) -> WaterBody {
    let mut painted = body.clone();
    let map = painted
        .flow_map
        .get_or_insert_with(|| FlowMap::new(brush.cell.max(0.1)));
    if brush.erase {
        map.erase(x, z, brush.radius, brush.strength);
    } else {
        let length = (direction[0] * direction[0] + direction[1] * direction[1]).sqrt();
        if length > 1e-6 {
            let flow = [
                direction[0] / length * brush.speed,
                direction[1] / length * brush.speed,
            ];
            map.paint(x, z, brush.radius, flow, brush.strength);
        }
    }
    if map.cells.is_empty() {
        painted.flow_map = None;
    }
    painted
}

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
    match &body.shape {
        Shape::Ocean | Shape::Basin(_) => {}
        Shape::Lake { shore } => {
            let at = |p: [f32; 2]| Vec3::new(p[0], body.level, p[1]);
            for i in 0..shore.len() {
                segment(
                    at(shore[i]),
                    at(shore[(i + 1) % shore.len()]),
                    GizmoShape::WaterOutline,
                );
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
        }
    }
    for h in handles(body) {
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
        // Checked as its file will be read, so a lake of two points is never written.
        let body = &WaterBody::parse(&body.to_ron())?;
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
        let body = &WaterBody::parse(&body.to_ron())?;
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

    /// Where an entity's water body is in the world, and the body.
    fn placed_water(&self, entity: Entity) -> Option<(Vec3, WaterBody)> {
        let (_, body) = self.water_body(entity)?;
        let origin = self
            .world_transform(entity)
            .map_or(Vec3::ZERO, |t| t.translation);
        Some((origin, body))
    }

    /// An entity's water outline handles in the world, in [`handles`]' order.
    pub fn water_handles(&self, entity: Entity) -> Vec<Vec3> {
        self.placed_water(entity)
            .map(|(origin, body)| handles(&body).into_iter().map(|h| origin + h).collect())
            .unwrap_or_default()
    }

    /// Drags handle `index` of an entity's water outline to where `ray` meets the level it
    /// stands at. Every call with the pointer down is one undo step (the drag's merge key),
    /// sealed by [`Editor::end_interaction`].
    pub fn drag_water_handle(
        &mut self,
        entity: Entity,
        index: usize,
        ray: &Ray,
    ) -> Result<(), String> {
        let (origin, body) = self
            .placed_water(entity)
            .ok_or("the entity is not a body of water")?;
        let handle = *handles(&body)
            .get(index)
            .ok_or_else(|| format!("the water has no handle {index}"))?;
        let hit = plane_hit(ray, origin.y + handle.y)
            .ok_or("the pointer does not meet the handle's level")?;
        let moved = move_handle(&body, index, hit.x - origin.x, hit.z - origin.z)
            .ok_or_else(|| format!("the water has no handle {index}"))?;
        if moved == body {
            return Ok(());
        }
        self.set_water(entity, &moved, Some(HANDLE_MERGE.to_owned()))
    }

    /// Where `ray` meets an entity's water at rest (a river's sloping level found in a few
    /// steps), in the world.
    pub fn water_surface_hit(&self, entity: Entity, ray: &Ray) -> Option<Vec3> {
        let (origin, body) = self.placed_water(entity)?;
        let mut level = origin.y + body.level;
        let mut hit = plane_hit(ray, level)?;
        for _ in 0..4 {
            level = origin.y + body.rest_level(hit.x - origin.x, hit.z - origin.z);
            hit = plane_hit(ray, level)?;
        }
        Some(hit)
    }

    /// One dab of the flow brush on an entity's water at the world point `to`, painting the way
    /// from `from` to it. Dabs with the pointer down make one undo step.
    pub fn paint_water_flow(
        &mut self,
        entity: Entity,
        from: Vec3,
        to: Vec3,
        brush: &FlowBrush,
    ) -> Result<(), String> {
        let (origin, body) = self
            .placed_water(entity)
            .ok_or("the entity is not a body of water")?;
        let painted = paint_flow(
            &body,
            to.x - origin.x,
            to.z - origin.z,
            [to.x - from.x, to.z - from.z],
            brush,
        );
        if painted == body {
            return Ok(());
        }
        self.set_water(entity, &painted, Some(FLOW_MERGE.to_owned()))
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

/// Where a ray meets the level `y`, if ahead of it.
fn plane_hit(ray: &Ray, y: f32) -> Option<Vec3> {
    if ray.direction.y.abs() < 1e-6 {
        return None;
    }
    let t = (y - ray.origin.y) / ray.direction.y;
    (t > 0.0).then(|| ray.origin + ray.direction * t)
}
