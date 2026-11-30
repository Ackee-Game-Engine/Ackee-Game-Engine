//! ABI 1.18: navigation — paths for the scene's agent types, with the links they take.
//!
//! A scene with an `environment.navigation` section has a mesh for each agent type it names
//! (a grid for a flying one). Look an agent type up once with [`Context::nav_agent`], then ask
//! it for paths:
//!
//! ```no_run
//! # use ackee::prelude::*;
//! # fn f(ctx: &mut Context<'_>, from: Vec3, to: Vec3) {
//! if let Some(hollow) = ctx.nav_agent("hollow")
//!     && let Some(path) = ctx.nav_path(hollow, from, to)
//! {
//!     for point in &path.points {
//!         if let Some((kind, _entity)) = point.link {
//!             // A ladder, a lift, a drop: the game's to animate.
//!             let _ = kind;
//!         }
//!     }
//! }
//! # }
//! ```
//!
//! Every call answers as a scene without navigation would on a host older than 1.18.

use ackee_script_api::*;
use glam::Vec3;

use crate::{Context, Entity};

/// An agent type of the scene's navigation, looked up by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NavAgent(pub(crate) i32);

impl NavAgent {
    /// Its index among the scene's agent types.
    pub fn index(self) -> u32 {
        self.0 as u32
    }
}

/// What an off-mesh link is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NavLinkKind {
    /// A jump across a gap or onto something.
    Jump,
    /// A drop off a ledge.
    Drop,
    /// A ladder.
    Ladder,
    /// A lift or an elevator.
    Lift,
    /// Climbing a wall or crossing a ceiling.
    Climb,
    /// Anything else.
    Custom,
}

impl NavLinkKind {
    fn from_raw(value: u32) -> Self {
        match value {
            ACKEE_NAV_LINK_JUMP => Self::Jump,
            ACKEE_NAV_LINK_DROP => Self::Drop,
            ACKEE_NAV_LINK_LADDER => Self::Ladder,
            ACKEE_NAV_LINK_LIFT => Self::Lift,
            ACKEE_NAV_LINK_CLIMB => Self::Climb,
            _ => Self::Custom,
        }
    }
}

/// A navigation link as the scene's navigation has it ([`Context::nav_link`], ABI 1.53).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NavLinkInfo {
    /// Where the link starts, in the world: its entity's position when the navigation was
    /// built.
    pub start: Vec3,
    /// Where it ends, in the world: the far end.
    pub end: Vec3,
    pub kind: NavLinkKind,
    /// It can be taken from its end to its start as well.
    pub bidirectional: bool,
    /// It is switched on ([`Context::nav_set_link_enabled`]).
    pub enabled: bool,
    /// Both ends reached the navigation of some agent type, so paths can take it.
    pub joined: bool,
    /// How far from each end the navigation looked for a floor to join it to, in metres.
    pub radius: f32,
    /// What a path pays to take the link, as a multiple of its length.
    pub cost: f32,
}

impl NavLinkInfo {
    /// From the start to the end: a ladder's rise, a jump's reach.
    pub fn span(&self) -> Vec3 {
        self.end - self.start
    }
}

/// One corner of a path.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NavPoint {
    /// Where.
    pub position: Vec3,
    /// A link starts here, and the next point is where it lands: its kind, and the entity whose
    /// `nav_link` it is (`None` for a link the bake generated from a ledge).
    pub link: Option<(NavLinkKind, Option<Entity>)>,
}

/// A path: its corners, whether it stops short of the goal, and the navigation version it was
/// found at (for [`Context::nav_path_stale`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NavPath {
    /// From the start to the end.
    pub points: Vec<NavPoint>,
    /// The goal could not be reached; the path ends as near as it gets.
    pub partial: bool,
    /// [`Context::nav_version`] when it was found.
    pub version: u64,
}

impl NavPath {
    /// The path's length along its corners.
    pub fn length(&self) -> f32 {
        self.points
            .windows(2)
            .map(|w| (w[1].position - w[0].position).length())
            .sum()
    }
}

/// Where a walk along the floor met a wall.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NavHit {
    /// Where it stopped.
    pub point: Vec3,
    /// The wall's normal in the floor's plane, facing back along the walk.
    pub normal: Vec3,
    /// How far along, 0 to 1.
    pub fraction: f32,
}

fn raw(v: Vec3) -> AckeeVec3 {
    AckeeVec3 {
        x: v.x,
        y: v.y,
        z: v.z,
    }
}

fn vec(v: AckeeVec3) -> Vec3 {
    Vec3::new(v.x, v.y, v.z)
}

