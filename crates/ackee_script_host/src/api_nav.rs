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

use std::ffi::{c_char, c_void};

use ackee_core::math::Vec3;
use ackee_nav::{NavWorld, POINT_END, POINT_LINK, POINT_START};
use ackee_script_api::*;

use crate::api::{with_host, with_host_parallel_safe};
use crate::api_gameplay::text;

fn vec3(p: *const AckeeVec3) -> Option<Vec3> {
    if p.is_null() {
        return None;
    }
    // SAFETY: the caller passes a readable vector (checked non-null above).
    let v = unsafe { *p };
    let v = Vec3::new(v.x, v.y, v.z);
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
fn query<T>(host: *mut c_void, default: T, f: impl FnOnce(&NavWorld) -> T) -> T {
    with_host_parallel_safe(host, None, |_, world| world.resource::<NavWorld>().map(f))
        .unwrap_or(default)
}

pub(crate) unsafe extern "C" fn nav_agent(
    host: *mut c_void,
    name: *const c_char,
    length: usize,
) -> i32 {
    // SAFETY: the caller passes `length` readable bytes.
    let Some(name) = (unsafe { text(name, length) }) else {
        return -1;
    };
    query(host, -1, |nav| {
        nav.agent_index(name).map_or(-1, |i| i as i32)
    })
}

pub(crate) unsafe extern "C" fn nav_find_path(
    host: *mut c_void,
    agent: i32,
    from: *const AckeeVec3,
    to: *const AckeeVec3,
    out: *mut AckeeNavPoint,
    capacity: u32,
    count: *mut u32,
) -> u32 {
    let (Some(from), Some(to)) = (vec3(from), vec3(to)) else {
        return ACKEE_NAV_PATH_NONE;
    };
    let path = query(host, None, |nav| {
        let agent = agent_of(nav, agent)?;
        nav.find_path(agent, from, to)
    });
    let Some(path) = path else {
        if !count.is_null() {
            // SAFETY: the caller passes a writable count.
            unsafe { *count = 0 };
        }
        return ACKEE_NAV_PATH_NONE;
    };
    if !count.is_null() {
        // SAFETY: as above.
        unsafe { *count = path.points.len() as u32 };
    }
    if !out.is_null() {
        for (i, p) in path.points.iter().take(capacity as usize).enumerate() {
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
            unsafe {
                *out.add(i) = AckeeNavPoint {
                    position: abi(p.pos),
                    flags,
                    link,
                };
            }
        }
    }
    if path.partial {
        ACKEE_NAV_PATH_PARTIAL
    } else {
        ACKEE_NAV_PATH_COMPLETE
    }
}

pub(crate) unsafe extern "C" fn nav_nearest_point(
    host: *mut c_void,
    agent: i32,
    point: *const AckeeVec3,
    extents: *const AckeeVec3,
    out: *mut AckeeVec3,
) -> bool {
    let (Some(point), Some(extents)) = (vec3(point), vec3(extents)) else {
        return false;
    };
    let found = query(host, None, |nav| {
        nav.nearest_point(agent_of(nav, agent)?, point, extents.abs())
    });
    match found {
        Some(p) if !out.is_null() => {
            // SAFETY: the caller passes a writable vector.
            unsafe { *out = abi(p) };
            true
        }
        Some(_) => true,
        None => false,
    }
}

pub(crate) unsafe extern "C" fn nav_random_point(
    host: *mut c_void,
    agent: i32,
    center: *const AckeeVec3,
    radius: f32,
    seed: u64,
    out: *mut AckeeVec3,
) -> bool {
    let Some(center) = vec3(center) else {
        return false;
    };
    if !radius.is_finite() || radius < 0.0 {
        return false;
    }
    let found = query(host, None, |nav| {
        nav.random_point(agent_of(nav, agent)?, center, radius, seed)
    });
    match found {
        Some(p) => {
            if !out.is_null() {
                // SAFETY: the caller passes a writable vector.
                unsafe { *out = abi(p) };
            }
            true
        }
        None => false,
    }
}

pub(crate) unsafe extern "C" fn nav_raycast(
    host: *mut c_void,
    agent: i32,
    from: *const AckeeVec3,
    to: *const AckeeVec3,
    out: *mut AckeeNavHit,
) -> bool {
    let (Some(from), Some(to)) = (vec3(from), vec3(to)) else {
        return false;
    };
    let hit = query(host, None, |nav| {
        nav.raycast(agent_of(nav, agent)?, from, to)
    });
    match hit {
        Some(hit) if hit.hit => {
            if !out.is_null() {
                // SAFETY: the caller passes a writable hit.
                unsafe {
                    *out = AckeeNavHit {
                        point: abi(hit.point),
                        normal: abi(hit.normal),
                        fraction: hit.t,
                    };
                }
            }
            true
        }
        _ => false,
    }
}

pub(crate) unsafe extern "C" fn nav_height(
    host: *mut c_void,
    agent: i32,
    point: *const AckeeVec3,
    out: *mut f32,
) -> bool {
    let Some(point) = vec3(point) else {
        return false;
    };
    match query(host, None, |nav| nav.height(agent_of(nav, agent)?, point)) {
        Some(h) => {
            if !out.is_null() {
                // SAFETY: the caller passes a writable float.
                unsafe { *out = h };
            }
            true
        }
        None => false,
    }
}

pub(crate) unsafe extern "C" fn nav_area(
    host: *mut c_void,
    name: *const c_char,
    length: usize,
) -> i32 {
    // SAFETY: the caller passes `length` readable bytes.
    let Some(name) = (unsafe { text(name, length) }) else {
        return -1;
    };
    query(host, -1, |nav| nav.area_id(name).map_or(-1, i32::from))
}

pub(crate) unsafe extern "C" fn nav_set_area_cost(
    host: *mut c_void,
    agent: i32,
    area: i32,
    cost: f32,
) -> AckeeStatus {
    if cost.is_nan() {
        return ACKEE_ERROR;
    }
    with_host(host, ACKEE_ERROR, |_, world| {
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
    })
}

pub(crate) unsafe extern "C" fn nav_set_link_enabled(
    host: *mut c_void,
    link: AckeeEntity,
    enabled: bool,
) -> AckeeStatus {
    with_host(host, ACKEE_ERROR, |_, world| {
        let id = crate::from_abi_entity(link).to_bits();
        let known = world
            .resource_mut::<NavWorld>()
            .is_some_and(|nav| nav.set_link_enabled(id, enabled));
        if known { ACKEE_OK } else { ACKEE_ERROR }
    })
}

pub(crate) unsafe extern "C" fn nav_rebuild(
    host: *mut c_void,
    min: *const AckeeVec3,
    max: *const AckeeVec3,
) -> AckeeStatus {
    let (Some(min), Some(max)) = (vec3(min), vec3(max)) else {
        return ACKEE_ERROR;
    };
    with_host(host, ACKEE_ERROR, |_, world| {
        match world.resource_mut::<NavWorld>() {
            Some(nav) => {
                nav.request_rebuild(min, max);
                ACKEE_OK
            }
            None => ACKEE_ERROR,
        }
    })
}

pub(crate) unsafe extern "C" fn nav_version(host: *mut c_void) -> u64 {
    query(host, 0, |nav| nav.version)
}

pub(crate) unsafe extern "C" fn nav_path_stale(
    host: *mut c_void,
    agent: i32,
    points: *const AckeeNavPoint,
    count: u32,
    version: u64,
) -> bool {
    if points.is_null() || count == 0 {
        return false;
    }
    // SAFETY: the caller passes `count` readable points.
    let points = unsafe { std::slice::from_raw_parts(points, count as usize) };
    let positions: Vec<Vec3> = points
        .iter()
        .map(|p| Vec3::new(p.position.x, p.position.y, p.position.z))
        .collect();
    query(host, false, |nav| {
        agent_of(nav, agent).is_some_and(|a| nav.path_stale(a, &positions, version))
    })
}
