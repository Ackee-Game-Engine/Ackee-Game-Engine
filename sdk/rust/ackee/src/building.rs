//! Building tools for players (ABI 1.64, ADR 0165).
//!
//! - [`Context::place_cast`] says where something would stand if it were put down where the
//!   player points: on a grid, on a snap point or along a surface, and whether it may.
//! - [`Context::curve_sample`] draws a smooth curve through the points they click, for roads,
//!   lanes and fences, and [`Context::surface_brush`] finds places under a brush.
//! - [`Context::gate_set`] makes an entity a gate, a box that notes what passes it and in what
//!   order. Gates have the [`Gate`](crate::Gate) query term and raise `gate.Pass` with a
//!   [`GatePass`](crate::GatePass).
//!
//! Only the gate calls and [`Context::snap_points_set`] change anything; the rest answer, and the
//! game builds. On an older host every call answers `false`, `None` or nothing.

use ackee_script_api::*;

use crate::context::raw_vec3;
use crate::{Context, Entity, LayerMask, RayHit, Transform, Vec3};

fn vec3(v: AckeeVec3) -> Vec3 {
    Vec3::new(v.x, v.y, v.z)
}

/// How something is put down ([`Context::place_cast`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlaceRules {
    /// It stands along the surface, not upright.
    pub align: bool,
    /// What is not seen: the thing being placed.
    pub exclude: Option<Entity>,
    /// What it may stand on.
    pub layers: LayerMask,
    /// How far the player points.
    pub max_distance: f32,
    /// Metres between the grid's lines along each axis, free along one at 0.
    pub grid: Vec3,
    /// Where lines cross.
    pub grid_origin: Vec3,
    /// How it is turned about its up, in radians, rounded to whole `yaw_step`s where that is not 0.
    pub yaw: f32,
    pub yaw_step: f32,
    /// Half the size of the box it takes up, which stands on its origin; not checked at zero.
    pub half_extents: Vec3,
    /// Metres it stands off the surface.
    pub offset: f32,
    /// The steepest surface it takes, in radians; any at 0.
    pub max_slope: f32,
    /// How near a snap point draws it there; none do at 0.
    pub snap_radius: f32,
    /// The kinds of snap point that do.
    pub snap_kinds: u32,
}

impl Default for PlaceRules {
    fn default() -> Self {
        Self {
            align: false,
            exclude: None,
            layers: LayerMask::ALL,
            max_distance: 1000.0,
            grid: Vec3::ZERO,
            grid_origin: Vec3::ZERO,
            yaw: 0.0,
            yaw_step: 0.0,
            half_extents: Vec3::ZERO,
            offset: 0.0,
            max_slope: 0.0,
            snap_radius: 0.0,
            snap_kinds: u32::MAX,
        }
    }
}

/// Where something would stand ([`Context::place_cast`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    pub transform: Transform,
    /// The surface's normal there, and how steep it is in radians.
    pub normal: Vec3,
    pub slope: f32,
    /// What it would stand on.
    pub surface: Entity,
    /// Whose snap point it is on, and which.
    pub snapped: Option<(Entity, u32)>,
    pub on_grid: bool,
    /// A solid collider stands where it would.
    pub blocked: bool,
    pub too_steep: bool,
    /// It is outside [`Context::world_bounds`].
    pub out_of_bounds: bool,
}

impl Placement {
    /// Nothing stands against it.
    pub fn allowed(&self) -> bool {
        !(self.blocked || self.too_steep || self.out_of_bounds)
    }
}

/// A place on an entity that others snap to ([`Context::snap_points_set`]), in its own space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SnapPoint {
    pub position: Vec3,
    /// The way out of the entity there: what snaps to it faces that way.
    pub direction: Vec3,
    /// Bits with the game's own meaning.
    pub kinds: u32,
}

/// What a gate is like ([`Context::gate_set`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GateProfile {
    /// Half the size of its box. Its forward is the entity's, -Z.
    pub half_extents: Vec3,
    /// The gates that belong together, as the game numbers them.
    pub group: u32,
    /// Its place among them; gates of the same place are ways round each other.
    pub order: u32,
    /// Passes count only along its forward.
    pub one_way: bool,
    /// The collision layers of the bodies it notes.
    pub layers: LayerMask,
}

impl Default for GateProfile {
    fn default() -> Self {
        Self {
            half_extents: Vec3::new(5.0, 3.0, 0.5),
            group: 0,
            order: 0,
            one_way: false,
            layers: LayerMask::ALL,
        }
    }
}

