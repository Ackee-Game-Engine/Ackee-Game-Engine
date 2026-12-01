//! ABI 1.18 engine functions: navigation.
//!
//! The navigation is `ackee_nav::NavWorld`, a world resource the engine inserts for a scene
//! with an `environment.navigation` section; nothing about a query needs the engine, so the
//! host reads it directly, as it reads terrain. Without the resource every call answers as a
//! scene with no navigation: nothing found.
//!
//! Queries go through [`with_host_parallel_safe`]: they read the navigation (its search scratch
//! is behind a lock, and a search's answer does not depend on who searched before). The calls
//! that change it — area costs, links, rebuilds — are refused in a parallel tick.

use crate::api::HostState;
use ackee_abi_core::{OptOut, SliceOut};
use ackee_ecs::World;

use ackee_core::math::Vec3;
use ackee_nav::{NavWorld, POINT_END, POINT_LINK, POINT_START};
use ackee_script_api::*;

/// A module's point, if it is finite.
fn vec3(v: AckeeVec3) -> Option<Vec3> {
    let v = crate::api_gameplay::vec3_of(v);
    v.is_finite().then_some(v)
}

fn abi(v: Vec3) -> AckeeVec3 {
    AckeeVec3 {
        x: v.x,
        y: v.y,
        z: v.z,
    }
}

/// The agent index, if the scene has navigation and such an agent type.
fn agent_of(nav: &NavWorld, agent: i32) -> Option<usize> {
    usize::try_from(agent)
        .ok()
        .filter(|&a| a < nav.data.agents.len())
}

/// Runs a read-only query on the scene's navigation.
fn query<T>(world: &World, default: T, f: impl FnOnce(&NavWorld) -> T) -> T {
    world.resource::<NavWorld>().map_or(default, f)
}

