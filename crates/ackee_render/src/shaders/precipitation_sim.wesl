// The Full tier's precipitation simulation (precipitation.rs): where every drop is this frame,
// what it landed on, and the splashes that came of it.
//
// Two dispatches, in this order and in one pass:
//
// 1. `cs_precipitation`, a thread a drop. It places the drop from the closed form, asks the
//    occlusion map how high the static world is under it and the scene depth whether anything
//    the camera can see is in front of it, and writes the drop out. A drop that crossed the
//    surface this frame counts as a hit and claims a splash slot.
// 2. `cs_splashes`, a thread a slot. The slot's claim names the drop that won it, the hit is
//    worked out again from that drop, and the splash record is written. A slot nobody claimed
//    keeps the splash it had, which is how a splash outlives the frame that made it.
//
// Every write here is order-independent: a claim is an `atomicMax` over drop indices and a
// counter is an `atomicAdd`, both of which land on the same answer whatever order the
// workgroups run in, and the records themselves are written a slot to a thread. That is what
// lets the same tick be drawn twice and come out byte for byte the same.

import package::common::precipitation::{
    PRECIPITATION_HAIL, PRECIPITATION_HAIL_GRAVITY, PRECIPITATION_HAIL_RESTITUTION,
    PrecipitationDrop, PrecipitationField, PrecipitationHit, precipitation_copy,
    precipitation_hail_bounce, precipitation_offset, precipitation_velocity, precipitation_wrap
};
import package::common::depth::unpack_depth;
import package::common::wind_volume::{wind_volume_present, wind_volume_sample};

@group(0) @binding(0) var<uniform> field: PrecipitationField;
@group(0) @binding(1) var<storage, read_write> drops: array<PrecipitationDrop>;
@group(0) @binding(2) var<storage, read_write> claims: array<atomic<u32>>;
@group(0) @binding(3) var<storage, read_write> counters: array<atomic<u32>>;
@group(0) @binding(4) var<storage, read_write> hits: array<PrecipitationHit>;
@group(0) @binding(5) var<storage, read_write> indirect: array<u32>;
// The top-down orthographic depth of the static world around the camera.
@group(0) @binding(6) var occlusion_map: texture_depth_2d;
// The pre-pass depth as a colour, or a single white texel where the frame has no pre-pass.
@group(0) @binding(7) var scene_depth: texture_2d<f32>;
// The wind round the camera (wind_volume.rs, Phase 53d).
@group(0) @binding(8) var wind_volume: texture_3d<f32>;

// How far the wind where a drop is carries it from where the frame's one wind would: the
// difference between the two, over the seconds it has been falling, held to a few metres so a
// drop cannot leave its box for another's. Zero with no volume.
const WIND_CARRY_LIMIT: f32 = 6.0;

// Counter words, in the order `PrecipitationCounters` reads them back.
const COUNTER_HITS: u32 = 0u;
const COUNTER_SPAWNS: u32 = 1u;
const COUNTER_ALIVE: u32 = 2u;

// The height of the topmost static surface under `position`: the terrain, a roof, a bridge
// deck. The one number precipitation collides against outside the camera's view, and the one
// that keeps a drop out from under a roof -- a roof is the topmost surface over the floor
// beneath it, so a drop stops on the roof and never reaches the floor.
//
// Far below the world where the map says nothing was drawn, so a drop over a hole in the
// world falls out of the bottom of the box rather than stopping in mid-air.
fn surface_height(position: vec3<f32>) -> f32 {
    let clip = field.occlusion_view_proj * vec4<f32>(position, 1.0);
    let ndc = clip.xyz / clip.w;
    if any(abs(ndc.xy) > vec2<f32>(1.0)) {
        return -3.0e38;
    }
    let size = field.depth.w;
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    let at = vec2<i32>(clamp(uv * size, vec2<f32>(0.0), vec2<f32>(size - 1.0)));
    // An orthographic projection's depth is linear, and this one looks straight down from
    // `occlusion.y` over `occlusion.x` metres, so a texel is a height without any unprojection.
    return field.occlusion.y - textureLoad(occlusion_map, at, 0) * field.occlusion.x;
}

// Whether `position` is behind what the camera can see: the moving half of the collision, and
// the only half that knows about a character walking through the rain. Nothing without a depth
// pre-pass, and nothing off the edges of the frame.
fn behind_scene_depth(position: vec3<f32>) -> bool {
    if field.depth.x < 0.5 {
        return false;
    }
    let clip = field.view_proj * vec4<f32>(position, 1.0);
    if clip.w <= 0.0 {
        return false;
    }
    let ndc = clip.xyz / clip.w;
    if any(abs(ndc.xy) > vec2<f32>(1.0)) || ndc.z < 0.0 || ndc.z > 1.0 {
        return false;
    }
    let size = field.depth.yz;
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    let at = vec2<i32>(clamp(uv * size, vec2<f32>(0.0), size - vec2<f32>(1.0)));
    let stored = unpack_depth(textureLoad(scene_depth, at, 0));
    // A bias of a ten-thousandth of the depth range: a drop grazing a wall it is level with
    // should fall past it, not stop on it.
    return ndc.z > stored + 1.0e-4;
}

// What one drop is doing this frame: where it is, whether it is still above the world, and
// whether this is the frame it landed on.
struct DropState {
    position: vec3<f32>,
    velocity: vec3<f32>,
    // How far down its fall it is, 0 at the top of the box and 1 at the bottom.
    fall: f32,
    // Above the surface and in front of what the camera can see.
    alive: bool,
    // It wrapped back to the top of the box between the last frame and this one.
    spawned: bool,
    // It crossed into the world between the last frame and this one.
    landed: bool,
    // Where it landed, if it did.
    hit: vec3<f32>,
};

