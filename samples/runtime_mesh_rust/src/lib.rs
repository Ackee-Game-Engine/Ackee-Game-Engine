//! The runtime mesh sample (ABI 1.54) in Rust: a road strip built while the game runs.
//!
//! `RoadBuilder` lays a strip along a quadratic Bézier curve whose middle control point sways,
//! as two submeshes: asphalt with a tiling texture (slot 0) and a painted centre line lifted a
//! centimetre above it (slot 1). It rebuilds the strip every frame with `update_mesh`, keeping
//! one `MeshData` so the lists' memory is reused. Every `lifetime` seconds it destroys the mesh
//! and despawns the road, and a second later makes it again.

use ackee::prelude::*;

/// Builds, rebuilds and removes the road.
#[derive(Component, Debug)]
pub struct RoadBuilder {
    /// The road's length from end to end, in metres.
    #[property]
    length: f32,
    /// The asphalt's width, in metres.
    #[property]
    width: f32,
    /// How far the middle of the curve swings either side, in metres.
    #[property]
    sway: f32,
    /// Seconds the road stands before it is removed and made again.
    #[property]
    lifetime: f32,
    road: Option<Road>,
    materials: Vec<MaterialRef>,
    data: MeshData,
    /// When the road was last made, or removed.
    since: f32,
}

/// The road while it stands: its mesh and the entity wearing it.
#[derive(Debug, Clone, Copy)]
struct Road {
    mesh: MeshHandle,
    entity: Entity,
}

impl Default for RoadBuilder {
    fn default() -> Self {
        Self {
            length: 16.0,
            width: 3.0,
            sway: 3.0,
            lifetime: 8.0,
            road: None,
            materials: Vec::new(),
            data: MeshData::default(),
            since: 0.0,
        }
    }
}

/// How many slices the strip is cut into along its length.
const SLICES: u32 = 64;
/// The centre line's width, in metres.
const LINE: f32 = 0.15;

impl RoadBuilder {
    /// The point `t` (0 to 1) along the curve and the unit direction to its right, on the
    /// ground. The middle control point sways with `elapsed`.
    fn curve(&self, t: f32, elapsed: f32) -> (Vec3, Vec3) {
        let half = self.length / 2.0;
        let p0 = Vec3::new(-half, 0.0, 0.0);
        let p1 = Vec3::new(0.0, 0.0, self.sway * (elapsed * 0.8).sin());
        let p2 = Vec3::new(half, 0.0, 0.0);
        let u = 1.0 - t;
        let point = p0 * (u * u) + p1 * (2.0 * u * t) + p2 * (t * t);
        let tangent = ((p1 - p0) * (2.0 * u) + (p2 - p1) * (2.0 * t)).normalize_or_zero();
        // On the ground, right of forward is forward turned a quarter clockwise seen from above.
        let right = Vec3::new(-tangent.z, 0.0, tangent.x);
        (point, right)
    }

    /// Fills `self.data` with the strip at `elapsed`: a band of `half_width` either side of
    /// the curve at `height`, its UVs in metres (the material tiles them), as one submesh.
    fn band(&mut self, half_width: f32, height: f32, elapsed: f32, slot: u32) {
        let mut along = 0.0;
        let mut last: Option<Vec3> = None;
        let first = self.data.positions.len() as u32;
        for i in 0..=SLICES {
            let t = i as f32 / SLICES as f32;
            let (point, right) = self.curve(t, elapsed);
            if let Some(previous) = last {
                along += (point - previous).length();
            }
            last = Some(point);
            let up = [0.0, 1.0, 0.0];
            let left = point - right * half_width + Vec3::Y * height;
            let rightmost = point + right * half_width + Vec3::Y * height;
            self.data.positions.push(left.to_array());
            self.data.positions.push(rightmost.to_array());
            self.data.normals.extend([up, up]);
            self.data.uvs.push([0.0, along]);
            self.data.uvs.push([2.0 * half_width, along]);
        }
        for i in 0..SLICES {
            let a = first + 2 * i;
            // Counter-clockwise seen from above.
            self.data.push_triangle(a, a + 1, a + 2);
            self.data.push_triangle(a + 1, a + 3, a + 2);
        }
        self.data.end_submesh(slot);
    }

