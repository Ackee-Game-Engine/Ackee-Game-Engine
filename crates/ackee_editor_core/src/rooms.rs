//! Rooms and portals in the editor ([ADR 0064](../../../docs/adr/0064-rooms-and-portals.md)):
//! how the renderer will join the scene's rooms and portals, what a view from a point would
//! reach, and fitting a room to a group of entities -- which is how a level already divided
//! into groups for the visibility switch (ADR 0062) becomes rooms.

use ackee_engine::core::math::{Mat4, Vec3};
use ackee_engine::ecs::Entity;
use ackee_engine::render::rooms::{OUTSIDE, Region, RoomGraph, RoomView};
use ackee_engine::scene::format::RoomDesc;

use crate::editor::Editor;
use crate::picking::Aabb;

/// A room as the renderer places it.
#[derive(Debug, Clone, PartialEq)]
pub struct RoomInfo {
    pub entity: Entity,
    pub center: Vec3,
    /// Half-extents along its own axes, in world metres.
    pub half: Vec3,
}

/// A portal as the renderer joins it: the rooms either side, `None` for the outside.
#[derive(Debug, Clone, PartialEq)]
pub struct PortalInfo {
    pub entity: Entity,
    pub center: Vec3,
    pub open: bool,
    /// The room its front (+Z) looks into, and the one behind it.
    pub front: Option<Entity>,
    pub back: Option<Entity>,
}

/// The scene's rooms and portals, and the portals that join nothing: with no room within a
/// metre of either side, or the same room on both.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RoomLayout {
    pub rooms: Vec<RoomInfo>,
    pub portals: Vec<PortalInfo>,
    pub unjoined: Vec<Entity>,
}

/// What a view reaches: the room the eye is in (`None` outside), the rooms, and the portals
/// the walk went through.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RoomSight {
    pub camera_room: Option<Entity>,
    pub reached: Vec<Entity>,
    pub outside: bool,
    pub crossed: Vec<Entity>,
}

impl Editor {
    /// The rooms and portals of the scene as it stands, joined as the renderer joins them.
    pub fn room_layout(&self) -> RoomLayout {
        let Some(graph) = RoomGraph::from_world(self.world()) else {
            return RoomLayout::default();
        };
        let room_of = |region: Region| match region {
            OUTSIDE => None,
            room => graph.rooms[room].entity,
        };
        let portals: Vec<PortalInfo> = graph
            .portals
            .iter()
            .filter_map(|link| {
                Some(PortalInfo {
                    entity: link.quad.entity?,
                    center: link.center,
                    open: link.quad.open,
                    front: room_of(link.front),
                    back: room_of(link.back),
                })
            })
            .collect();
        let unjoined = self
            .world()
            .query_ref::<(Entity, &ackee_engine::render::Portal)>()
            .map(|(entity, _)| entity)
            .filter(|entity| !portals.iter().any(|p| p.entity == *entity))
            .collect();
        RoomLayout {
            rooms: graph
                .rooms
                .iter()
                .filter_map(|room| {
                    Some(RoomInfo {
                        entity: room.entity?,
                        center: room.center,
                        half: room.half,
                    })
                })
                .collect(),
            portals,
            unjoined,
        }
    }

    /// The rooms a perspective view from `eye` towards `target` reaches, `fov_y` radians high
    /// and `aspect` wide over high: what the renderer would draw from there.
    pub fn rooms_seen_from(&self, eye: Vec3, target: Vec3, fov_y: f32, aspect: f32) -> RoomSight {
        let Some(graph) = RoomGraph::from_world(self.world()) else {
            return RoomSight::default();
        };
        let forward = (target - eye).normalize_or(Vec3::NEG_Z);
        let up = if forward.y.abs() > 0.99 {
            Vec3::Z
        } else {
            Vec3::Y
        };
        let view = ackee_engine::scene::Transform::from_translation(eye)
            .looking_to(forward, up)
            .matrix()
            .inverse();
        let proj = ackee_engine::core::math::camera::rh::proj::directx::perspective(
            fov_y.clamp(0.1, 3.0),
            aspect.max(0.1),
            0.1,
            1000.0,
        );
        let visit = graph.visit(&RoomView {
            eye,
            view_proj: proj * view,
        });
        RoomSight {
            camera_room: match visit.camera {
                OUTSIDE => None,
                room => graph.rooms[room].entity,
            },
            reached: visit.reached_rooms(&graph),
            outside: visit.outside,
            crossed: graph
                .portals
                .iter()
                .zip(&visit.portals)
                .filter(|(_, crossed)| **crossed)
                .filter_map(|(link, _)| link.quad.entity)
                .collect(),
        }
    }

    /// Makes an entity's room the box around everything under it, pulled in by `inset`
    /// metres on every side (a group that holds its room's walls is fitted to their inner
    /// faces by their thickness). The box is in the entity's frame, with the offset that
    /// centres it. One undo step. Returns the room written.
    pub fn fit_room_to_children(&mut self, entity: Entity, inset: f32) -> Result<RoomDesc, String> {
        self.require_editing()?;
        let transform = self
            .world_transform(entity)
            .ok_or("the entity is not in the scene")?;
        let mut shapes = Vec::new();
        let mut stack = self.children_of(entity);
        while let Some(e) = stack.pop() {
            shapes.extend(self.shapes(e));
            stack.extend(self.children_of(e));
        }
        let to_local = transform.matrix().inverse();
        let local = Aabb::from_points(shapes.iter().flat_map(|(bounds, matrix): &(Aabb, Mat4)| {
            bounds
                .corners()
                .map(|corner| to_local.transform_point3(matrix.transform_point3(corner)))
        }))
        .ok_or("the entity has nothing under it to fit a room to")?;
        let half = ((local.max - local.min) * 0.5
            - Vec3::splat(inset.max(0.0)) / transform.scale.abs().max(Vec3::splat(1e-6)))
        .max(Vec3::splat(0.05));
        let room = RoomDesc {
            half_extents: half.to_array(),
            offset: local.center().to_array(),
        };
        self.modify(entity, "Fit Room", None, |desc| desc.room = Some(room))?;
        Ok(room)
    }
}