/// Navigation (ABI 1.18).
impl Context<'_> {
    /// Whether the host is new enough for the calls below.
    fn has_navigation(&self) -> bool {
        self.api().abi_minor >= ACKEE_NAVIGATION_MINOR
    }

    /// The scene's agent type called `name`. `None` without navigation or such a type.
    pub fn nav_agent(&self, name: &str) -> Option<NavAgent> {
        if !self.has_navigation() {
            return None;
        }
        // SAFETY: `name` is valid for its length.
        let index =
            unsafe { (self.api().nav_agent)(self.raw.host, name.as_ptr().cast(), name.len()) };
        (index >= 0).then_some(NavAgent(index))
    }

    /// A path for `agent` from `from` to `to`, each snapped to the mesh nearby. `None` when
    /// there is none at all; a path that cannot reach `to` ends as near as it gets and says it
    /// is [`NavPath::partial`].
    pub fn nav_path(&self, agent: NavAgent, from: Vec3, to: Vec3) -> Option<NavPath> {
        if !self.has_navigation() {
            return None;
        }
        let version = self.nav_version();
        let (from, to) = (raw(from), raw(to));
        let mut buffer = vec![AckeeNavPoint::default(); 32];
        loop {
            let mut count = 0u32;
            // SAFETY: the buffer is writable for its length; the rest are locals.
            let status = unsafe {
                (self.api().nav_find_path)(
                    self.raw.host,
                    agent.0,
                    &from,
                    &to,
                    buffer.as_mut_ptr(),
                    buffer.len() as u32,
                    &mut count,
                )
            };
            if status == ACKEE_NAV_PATH_NONE {
                return None;
            }
            if count as usize > buffer.len() {
                buffer.resize(count as usize, AckeeNavPoint::default());
                continue;
            }
            buffer.truncate(count as usize);
            let points = buffer
                .iter()
                .map(|p| NavPoint {
                    position: vec(p.position),
                    link: (p.flags & ACKEE_NAV_POINT_LINK != 0).then(|| {
                        let kind =
                            NavLinkKind::from_raw((p.flags >> ACKEE_NAV_LINK_KIND_SHIFT) & 0xff);
                        let entity = (p.link != AckeeEntity::default()).then_some(Entity(p.link));
                        (kind, entity)
                    }),
                })
                .collect();
            return Some(NavPath {
                points,
                partial: status == ACKEE_NAV_PATH_PARTIAL,
                version,
            });
        }
    }

    /// The point on `agent`'s mesh nearest `point` within the box of half-size `extents`.
    pub fn nav_nearest(&self, agent: NavAgent, point: Vec3, extents: Vec3) -> Option<Vec3> {
        if !self.has_navigation() {
            return None;
        }
        let mut out = AckeeVec3::default();
        // SAFETY: the pointers are to locals.
        let found = unsafe {
            (self.api().nav_nearest_point)(
                self.raw.host,
                agent.0,
                &raw(point),
                &raw(extents),
                &mut out,
            )
        };
        found.then(|| vec(out))
    }

    /// A random point reachable from `center` within about `radius` of it, from `seed`: the
    /// same seed gives the same point.
    pub fn nav_random_point(
        &self,
        agent: NavAgent,
        center: Vec3,
        radius: f32,
        seed: u64,
    ) -> Option<Vec3> {
        if !self.has_navigation() {
            return None;
        }
        let mut out = AckeeVec3::default();
        // SAFETY: the pointers are to locals.
        let found = unsafe {
            (self.api().nav_random_point)(
                self.raw.host,
                agent.0,
                &raw(center),
                radius,
                seed,
                &mut out,
            )
        };
        found.then(|| vec(out))
    }

    /// Walks the floor from `from` towards `to`: the wall it meets first, or `None` when the
    /// way is clear (or there is no navigation).
    pub fn nav_raycast(&self, agent: NavAgent, from: Vec3, to: Vec3) -> Option<NavHit> {
        if !self.has_navigation() {
            return None;
        }
        let mut out = AckeeNavHit::default();
        // SAFETY: the pointers are to locals.
        let hit = unsafe {
            (self.api().nav_raycast)(self.raw.host, agent.0, &raw(from), &raw(to), &mut out)
        };
        hit.then(|| NavHit {
            point: vec(out.point),
            normal: vec(out.normal),
            fraction: out.fraction,
        })
    }

    /// The height of `agent`'s floor under `point`, nearest its own height.
    pub fn nav_height(&self, agent: NavAgent, point: Vec3) -> Option<f32> {
        if !self.has_navigation() {
            return None;
        }
        let mut out = 0.0f32;
        // SAFETY: the pointers are to locals.
        let found =
            unsafe { (self.api().nav_height)(self.raw.host, agent.0, &raw(point), &mut out) };
        found.then_some(out)
    }

    /// The id of the area called `name` (`walkable`, `water`, ...).
    pub fn nav_area(&self, name: &str) -> Option<u8> {
        if !self.has_navigation() {
            return None;
        }
        // SAFETY: `name` is valid for its length.
        let id = unsafe { (self.api().nav_area)(self.raw.host, name.as_ptr().cast(), name.len()) };
        u8::try_from(id).ok()
    }

    /// Sets what a metre of `area` costs `agent`; `None` keeps it out of the area altogether.
    pub fn nav_set_area_cost(&mut self, agent: NavAgent, area: u8, cost: Option<f32>) -> bool {
        if !self.has_navigation() {
            return false;
        }
        // SAFETY: plain values.
        let status = unsafe {
            (self.api().nav_set_area_cost)(
                self.raw.host,
                agent.0,
                i32::from(area),
                cost.unwrap_or(-1.0),
            )
        };
        status == ACKEE_OK
    }

    /// Switches the link on `link`'s `nav_link` section on or off (a lift whose car has left).
    pub fn nav_set_link_enabled(&mut self, link: Entity, enabled: bool) -> bool {
        if !self.has_navigation() {
            return false;
        }
        // SAFETY: plain values.
        unsafe { (self.api().nav_set_link_enabled)(self.raw.host, link.0, enabled) == ACKEE_OK }
    }

    /// Whether the engine hands back a link's ends (ABI 1.53).
    pub fn has_nav_link_ends(&self) -> bool {
        self.api().abi_minor >= ACKEE_NAV_LINK_ENDS_MINOR
    }

    /// The navigation link of the entity `link` (the one with the scene's `nav_link` section):
    /// where it starts and ends, its kind and whether it is switched on. The ends are the
    /// link's own, as the navigation was last built with them; a path through the link hands
    /// back the points on the floor nearest them.
    ///
    /// `None` where the scene has no navigation or its navigation has no such link (an entity
    /// without a `nav_link`, a link no walking agent may use), and on an engine older than
    /// 1.53.
    pub fn nav_link(&self, link: Entity) -> Option<NavLinkInfo> {
        if !self.has_nav_link_ends() {
            return None;
        }
        let mut raw = AckeeNavLink::default();
        // SAFETY: `raw` is a valid place for the engine to write one link.
        unsafe { (self.api().nav_link)(self.raw.host, link.0, &mut raw) }.then(|| NavLinkInfo {
            start: vec(raw.start),
            end: vec(raw.end),
            kind: NavLinkKind::from_raw(raw.kind),
            bidirectional: raw.flags & ACKEE_NAV_LINK_BIDIRECTIONAL != 0,
            enabled: raw.flags & ACKEE_NAV_LINK_ENABLED != 0,
            joined: raw.flags & ACKEE_NAV_LINK_JOINED != 0,
            radius: raw.radius,
            cost: raw.cost,
        })
    }

    /// Asks for the navigation in the box to be rebuilt from the scene as it is now (a gate
    /// despawned). Served after this frame's despawns, before the next frame.
    pub fn nav_rebuild(&mut self, min: Vec3, max: Vec3) -> bool {
        if !self.has_navigation() {
            return false;
        }
        // SAFETY: the pointers are to locals.
        unsafe { (self.api().nav_rebuild)(self.raw.host, &raw(min), &raw(max)) == ACKEE_OK }
    }

    /// The navigation's version: it goes up with every rebuild served.
    pub fn nav_version(&self) -> u64 {
        if !self.has_navigation() {
            return 0;
        }
        // SAFETY: plain call.
        unsafe { (self.api().nav_version)(self.raw.host) }
    }

    /// Whether `agent`'s navigation under `path` was rebuilt since it was found.
    pub fn nav_path_stale(&self, agent: NavAgent, path: &NavPath) -> bool {
        if !self.has_navigation() || path.points.is_empty() {
            return false;
        }
        let points: Vec<AckeeNavPoint> = path
            .points
            .iter()
            .map(|p| AckeeNavPoint {
                position: raw(p.position),
                ..AckeeNavPoint::default()
            })
            .collect();
        // SAFETY: `points` is readable for its length.
        unsafe {
            (self.api().nav_path_stale)(
                self.raw.host,
                agent.0,
                points.as_ptr(),
                points.len() as u32,
                path.version,
            )
        }
    }
}