/// How far an entity has come through a group of gates ([`Context::gate_progress`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GateProgress {
    /// The order of the gate that comes next.
    pub next: u32,
    /// Gates passed in order, all rounds together.
    pub passed: u32,
    /// Times it came back to the first gate by way of all the others.
    pub rounds: u32,
    /// Gates passed out of order.
    pub out_of_order: u32,
    /// When it began this round and passed its last gate in order, in seconds of fixed steps.
    pub round_started: f64,
    pub last_seconds: f64,
    /// Seconds its last round and its quickest took, once it has made one.
    pub last_round: Option<f32>,
    pub best_round: Option<f32>,
}

/// Half the size and the middle of the upright box between two corners a player clicked, `height`
/// metres high over the lower of them: a volume drawn on the ground.
pub fn volume_between(a: Vec3, b: Vec3, height: f32) -> (Vec3, Vec3) {
    let low = a.min(b);
    let half = Vec3::new((a.x - b.x).abs(), height, (a.z - b.z).abs()) * 0.5;
    (half, low + half)
}

impl Context<'_> {
    /// Whether the host has the ABI 1.64 calls, those of players' content too.
    pub fn has_building(&self) -> bool {
        self.api().abi_minor >= ACKEE_BUILDING_MINOR
    }

    /// Where something would stand if it were put down where a ray meets a surface, and what
    /// stands against it. It puts nothing there. `None` where the ray meets nothing.
    pub fn place_cast(
        &self,
        origin: Vec3,
        direction: Vec3,
        rules: &PlaceRules,
    ) -> Option<Placement> {
        if !self.has_building() {
            return None;
        }
        let raw = AckeePlaceRules {
            struct_size: size_of::<AckeePlaceRules>() as u32,
            flags: if rules.align { ACKEE_PLACE_ALIGN } else { 0 },
            exclude: rules.exclude.map_or(AckeeEntity::default(), |e| e.0),
            layers: rules.layers.0,
            max_distance: rules.max_distance,
            grid: raw_vec3(rules.grid),
            grid_origin: raw_vec3(rules.grid_origin),
            yaw: rules.yaw,
            yaw_step: rules.yaw_step,
            half_extents: raw_vec3(rules.half_extents),
            offset: rules.offset,
            max_slope: rules.max_slope,
            snap_radius: rules.snap_radius,
            snap_kinds: rules.snap_kinds,
        };
        let mut out = AckeePlacement {
            transform: Transform::default().to_raw(),
            normal: raw_vec3(Vec3::ZERO),
            slope: 0.0,
            surface: AckeeEntity::default(),
            snapped: AckeeEntity::default(),
            snap_index: 0,
            flags: 0,
        };
        let (from, way) = (raw_vec3(origin), raw_vec3(direction));
        if !host_call!(self, place_cast, from, way, &raw, &mut out) {
            return None;
        }
        let on = |flag: u32| out.flags & flag != 0;
        Some(Placement {
            transform: Transform::from_raw(&out.transform),
            normal: vec3(out.normal),
            slope: out.slope,
            surface: Entity(out.surface),
            snapped: on(ACKEE_PLACED_ON_POINT).then_some((Entity(out.snapped), out.snap_index)),
            on_grid: on(ACKEE_PLACED_ON_GRID),
            blocked: on(ACKEE_PLACED_BLOCKED),
            too_steep: on(ACKEE_PLACED_TOO_STEEP),
            out_of_bounds: on(ACKEE_PLACED_OUT_OF_BOUNDS),
        })
    }

    /// Gives an entity the points others snap to, in place of those it had; 64 at most.
    pub fn snap_points_set(&mut self, entity: Entity, points: &[SnapPoint]) -> bool {
        let raw: Vec<AckeeSnapPoint> = (points.iter())
            .map(|point| AckeeSnapPoint {
                position: raw_vec3(point.position),
                direction: raw_vec3(point.direction),
                kinds: point.kinds,
            })
            .collect();
        self.has_building()
            && host_call!(
                self,
                snap_points_set,
                entity.0,
                raw.as_ptr(),
                raw.len() as u32
            )
    }

    /// A smooth curve through points, as places `spacing` metres apart along it, its ends included;
    /// a closed one comes back to its first point without saying it again. What `road_build`,
    /// `lane_add` and the rest take. Nothing for fewer than 2 points apart.
    pub fn curve_sample(&self, points: &[Vec3], spacing: f32, closed: bool) -> Vec<Vec3> {
        if !self.has_building() {
            return Vec::new();
        }
        let raw: Vec<AckeeVec3> = points.iter().copied().map(raw_vec3).collect();
        let count = raw.len() as u32;
        let mut out = vec![raw_vec3(Vec3::ZERO); 256];
        // Once more where the first guess at how many there are was short.
        for _ in 0..2 {
            let (at, room) = (out.as_mut_ptr(), out.len() as u32);
            let found = host_call!(
                self,
                curve_sample,
                raw.as_ptr(),
                count,
                spacing,
                closed,
                at,
                room
            );
            let all = found as usize <= out.len();
            out.resize(found as usize, raw_vec3(Vec3::ZERO));
            if all {
                break;
            }
        }
        out.into_iter().map(vec3).collect()
    }

    /// Places under a round brush on any surface, about `spacing` metres apart and spread by
    /// `seed`, each with the surface's entity and normal: where to paint, plant or put things.
    /// 4,096 at most.
    pub fn surface_brush(
        &self,
        center: Vec3,
        normal: Vec3,
        radius: f32,
        spacing: f32,
        seed: u32,
        layers: LayerMask,
    ) -> Vec<RayHit> {
        if !self.has_building() {
            return Vec::new();
        }
        let none = AckeeRayHit {
            entity: AckeeEntity::default(),
            distance: 0.0,
            point: raw_vec3(Vec3::ZERO),
            normal: raw_vec3(Vec3::ZERO),
        };
        let mut out = vec![none; 256];
        let (center, normal) = (raw_vec3(center), raw_vec3(normal));
        for _ in 0..2 {
            let (at, room) = (out.as_mut_ptr(), out.len() as u32);
            let found = host_call!(
                self,
                surface_brush,
                center,
                normal,
                radius,
                spacing,
                seed,
                layers.0,
                at,
                room
            );
            let all = found as usize <= out.len();
            out.resize(found as usize, none);
            if all {
                break;
            }
        }
        (out.into_iter())
            .map(|hit| RayHit {
                entity: Entity(hit.entity),
                distance: hit.distance,
                point: vec3(hit.point),
                normal: vec3(hit.normal),
            })
            .collect()
    }

    /// Makes an entity a gate, or changes the one it is. It notes each moving body that comes into
    /// its box, and raises `gate.Pass` with a [`GatePass`](crate::GatePass).
    pub fn gate_set(&mut self, entity: Entity, profile: &GateProfile) -> bool {
        let desc = AckeeGateDesc {
            struct_size: size_of::<AckeeGateDesc>() as u32,
            half_extents: raw_vec3(profile.half_extents),
            group: profile.group,
            order: profile.order,
            flags: if profile.one_way {
                ACKEE_GATE_ONE_WAY
            } else {
                0
            },
            layers: profile.layers.0,
        };
        self.has_building() && host_call!(self, gate_set, entity.0, &desc)
    }

    /// Has an entity be a gate no more.
    pub fn gate_remove(&mut self, entity: Entity) -> bool {
        self.has_building() && host_call!(self, gate_remove, entity.0)
    }

    /// How far an entity has come through a group of gates. `None` when it has passed none.
    pub fn gate_progress(&self, entity: Entity, group: u32) -> Option<GateProgress> {
        let mut out = AckeeGateProgress {
            next: 0,
            passed: 0,
            rounds: 0,
            out_of_order: 0,
            round_started: 0.0,
            last_seconds: 0.0,
            last_round: 0.0,
            best_round: 0.0,
        };
        let found =
            self.has_building() && host_call!(self, gate_progress, entity.0, group, &mut out);
        let round = |seconds: f32| (out.rounds > 0).then_some(seconds);
        found.then(|| GateProgress {
            next: out.next,
            passed: out.passed,
            rounds: out.rounds,
            out_of_order: out.out_of_order,
            round_started: out.round_started,
            last_seconds: out.last_seconds,
            last_round: round(out.last_round),
            best_round: round(out.best_round),
        })
    }

    /// The entities that have passed gates of a group, the one that has come furthest first and the
    /// earlier first among equals.
    pub fn gate_standings(&self, group: u32) -> Vec<Entity> {
        if !self.has_building() {
            return Vec::new();
        }
        let mut out = vec![AckeeEntity::default(); 64];
        for _ in 0..2 {
            let (at, room) = (out.as_mut_ptr(), out.len() as u32);
            let found = host_call!(self, gate_standings, group, at, room);
            let all = found as usize <= out.len();
            out.resize(found as usize, AckeeEntity::default());
            if all {
                break;
            }
        }
        out.into_iter().map(Entity).collect()
    }

    /// Forgets an entity's passes through a group of gates, or everyone's with none. Whether there
    /// were any.
    pub fn gate_reset(&mut self, entity: Option<Entity>, group: u32) -> bool {
        let entity = entity.map_or(AckeeEntity::default(), |e| e.0);
        self.has_building() && host_call!(self, gate_reset, entity, group)
    }
}
