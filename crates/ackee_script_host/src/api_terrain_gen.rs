//! ABI 1.34 engine functions (Phase 51): the biome under a point, and the points a terrain's
//! runtime scatter layers place (`ackee_terragen::runtime`).

use crate::api::HostState;
use ackee_abi_core::{OptOut, SliceOut, TextOut};
use ackee_ecs::World;

use ackee_script_api::{AckeeScatterPoint, AckeeVec3};

use crate::api_gameplay::abi_vec3;

pub(crate) fn terrain_biome_at(
    _: &mut HostState,
    world: &mut World,
    x: f32,
    z: f32,
    name: TextOut<'_>,
    length: OptOut<'_, usize>,
) -> i32 {
    if !x.is_finite() || !z.is_finite() {
        return -1;
    }
    let Some((index, biome)) = ackee_terragen::runtime::biome_at(world, x, z) else {
        length.set(0);
        return -1;
    };
    length.set(name.put(&biome));
    i32::from(index)
}

pub(crate) fn terrain_scatter_near(
    _: &mut HostState,
    world: &mut World,
    layer: &str,
    center: AckeeVec3,
    radius: f32,
    out: SliceOut<'_, AckeeScatterPoint>,
) -> u32 {
    if !radius.is_finite() || radius <= 0.0 {
        return 0;
    }
    let center = crate::api_gameplay::vec3_of(center);
    let points = ackee_terragen::runtime::scatter_near(world, layer, center, radius);
    out.fill(points.iter().map(|point| AckeeScatterPoint {
        position: abi_vec3(point.position),
        yaw: point.yaw,
        scale: point.scale,
    }));
    u32::try_from(points.len()).unwrap_or(u32::MAX)
}