pub(crate) fn nav_agent(_: &mut HostState, world: &mut World, name: &str) -> i32 {
    query(world, -1, |nav| {
        nav.agent_index(name).map_or(-1, |i| i as i32)
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn nav_find_path(
    _: &mut HostState,
    world: &mut World,
    agent: i32,
    from: AckeeVec3,
    to: AckeeVec3,
    out: SliceOut<'_, AckeeNavPoint>,
    count: OptOut<'_, u32>,
) -> u32 {
    let (Some(from), Some(to)) = (vec3(from), vec3(to)) else {
        return ACKEE_NAV_PATH_NONE;
    };
    let path = query(world, None, |nav| {
        let agent = agent_of(nav, agent)?;
        nav.find_path(agent, from, to)
    });
    let Some(path) = path else {
        count.set(0);
        return ACKEE_NAV_PATH_NONE;
    };
    count.set(path.points.len() as u32);
    out.fill(path.points.iter().map(|p| {
        let mut flags = 0;
        if p.flags & POINT_START != 0 {
            flags |= ACKEE_NAV_POINT_START;
        }
        if p.flags & POINT_END != 0 {
            flags |= ACKEE_NAV_POINT_END;
        }
        let mut link = AckeeEntity::default();
        if p.flags & POINT_LINK != 0
            && let Some((kind, id)) = p.link
        {
            flags |= ACKEE_NAV_POINT_LINK | ((kind as u32) << ACKEE_NAV_LINK_KIND_SHIFT);
            if id != 0 {
                link = crate::to_abi_entity(ackee_ecs::Entity::from_bits(id));
            }
        }
        // SAFETY: the caller passes room for `capacity` points.
        AckeeNavPoint {
            position: abi(p.pos),
            flags,
            link,
        }
    }));
    if path.partial {
        ACKEE_NAV_PATH_PARTIAL
    } else {
        ACKEE_NAV_PATH_COMPLETE
    }
}

pub(crate) fn nav_nearest_point(
    _: &mut HostState,
    world: &mut World,
    agent: i32,
    point: AckeeVec3,
    extents: AckeeVec3,
    out: OptOut<'_, AckeeVec3>,
) -> bool {
    let (Some(point), Some(extents)) = (vec3(point), vec3(extents)) else {
        return false;
    };
    let found = query(world, None, |nav| {
        nav.nearest_point(agent_of(nav, agent)?, point, extents.abs())
    });
    match found {
        Some(p) => {
            out.set(abi(p));
            true
        }
        None => false,
    }
}

pub(crate) fn nav_random_point(
    _: &mut HostState,
    world: &mut World,
    agent: i32,
    center: AckeeVec3,
    radius: f32,
    seed: u64,
    out: OptOut<'_, AckeeVec3>,
) -> bool {
    let Some(center) = vec3(center) else {
        return false;
    };
    if !radius.is_finite() || radius < 0.0 {
        return false;
    }
    let found = query(world, None, |nav| {
        nav.random_point(agent_of(nav, agent)?, center, radius, seed)
    });
    match found {
        Some(p) => {
            out.set(abi(p));
            true
        }
        None => false,
    }
}

pub(crate) fn nav_raycast(
    _: &mut HostState,
    world: &mut World,
    agent: i32,
    from: AckeeVec3,
    to: AckeeVec3,
    out: OptOut<'_, AckeeNavHit>,
) -> bool {
    let (Some(from), Some(to)) = (vec3(from), vec3(to)) else {
        return false;
    };
    let hit = query(world, None, |nav| {
        nav.raycast(agent_of(nav, agent)?, from, to)
    });
    match hit {
        Some(hit) if hit.hit => {
            out.set(AckeeNavHit {
                point: abi(hit.point),
                normal: abi(hit.normal),
                fraction: hit.t,
            });
            true
        }
        _ => false,
    }
}

pub(crate) fn nav_height(
    _: &mut HostState,
    world: &mut World,
    agent: i32,
    point: AckeeVec3,
    out: OptOut<'_, f32>,
) -> bool {
    let Some(point) = vec3(point) else {
        return false;
    };
    match query(world, None, |nav| nav.height(agent_of(nav, agent)?, point)) {
        Some(h) => {
            out.set(h);
            true
        }
        None => false,
    }
}

pub(crate) fn nav_area(_: &mut HostState, world: &mut World, name: &str) -> i32 {
    query(world, -1, |nav| nav.area_id(name).map_or(-1, i32::from))
}

pub(crate) fn nav_set_area_cost(
    _: &mut HostState,
    world: &mut World,
    agent: i32,
    area: i32,
    cost: f32,
) -> AckeeStatus {
    if cost.is_nan() {
        return ACKEE_ERROR;
    }
    let Some(nav) = world.resource_mut::<NavWorld>() else {
        return ACKEE_ERROR;
    };
    let (Some(agent), Ok(area)) = (agent_of(nav, agent), u8::try_from(area)) else {
        return ACKEE_ERROR;
    };
    if area as usize >= ackee_nav::MAX_AREAS || area == ackee_nav::AREA_NULL {
        return ACKEE_ERROR;
    }
    let filter = &mut nav.filters[agent];
    if cost < 0.0 {
        filter.excluded_areas |= 1u64 << area;
    } else {
        filter.excluded_areas &= !(1u64 << area);
        filter.area_cost[area as usize] = cost.clamp(0.001, 1.0e6);
    }
    ACKEE_OK
}

pub(crate) fn nav_set_link_enabled(
    _: &mut HostState,
    world: &mut World,
    link: AckeeEntity,
    enabled: bool,
) -> AckeeStatus {
    let id = crate::from_abi_entity(link).to_bits();
    let known = world
        .resource_mut::<NavWorld>()
        .is_some_and(|nav| nav.set_link_enabled(id, enabled));
    if known { ACKEE_OK } else { ACKEE_ERROR }
}

pub(crate) fn nav_link(
    _: &mut HostState,
    world: &mut World,
    link: AckeeEntity,
    out: OptOut<'_, AckeeNavLink>,
) -> bool {
    let id = crate::from_abi_entity(link).to_bits();
    let found = query(world, None, |nav| {
        let (link, joined) = nav.link(id)?;
        let mut flags = 0;
        if link.bidirectional {
            flags |= ACKEE_NAV_LINK_BIDIRECTIONAL;
        }
        if link.enabled {
            flags |= ACKEE_NAV_LINK_ENABLED;
        }
        if joined {
            flags |= ACKEE_NAV_LINK_JOINED;
        }
        Some(AckeeNavLink {
            start: abi(link.start),
            end: abi(link.end),
            kind: link.kind as u32,
            flags,
            radius: link.radius,
            cost: link.cost,
        })
    });
    match found {
        Some(link) => {
            out.set(link);
            true
        }
        None => false,
    }
}

pub(crate) fn nav_rebuild(
    _: &mut HostState,
    world: &mut World,
    min: AckeeVec3,
    max: AckeeVec3,
) -> AckeeStatus {
    let (Some(min), Some(max)) = (vec3(min), vec3(max)) else {
        return ACKEE_ERROR;
    };
    match world.resource_mut::<NavWorld>() {
        Some(nav) => {
            nav.request_rebuild(min, max);
            ACKEE_OK
        }
        None => ACKEE_ERROR,
    }
}

pub(crate) fn nav_version(_: &mut HostState, world: &mut World) -> u64 {
    query(world, 0, |nav| nav.version)
}

pub(crate) fn nav_path_stale(
    _: &mut HostState,
    world: &mut World,
    agent: i32,
    points: &[AckeeNavPoint],
    version: u64,
) -> bool {
    if points.is_empty() {
        return false;
    }
    let positions: Vec<Vec3> = points
        .iter()
        .map(|p| Vec3::new(p.position.x, p.position.y, p.position.z))
        .collect();
    query(world, false, |nav| {
        agent_of(nav, agent).is_some_and(|a| nav.path_stale(a, &positions, version))
    })
}