fn drop_state(index: u32) -> DropState {
    let offset = precipitation_offset(field, index, field.drift.xyz, field.drift.w);
    let before = precipitation_offset(field, index, field.previous.xyz, field.previous.w);
    let local = precipitation_wrap(field, offset);
    let local_before = precipitation_wrap(field, before);

    var state: DropState;
    state.position = field.origin.xyz + local;
    state.velocity = precipitation_velocity(field, index, field.drift.w);
    state.fall = 1.0 - local.y / field.extent.y;
    if wind_volume_present(field.wind_volume) {
        // The local wind (Phase 53d): what the field's one wind does not account for, applied
        // for as long as the drop has been falling. Smooth in space, so neighbours stay
        // neighbours; the lattice still decides where every drop is.
        let local_wind = wind_volume_sample(wind_volume, field.wind_volume, state.position).xyz;
        let extra = local_wind - field.wind.xyz;
        let falling = state.fall * field.extent.y / max(field.fall.x - field.wind.y, 0.1);
        var carried = vec3<f32>(extra.x, 0.0, extra.z) * falling;
        let reach = length(carried);
        if reach > WIND_CARRY_LIMIT {
            carried *= WIND_CARRY_LIMIT / reach;
        }
        state.position += carried;
        state.velocity += vec3<f32>(extra.x, 0.0, extra.z);
    }

    // Which fall this is, counted from the field's own clock rather than from the drop's
    // height, so the count survives the wrap and the precision of a long storm.
    let now = field.falls.x - precipitation_copy(offset.y, field.extent.y);
    let then = field.falls.y - precipitation_copy(before.y, field.extent.y);
    state.spawned = now != then;

    let surface = surface_height(state.position);
    let height = state.position.y;
    // Both heights against the surface under where the drop is now: a drop that wrapped
    // sideways this frame is over different ground than it was, and the fall it is in the
    // middle of is the one that matters.
    let height_before = field.origin.y + local_before.y;
    let behind = behind_scene_depth(state.position);
    state.alive = height > surface && !behind;
    // One hit a fall: the frame the drop crossed the surface, or the frame it went behind
    // something the camera can see having been in front of it.
    let crossed = height <= surface && height_before > surface && !state.spawned;
    let struck = behind && !behind_scene_depth(field.origin.xyz + local_before);
    state.landed = crossed || struck;
    state.hit = select(state.position, vec3<f32>(state.position.x, surface, state.position.z), crossed);
    // Hail bounces (Phase 53c): a stone that fell `surface - height` past what it struck is
    // that far into an arc back up off it, until it lands again and lies with the rest.
    if field.counts.z == PRECIPITATION_HAIL && height <= surface && !behind {
        let bounce = precipitation_hail_bounce(surface - height, field.fall.x - field.wind.y);
        if bounce >= 0.0 {
            let speed = max(field.fall.x - field.wind.y, 0.1);
            let t = (surface - height) / speed;
            let up = speed * PRECIPITATION_HAIL_RESTITUTION;
            state.position.y = surface + bounce;
            state.velocity = vec3<f32>(
                state.velocity.x * 0.4,
                up - PRECIPITATION_HAIL_GRAVITY * t,
                state.velocity.z * 0.4,
            );
            state.alive = !behind_scene_depth(state.position);
        }
    }
    return state;
}

@compute @workgroup_size(64)
fn cs_precipitation(@builtin(global_invocation_id) id: vec3<u32>) {
    let index = id.x;
    if index >= field.counts.x {
        return;
    }
    let state = drop_state(index);
    var drop: PrecipitationDrop;
    drop.position_radius = vec4<f32>(state.position, select(0.0, field.fall.y, state.alive));
    drop.velocity_fall = vec4<f32>(state.velocity, state.fall);
    drops[index] = drop;

    if state.alive {
        atomicAdd(&counters[COUNTER_ALIVE], 1u);
    }
    if state.spawned {
        atomicAdd(&counters[COUNTER_SPAWNS], 1u);
    }
    if state.landed {
        atomicAdd(&counters[COUNTER_HITS], 1u);
        // The highest-numbered drop wins the slot. A maximum does not care what order the
        // workgroups claimed it in, which is the whole reason it is a maximum.
        atomicMax(&claims[index % field.counts.w], index + 1u);
    }
}

@compute @workgroup_size(64)
fn cs_splashes(@builtin(global_invocation_id) id: vec3<u32>) {
    let slot = id.x;
    if slot >= field.counts.w {
        return;
    }
    if slot == 0u {
        // Six vertices and a slot an instance. The count is written here rather than by the
        // CPU because the splashes are the GPU's own: a frame in which nothing landed still
        // issues the draw, and every slot in it collapses to a point in the vertex stage.
        indirect[0] = 6u;
        indirect[1] = field.counts.w;
        indirect[2] = 0u;
        indirect[3] = 0u;
    }
    let claim = atomicExchange(&claims[slot], 0u);
    if claim == 0u {
        // Nobody landed here this frame: the splash that was here goes on ageing.
        return;
    }
    let state = drop_state(claim - 1u);
    var hit: PrecipitationHit;
    hit.position_time = vec4<f32>(state.hit, field.origin.w);
    hit.normal_kind = vec4<f32>(0.0, 1.0, 0.0, f32(field.counts.z + 1u));
    hits[slot] = hit;
}