    /// The whole road at `elapsed`: the asphalt, then the line.
    fn build(&mut self, elapsed: f32) {
        self.data.clear();
        self.band(self.width / 2.0, 0.0, elapsed, 0);
        self.band(LINE / 2.0, 0.01, elapsed, 1);
    }

    fn make(&mut self, ctx: &mut Context<'_>) {
        self.build(ctx.elapsed() as f32);
        let Some(mesh) = ctx.create_mesh(&self.data) else {
            ctx.log(LogLevel::Error, "the host refused the road's mesh");
            return;
        };
        let entity = ctx.spawn_mesh(
            mesh,
            &self.materials,
            &Transform::default(),
            MeshFlags::COLLIDER,
        );
        // Moved in the frame it was spawned: the transform takes.
        if let Some(entity) = entity {
            ctx.set_transform_of(entity, &Transform::from_xyz(0.0, 0.02, 0.0));
            self.road = Some(Road { mesh, entity });
        }
    }
}

impl Behaviour for RoadBuilder {
    fn on_begin_play(&mut self, ctx: &mut Context<'_>) {
        if !ctx.has_runtime_meshes() {
            ctx.log(LogLevel::Warn, "this host has no runtime meshes (ABI 1.54)");
            return;
        }
        let asphalt = ctx.create_material(&RuntimeMaterial {
            base_color: Color::rgb(0.32, 0.32, 0.34),
            roughness: 0.9,
            texture: Some("textures/asphalt.png".into()),
            uv_scale: [0.5, 0.5],
            ..Default::default()
        });
        let paint = ctx.create_material(&RuntimeMaterial {
            base_color: Color::rgb(0.95, 0.85, 0.2),
            roughness: 0.5,
            cast_shadows: false,
            ..Default::default()
        });
        self.materials = asphalt.into_iter().chain(paint).collect();
        self.make(ctx);
    }

    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        if self.materials.is_empty() {
            return;
        }
        self.since += dt;
        match self.road {
            Some(road) if self.since >= self.lifetime => {
                ctx.destroy_mesh(road.mesh);
                ctx.despawn(road.entity);
                self.road = None;
                self.since = 0.0;
            }
            Some(road) => {
                self.build(ctx.elapsed() as f32);
                ctx.update_mesh(road.mesh, &self.data);
            }
            None if self.since >= 1.0 => {
                self.make(ctx);
                self.since = 0.0;
            }
            None => {}
        }
    }
}

ackee::module!("runtime_mesh_rust", [RoadBuilder]);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_strip_is_two_submeshes_of_whole_triangles() {
        let mut builder = RoadBuilder::default();
        builder.build(1.0);
        let data = &builder.data;
        let per_band = (SLICES + 1) as usize * 2;
        assert_eq!(data.positions.len(), 2 * per_band);
        assert_eq!(data.normals.len(), data.positions.len());
        assert_eq!(data.uvs.len(), data.positions.len());
        assert_eq!(data.submeshes.len(), 2);
        assert_eq!(data.submeshes[1].material_slot, 1);
        assert_eq!(data.indices.len() % 3, 0);
        assert!(
            data.indices
                .iter()
                .all(|&i| (i as usize) < data.positions.len())
        );
    }

    #[test]
    fn its_triangles_face_up() {
        let mut builder = RoadBuilder::default();
        builder.build(0.3);
        let p = |i: u32| Vec3::from_array(builder.data.positions[i as usize]);
        for tri in builder.data.indices.chunks_exact(3) {
            let normal = (p(tri[1]) - p(tri[0])).cross(p(tri[2]) - p(tri[0]));
            assert!(normal.y > 0.0, "a triangle faces down: {tri:?}");
        }
    }
}
