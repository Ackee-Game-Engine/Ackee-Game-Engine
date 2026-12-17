//! A gameplay module built the way a module compiled against ABI 1.56 is laid out (the check
//! that modules built before ABI 1.57 load and run unmodified).
//!
//! Like `probe_abi_1_54` and the older probes, it deliberately doesn't use the SDK or
//! `ackee_script_api`: what a 1.56 module knows is frozen here and must never change. It knows
//! the API table as 1.56 laid it out — 4,920 bytes on a 64-bit target, ending with
//! `net_client_steam_id` — and reads only inside that; it describes itself as ABI 1.56 with the 1.3
//! extension pointer left null (so no test table and no data, system or resource tables). A
//! newer host must load it, hand it a table at least that long, and answer the calls where
//! 1.50 to 1.56 put them, `data_handle`, `clock_now`, `safe_area`, `purchase_text`,
//! `scope_view_set`, `web_release` and `net_client_steam_id` among them (ADR 0001, ADR 0011,
//! ADR 0154, ADR 0155).
#![expect(
    unsafe_code,
    reason = "a module written by hand against ABI 1.56, as a module built then would be"
)]

use std::ffi::{c_char, c_void};

/// `AckeeEntity`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct Entity {
    index: u32,
    generation: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Vec3 {
    x: f32,
    y: f32,
    z: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Transform {
    translation: Vec3,
    rotation: [f32; 4],
    scale: Vec3,
}

/// The first entries of the `AckeeApi` table (unchanged since 1.0).
#[repr(C)]
struct ApiPrefix {
    abi_major: u32,
    abi_minor: u32,
    struct_size: u32,
    log: unsafe extern "C" fn(*mut c_void, u32, *const c_char, usize),
    time_elapsed: unsafe extern "C" fn(*mut c_void) -> f64,
    entity_is_alive: unsafe extern "C" fn(*mut c_void, Entity) -> bool,
    spawn: unsafe extern "C" fn(*mut c_void) -> Entity,
    despawn: unsafe extern "C" fn(*mut c_void, Entity) -> i32,
    get_transform: unsafe extern "C" fn(*mut c_void, Entity, *mut Transform) -> i32,
    set_transform: unsafe extern "C" fn(*mut c_void, Entity, *const Transform) -> i32,
}

/// The size of the 1.56 table on a 64-bit target, and where the entries this module calls are:
/// `component_has` (1.25), `audio_bus_volume_get` (1.26), `audio_bus_find` (1.27),
/// `sequence_time` (1.28), `scene_change_progress` (1.29), 1.30's `achievement_unlocked` and
/// `overlay_active`, 1.31's `blackboard_is_set` and `behaviour_running`, 1.32's
/// `vehicle_state`, 1.33's `sky_set`, 1.34's `terrain_scatter_near`, 1.35's `in_water`, 1.36's
/// `season_get`, 1.37's `tag_has`, 1.38's `world_origin_get`, 1.39's `body2d_velocity`, 1.40's
/// `locale_get`, 1.41's `player_count`, 1.42's `net_reconnecting`, 1.43's
/// `soft_body_set_compliance`, 1.44's `post_effect_enable`, 1.45's `synth_playing`, 1.46's
/// `fbik_effector_error`, 1.47's `event_trigger`, 1.48's `crowd_agent_count`, 1.49's
/// `particle_count`, 1.50's `dlc_owned`, 1.52's `data_handle`, 1.53's `clock_now`, 1.54's
/// `safe_area` and `purchase_text`, 1.55's `scope_view_set`, and 1.56's `web_release` and
/// `net_client_steam_id`.
const API_1_56_SIZE: usize = 4920;
/// ABI 1.55's `scope_view_set`, its only entry.
const SCOPE_VIEW_SET: usize = 4848;
/// ABI 1.56's `web_release`, the seventh of its entries: 4,856 bytes of 1.55 and six calls.
const WEB_RELEASE: usize = 4904;
/// ABI 1.56's `net_client_steam_id`, the last of its eight entries.
const NET_CLIENT_STEAM_ID: usize = 4912;
/// ABI 1.54's `safe_area`, the fourth of its entries: 4,712 bytes of 1.53 and three calls.
const SAFE_AREA: usize = 4736;
/// ABI 1.54's `purchase_text`, the last of its seventeen entries.
const PURCHASE_TEXT: usize = 4840;
/// ABI 1.53's `clock_now`, the last of its three entries: 4,688 bytes of 1.52 and two calls.
const CLOCK_NOW: usize = 4704;
/// ABI 1.52's `data_handle`, the fourth of its entries: 4,600 bytes of 1.51 and three calls.
const DATA_HANDLE: usize = 4624;
const COMPONENT_HAS: usize = 1616;
/// ABI 1.26's `audio_bus_volume_get`, the second of its entries.
const AUDIO_BUS_VOLUME_GET: usize = 1656;
/// ABI 1.27's `audio_bus_find`, the first of its entries.
const AUDIO_BUS_FIND: usize = 1696;
/// ABI 1.28's `sequence_time`, the third of its entries.
const SEQUENCE_TIME: usize = 1792;
/// ABI 1.29's `scene_change_progress`, the fifth of its entries.
const SCENE_CHANGE_PROGRESS: usize = 1880;
/// ABI 1.30's `achievement_unlocked`, the second of its entries.
const ACHIEVEMENT_UNLOCKED: usize = 1896;
/// ABI 1.30's `overlay_active`, the seventh of its entries.
const OVERLAY_ACTIVE: usize = 1936;
/// ABI 1.31's `blackboard_is_set`, the fourteenth of its entries.
const BLACKBOARD_IS_SET: usize = 2120;
/// ABI 1.31's `behaviour_running`, the seventeenth of its entries.
const BEHAVIOUR_RUNNING: usize = 2144;
/// ABI 1.32's `vehicle_state`, the second of its entries.
const VEHICLE_STATE: usize = 2224;
/// ABI 1.33's `sky_set`, the first of its entries.
const SKY_SET: usize = 2240;
/// ABI 1.34's `terrain_scatter_near`, the second of its entries.
const TERRAIN_SCATTER_NEAR: usize = 2280;
/// ABI 1.35's `in_water`, the fifth of its entries.
const IN_WATER: usize = 2320;
/// ABI 1.36's `season_get`, the fifth of its entries.
const SEASON_GET: usize = 2360;
/// ABI 1.37's `tag_has`, the third of its entries.
const TAG_HAS: usize = 2384;
/// ABI 1.38's `world_origin_get`, the first of its entries.
const WORLD_ORIGIN_GET: usize = 2536;
/// ABI 1.39's `body2d_velocity`, the first of its entries.
const BODY2D_VELOCITY: usize = 2552;
/// ABI 1.40's `locale_get`, the ninth of its entries.
const LOCALE_GET: usize = 2696;
/// ABI 1.41's `player_count`, the second of its entries.
const PLAYER_COUNT: usize = 2736;
/// ABI 1.42's `net_reconnecting`, the last of its entries.
const NET_RECONNECTING: usize = 2944;
/// ABI 1.43's `soft_body_set_compliance`, the last of its entries.
const SOFT_BODY_SET_COMPLIANCE: usize = 3008;
/// ABI 1.44's `post_effect_enable`, the last of its entries.
const POST_EFFECT_ENABLE: usize = 3072;
/// ABI 1.45's `synth_playing`, the last of its entries.
const SYNTH_PLAYING: usize = 3136;
/// ABI 1.46's `fbik_effector_error`, the last of its entries.
const FBIK_EFFECTOR_ERROR: usize = 3184;
/// ABI 1.47's `event_trigger`, the last of its entries.
const EVENT_TRIGGER: usize = 3216;
/// ABI 1.48's `crowd_agent_count`, the first of its entries.
const CROWD_AGENT_COUNT: usize = 3224;
/// ABI 1.49's `particle_count`, the second to last of its entries.
const PARTICLE_COUNT: usize = 3416;
/// ABI 1.50's `dlc_owned`, the first of its entries.
const DLC_OWNED: usize = 3432;

/// `AckeeStr`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Str {
    ptr: *const c_char,
    len: usize,
}

#[repr(C)]
struct Context {
    api: *const ApiPrefix,
    host: *mut c_void,
    entity: Entity,
}

#[repr(C)]
#[derive(Debug)]
struct FieldInfo {
    name: *const c_char,
    type_: u32,
    offset: u32,
}

#[repr(C)]
#[derive(Debug)]
struct ComponentInfo {
    name: *const c_char,
    size: u64,
    align: u64,
    fields: *const FieldInfo,
    field_count: u32,
    construct: Option<unsafe extern "C" fn(*mut c_void) -> i32>,
    destruct: Option<unsafe extern "C" fn(*mut c_void)>,
    on_begin_play: Option<unsafe extern "C" fn(*mut c_void, *const Context) -> i32>,
    on_tick: Option<unsafe extern "C" fn(*mut c_void, *const Context, f32) -> i32>,
    on_end_play: Option<unsafe extern "C" fn(*mut c_void, *const Context) -> i32>,
}

/// The 1.3+ module description: 1.1's and the `ext` pointer, null here.
#[repr(C)]
#[derive(Debug)]
pub struct ModuleDesc {
    abi_major: u32,
    abi_minor: u32,
    name: *const c_char,
    language: u32,
    language_version: u32,
    toolchain: *const c_char,
    components: *const ComponentInfo,
    component_count: u32,
    ext: *const c_void,
}

const _: () = assert!(size_of::<ModuleDesc>() == 56);

/// The component: counts ticks, climbs one unit a tick, and calls what a 1.56 module can.
#[repr(C)]
struct Keeper {
    ticks: i32,
    height: f32,
    /// The host's minor version, as the table says.
    host_minor: i32,
    /// The table is at least as long as 1.56's.
    table_holds_1_56: bool,
    /// What `component_has` answered for this component on its own entity, from where 1.26
    /// put it.
    has_itself: bool,
    /// And for a type no module has.
    has_nothing: bool,
    /// What the host's 1.26 `audio_bus_volume_get` says of the music bus, where 1.26 put it.
    music_volume: f32,
    /// What the host's 1.27 `audio_bus_find` says the music bus is, where 1.27 put it.
    music_bus: i32,
    /// What the host's 1.28 `sequence_time` says of a sequence that never played, where 1.28
    /// put it.
    no_sequence: f32,
    /// What the host's 1.29 `scene_change_progress` says with no change in progress, where
    /// 1.29 put it.
    no_change: f32,
    /// What the host's 1.30 `achievement_unlocked` says of an achievement no run unlocked,
    /// where 1.30 put it.
    unlocked_nothing: bool,
    /// What the host's 1.30 `overlay_active` says with no store, where 1.30 put it.
    overlay: bool,
    /// What the host's 1.31 `blackboard_is_set` says of a key on an entity with no
    /// blackboard, where 1.31 put it.
    key_set: bool,
    /// What the host's 1.31 `behaviour_running` says of an entity with no tree.
    thinking: bool,
    /// What the host's 1.32 `vehicle_state` says of an entity that is not a vehicle.
    vehicle_found: bool,
    /// Whether the host's 1.33 `sky_set` took a request for no sky.
    sky_taken: bool,
    /// How many ferns the host's 1.34 `terrain_scatter_near` counts where there is no terrain.
    ferns: i32,
    /// What the host's 1.35 `in_water` says of an entity in a world without water.
    wet: bool,
    /// What the host's 1.36 `season_get` says in a world without weather.
    season_found: bool,
    /// What the host's 1.37 `tag_has` says of an entity with no tags.
    tagged: bool,
    /// What the host's 1.38 `world_origin_get` says of a world whose origin never moved.
    floating: bool,
    /// What the host's 1.39 `body2d_velocity` says of an entity without a 2D body.
    moving_2d: bool,
    /// How long the locale the host's 1.40 `locale_get` names is.
    locale_length: i32,
    /// How many local players the host's 1.41 `player_count` says joined: none.
    players: i32,
    /// Whether the host's 1.42 `net_reconnecting` says a session is on its way back: no.
    reconnecting: bool,
    /// Whether the host's 1.43 `soft_body_set_compliance` took the keeper for a soft body: no.
    softened: bool,
    /// Whether the host's 1.44 `post_effect_enable` found a post effect to turn on: no.
    enabled: bool,
    /// Whether the host's 1.45 `synth_playing` says a synth is playing: no.
    playing: bool,
    /// Whether the host's 1.46 `fbik_effector_error` says the keeper's left hand was solved:
    /// no, it is not a humanoid.
    solved: bool,
    /// Whether the host's 1.47 `event_trigger` took an event with no name: no.
    triggered: bool,
    /// How many agents the host's 1.48 `crowd_agent_count` says the keeper has: none, it is not
    /// a walking crowd.
    agents: i32,
    /// How many particles the host's 1.49 `particle_count` says the keeper has alive: none, it
    /// has no emitter.
    particles: i32,
    /// Whether the host's 1.50 `dlc_owned` says DLC 1001 is owned: no, there is no store.
    dlc: bool,
    /// What the host's 1.52 `data_handle` says of a data component nothing has: 0.
    no_data: i32,
    /// Whether it has a handle for `Transform`, the engine's component a query can name.
    transform_handle: bool,
    /// Whether the host's 1.53 `clock_now` answered, and said its clock was simulated: a world
    /// without the engine's frame loop has no clock to read.
    clock_simulated: bool,
    /// Whether the host's 1.54 `safe_area` answered, with no insets: a world that is no phone's.
    safe_area_whole: bool,
    /// What the host's 1.54 `purchase_text` wrote of the product the store last spoke of: no
    /// store has spoken, so nothing.
    purchase_text_length: i32,
    /// Whether the host's 1.55 `scope_view_set` took a lens away: off is off, drawn or not.
    scope_off: bool,
    /// Whether the host's 1.56 `web_release` and `net_client_steam_id` know of no request 7 and
    /// no client 1.
    web_quiet: bool,
}

/// `AckeeInsets`.
#[repr(C)]
struct Insets {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
}

/// `AckeeClock`.
#[repr(C)]
struct Clock {
    unix_seconds: i64,
    utc_offset_seconds: i32,
    flags: u32,
}

unsafe extern "C" fn construct(object: *mut c_void) -> i32 {
    // SAFETY: the host passes memory for a `Keeper`.
    unsafe {
        object.cast::<Keeper>().write(Keeper {
            ticks: 0,
            height: 0.0,
            host_minor: 0,
            table_holds_1_56: false,
            has_itself: false,
            has_nothing: true,
            music_volume: -1.0,
            music_bus: -1,
            no_sequence: 0.0,
            no_change: 0.0,
            unlocked_nothing: true,
            overlay: true,
            key_set: true,
            thinking: true,
            vehicle_found: true,
            sky_taken: false,
            ferns: -1,
            wet: true,
            season_found: true,
            tagged: true,
            floating: true,
            moving_2d: true,
            locale_length: -1,
            players: -1,
            reconnecting: true,
            softened: true,
            enabled: true,
            playing: true,
            solved: true,
            triggered: true,
            agents: -1,
            particles: -1,
            dlc: true,
            no_data: -1,
            transform_handle: false,
            clock_simulated: false,
            safe_area_whole: false,
            purchase_text_length: -1,
            scope_off: false,
            web_quiet: false,
        })
    };
    0
}

unsafe extern "C" fn destruct(_: *mut c_void) {}

unsafe extern "C" fn on_tick(object: *mut c_void, context: *const Context, _: f32) -> i32 {
    // SAFETY: the host passes a live `Keeper` and a valid context, whose table is at least as
    // long as the module's ABI version (checked before reading past the prefix).
    unsafe {
        let this = &mut *object.cast::<Keeper>();
        let context = &*context;
        let api = &*context.api;
        this.ticks += 1;
        this.host_minor = api.abi_minor as i32;
        this.table_holds_1_56 = api.struct_size as usize >= API_1_56_SIZE;
        let mut transform = Transform {
            translation: Vec3 {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: Vec3 {
                x: 1.0,
                y: 1.0,
                z: 1.0,
            },
        };
        (api.get_transform)(context.host, context.entity, &mut transform);
        transform.translation.y += 1.0;
        this.height = transform.translation.y;
        (api.set_transform)(context.host, context.entity, &transform);
        if this.table_holds_1_56 {
            let table = context.api.cast::<u8>();
            type Has = unsafe extern "C" fn(*mut c_void, Entity, Str) -> bool;
            let component_has: Has = table.add(COMPONENT_HAS).cast::<Has>().read();
            let ask = |name: &[u8]| {
                component_has(
                    context.host,
                    context.entity,
                    Str {
                        ptr: name.as_ptr().cast(),
                        len: name.len(),
                    },
                )
            };
            this.has_itself = ask(b"probe_abi_1_56.Keeper");
            this.has_nothing = ask(b"nobody.Nothing");
            type Volume = unsafe extern "C" fn(*mut c_void, u32) -> f32;
            let bus_volume: Volume = table.add(AUDIO_BUS_VOLUME_GET).cast::<Volume>().read();
            this.music_volume = bus_volume(context.host, 3);
            type Find = unsafe extern "C" fn(*mut c_void, *const c_char, usize) -> i32;
            let find_bus: Find = table.add(AUDIO_BUS_FIND).cast::<Find>().read();
            this.music_bus = find_bus(context.host, c"music".as_ptr(), 5);
            type Time = unsafe extern "C" fn(*mut c_void, u32) -> f32;
            let sequence_time: Time = table.add(SEQUENCE_TIME).cast::<Time>().read();
            this.no_sequence = sequence_time(context.host, 0);
            type Progress = unsafe extern "C" fn(*mut c_void) -> f32;
            let progress: Progress = table.add(SCENE_CHANGE_PROGRESS).cast::<Progress>().read();
            this.no_change = progress(context.host);
            type Unlocked = unsafe extern "C" fn(*mut c_void, *const c_char, usize) -> bool;
            let unlocked: Unlocked = table.add(ACHIEVEMENT_UNLOCKED).cast::<Unlocked>().read();
            this.unlocked_nothing = unlocked(context.host, c"nothing".as_ptr(), 7);
            type Overlay = unsafe extern "C" fn(*mut c_void) -> bool;
            let overlay: Overlay = table.add(OVERLAY_ACTIVE).cast::<Overlay>().read();
            this.overlay = overlay(context.host);
            type KeySet = unsafe extern "C" fn(*mut c_void, Entity, *const c_char, usize) -> bool;
            let key_set: KeySet = table.add(BLACKBOARD_IS_SET).cast::<KeySet>().read();
            this.key_set = key_set(context.host, context.entity, c"alarm".as_ptr(), 5);
            type Running = unsafe extern "C" fn(*mut c_void, Entity) -> bool;
            let running: Running = table.add(BEHAVIOUR_RUNNING).cast::<Running>().read();
            this.thinking = running(context.host, context.entity);
            // 1.32's state is six 4-byte words; this module reads none of them, only the answer.
            type State = unsafe extern "C" fn(*mut c_void, Entity, *mut [u32; 6]) -> bool;
            let state: State = table.add(VEHICLE_STATE).cast::<State>().read();
            let mut out = [0u32; 6];
            this.vehicle_found = state(context.host, context.entity, &mut out);
            type SkySet = unsafe extern "C" fn(*mut c_void, *const c_char, usize) -> bool;
            let sky_set: SkySet = table.add(SKY_SET).cast::<SkySet>().read();
            this.sky_taken = sky_set(context.host, std::ptr::null(), 0);
            type Scatter = unsafe extern "C" fn(
                *mut c_void,
                *const c_char,
                usize,
                Vec3,
                f32,
                *mut c_void,
                u32,
            ) -> u32;
            let scatter: Scatter = table.add(TERRAIN_SCATTER_NEAR).cast::<Scatter>().read();
            let centre = Vec3 {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            };
            this.ferns = scatter(
                context.host,
                c"ferns".as_ptr(),
                5,
                centre,
                10.0,
                std::ptr::null_mut(),
                0,
            ) as i32;
            type InWater = unsafe extern "C" fn(*mut c_void, Entity) -> bool;
            let in_water: InWater = table.add(IN_WATER).cast::<InWater>().read();
            this.wet = in_water(context.host, context.entity);
            /// `AckeeSeason`.
            #[repr(C)]
            struct Season {
                season: u32,
                progress: f32,
                warmth: f32,
            }
            type SeasonGet = unsafe extern "C" fn(*mut c_void, *mut Season) -> bool;
            let season_get: SeasonGet = table.add(SEASON_GET).cast::<SeasonGet>().read();
            let mut season = Season {
                season: 0,
                progress: 0.0,
                warmth: 0.0,
            };
            this.season_found = season_get(context.host, &mut season);
            type TagHas = unsafe extern "C" fn(*mut c_void, Entity, *const c_char, usize) -> bool;
            let tag_has: TagHas = table.add(TAG_HAS).cast::<TagHas>().read();
            this.tagged = tag_has(context.host, context.entity, c"Status".as_ptr(), 6);
            #[repr(C)]
            struct Origin {
                x: f64,
                y: f64,
                z: f64,
                epoch: u64,
            }
            type OriginGet = unsafe extern "C" fn(*mut c_void, *mut Origin) -> bool;
            let origin_get: OriginGet = table.add(WORLD_ORIGIN_GET).cast::<OriginGet>().read();
            let mut origin = Origin {
                x: 1.0,
                y: 1.0,
                z: 1.0,
                epoch: 1,
            };
            this.floating = origin_get(context.host, &mut origin) || origin.epoch != 0;
            type Velocity = unsafe extern "C" fn(*mut c_void, Entity, *mut Vec3) -> bool;
            let velocity: Velocity = table.add(BODY2D_VELOCITY).cast::<Velocity>().read();
            let mut out = Vec3 {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            };
            this.moving_2d = velocity(context.host, context.entity, &mut out);
            type Locale = unsafe extern "C" fn(*mut c_void, *mut c_char, usize) -> usize;
            let locale: Locale = table.add(LOCALE_GET).cast::<Locale>().read();
            let mut name = [0 as c_char; 16];
            this.locale_length = locale(context.host, name.as_mut_ptr(), name.len()) as i32;
            type Count = unsafe extern "C" fn(*mut c_void) -> u32;
            let player_count: Count = table.add(PLAYER_COUNT).cast::<Count>().read();
            this.players = player_count(context.host) as i32;
            type Reconnecting = unsafe extern "C" fn(*mut c_void) -> bool;
            let reconnecting: Reconnecting =
                table.add(NET_RECONNECTING).cast::<Reconnecting>().read();
            this.reconnecting = reconnecting(context.host);
            type Compliance = unsafe extern "C" fn(*mut c_void, Entity, f32, f32) -> bool;
            let compliance: Compliance = table
                .add(SOFT_BODY_SET_COMPLIANCE)
                .cast::<Compliance>()
                .read();
            this.softened = compliance(context.host, context.entity, 0.01, 0.0);
            type Enable = unsafe extern "C" fn(*mut c_void, *const c_char, usize, bool) -> bool;
            let enable: Enable = table.add(POST_EFFECT_ENABLE).cast::<Enable>().read();
            let name = b"vignette";
            this.enabled = enable(context.host, name.as_ptr().cast(), name.len(), true);
            type Playing = unsafe extern "C" fn(*mut c_void, u32) -> bool;
            let playing: Playing = table.add(SYNTH_PLAYING).cast::<Playing>().read();
            this.playing = playing(context.host, 1);
            type EffectorError =
                unsafe extern "C" fn(*mut c_void, Entity, *const c_char, usize, *mut f32) -> bool;
            let effector_error: EffectorError = table
                .add(FBIK_EFFECTOR_ERROR)
                .cast::<EffectorError>()
                .read();
            let mut error = 0.0f32;
            let effector = b"left_hand";
            this.solved = effector_error(
                context.host,
                context.entity,
                effector.as_ptr().cast(),
                effector.len(),
                &mut error,
            );
            type Trigger = unsafe extern "C" fn(*mut c_void, Entity, *const c_char, usize) -> bool;
            let trigger: Trigger = table.add(EVENT_TRIGGER).cast::<Trigger>().read();
            this.triggered = trigger(context.host, context.entity, std::ptr::null(), 0);
            type AgentCount = unsafe extern "C" fn(*mut c_void, Entity) -> u32;
            let agent_count: AgentCount = table.add(CROWD_AGENT_COUNT).cast::<AgentCount>().read();
            this.agents = agent_count(context.host, context.entity) as i32;
            type ParticleCount = unsafe extern "C" fn(*mut c_void, Entity) -> u32;
            let particle_count: ParticleCount =
                table.add(PARTICLE_COUNT).cast::<ParticleCount>().read();
            this.particles = particle_count(context.host, context.entity) as i32;
            type DlcOwned = unsafe extern "C" fn(*mut c_void, u32) -> bool;
            let dlc_owned: DlcOwned = table.add(DLC_OWNED).cast::<DlcOwned>().read();
            this.dlc = dlc_owned(context.host, 1001);
            type Handle = unsafe extern "C" fn(*mut c_void, Str) -> u32;
            let data_handle: Handle = table.add(DATA_HANDLE).cast::<Handle>().read();
            let handle = |name: &[u8]| {
                data_handle(
                    context.host,
                    Str {
                        ptr: name.as_ptr().cast(),
                        len: name.len(),
                    },
                )
            };
            this.no_data = handle(b"nobody.Nothing") as i32;
            this.transform_handle = handle(b"Transform") != 0;
            type ClockNow = unsafe extern "C" fn(*mut c_void, *mut Clock) -> bool;
            let clock_now: ClockNow = table.add(CLOCK_NOW).cast::<ClockNow>().read();
            let mut clock = Clock {
                unix_seconds: -1,
                utc_offset_seconds: 0,
                flags: 0,
            };
            // `ACKEE_CLOCK_SIMULATED` is bit 0.
            this.clock_simulated = clock_now(context.host, &mut clock) && clock.flags & 1 != 0;
            // A simulated clock counts on from 2000-01-01, so the seconds were written too.
            let _ = (clock.unix_seconds, clock.utc_offset_seconds);
            type SafeArea = unsafe extern "C" fn(*mut c_void, *mut Insets) -> bool;
            let safe_area: SafeArea = table.add(SAFE_AREA).cast::<SafeArea>().read();
            let mut insets = Insets {
                left: -1.0,
                top: -1.0,
                right: -1.0,
                bottom: -1.0,
            };
            this.safe_area_whole = safe_area(context.host, &mut insets)
                && [insets.left, insets.top, insets.right, insets.bottom] == [0.0; 4];
            type PurchaseText = unsafe extern "C" fn(*mut c_void, u32, *mut c_char, usize) -> usize;
            let purchase_text: PurchaseText =
                table.add(PURCHASE_TEXT).cast::<PurchaseText>().read();
            let mut text = [0 as c_char; 16];
            // `ACKEE_PURCHASE_TEXT_PRODUCT` is 0.
            this.purchase_text_length =
                purchase_text(context.host, 0, text.as_mut_ptr(), text.len()) as i32;
            type ScopeViewSet = unsafe extern "C" fn(*mut c_void, *const c_void) -> bool;
            let scope_view_set: ScopeViewSet =
                table.add(SCOPE_VIEW_SET).cast::<ScopeViewSet>().read();
            this.scope_off = scope_view_set(context.host, std::ptr::null());
            type WebRelease = unsafe extern "C" fn(*mut c_void, u64) -> bool;
            let web_release: WebRelease = table.add(WEB_RELEASE).cast::<WebRelease>().read();
            type SteamId = unsafe extern "C" fn(*mut c_void, u32) -> u64;
            let steam_id: SteamId = table.add(NET_CLIENT_STEAM_ID).cast::<SteamId>().read();
            this.web_quiet = !web_release(context.host, 7) && steam_id(context.host, 1) == 0;
        }
    }
    0
}

struct Tables {
    fields: [FieldInfo; 40],
    components: [ComponentInfo; 1],
    desc: ModuleDesc,
}

// SAFETY: the tables only point at 'static data and at themselves, and are never mutated
// after initialization.
unsafe impl Sync for Tables {}
// SAFETY: as above.
unsafe impl Send for Tables {}

/// # Safety
/// Called by the engine with its API table.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ackee_module_init(_api: *const c_void) -> *const ModuleDesc {
    static TABLES: std::sync::OnceLock<Box<Tables>> = std::sync::OnceLock::new();
    let field = |name: &'static std::ffi::CStr, type_: u32, offset: usize| FieldInfo {
        name: name.as_ptr(),
        type_,
        offset: offset as u32,
    };
    let tables = TABLES.get_or_init(|| {
        let mut tables = Box::new(Tables {
            fields: [
                field(c"ticks", 2, std::mem::offset_of!(Keeper, ticks)),
                field(c"height", 6, std::mem::offset_of!(Keeper, height)),
                field(c"host_minor", 2, std::mem::offset_of!(Keeper, host_minor)),
                field(
                    c"table_holds_1_56",
                    1,
                    std::mem::offset_of!(Keeper, table_holds_1_56),
                ),
                field(c"has_itself", 1, std::mem::offset_of!(Keeper, has_itself)),
                field(c"has_nothing", 1, std::mem::offset_of!(Keeper, has_nothing)),
                field(
                    c"music_volume",
                    6,
                    std::mem::offset_of!(Keeper, music_volume),
                ),
                field(c"music_bus", 2, std::mem::offset_of!(Keeper, music_bus)),
                field(c"no_sequence", 6, std::mem::offset_of!(Keeper, no_sequence)),
                field(c"no_change", 6, std::mem::offset_of!(Keeper, no_change)),
                field(
                    c"unlocked_nothing",
                    1,
                    std::mem::offset_of!(Keeper, unlocked_nothing),
                ),
                field(c"overlay", 1, std::mem::offset_of!(Keeper, overlay)),
                field(c"key_set", 1, std::mem::offset_of!(Keeper, key_set)),
                field(c"thinking", 1, std::mem::offset_of!(Keeper, thinking)),
                field(
                    c"vehicle_found",
                    1,
                    std::mem::offset_of!(Keeper, vehicle_found),
                ),
                field(c"sky_taken", 1, std::mem::offset_of!(Keeper, sky_taken)),
                field(c"ferns", 2, std::mem::offset_of!(Keeper, ferns)),
                field(c"wet", 1, std::mem::offset_of!(Keeper, wet)),
                field(
                    c"season_found",
                    1,
                    std::mem::offset_of!(Keeper, season_found),
                ),
                field(c"tagged", 1, std::mem::offset_of!(Keeper, tagged)),
                field(c"floating", 1, std::mem::offset_of!(Keeper, floating)),
                field(c"moving_2d", 1, std::mem::offset_of!(Keeper, moving_2d)),
                field(
                    c"locale_length",
                    2,
                    std::mem::offset_of!(Keeper, locale_length),
                ),
                field(c"players", 2, std::mem::offset_of!(Keeper, players)),
                field(
                    c"reconnecting",
                    1,
                    std::mem::offset_of!(Keeper, reconnecting),
                ),
                field(c"softened", 1, std::mem::offset_of!(Keeper, softened)),
                field(c"enabled", 1, std::mem::offset_of!(Keeper, enabled)),
                field(c"playing", 1, std::mem::offset_of!(Keeper, playing)),
                field(c"solved", 1, std::mem::offset_of!(Keeper, solved)),
                field(c"triggered", 1, std::mem::offset_of!(Keeper, triggered)),
                field(c"agents", 2, std::mem::offset_of!(Keeper, agents)),
                field(c"particles", 2, std::mem::offset_of!(Keeper, particles)),
                field(c"dlc", 1, std::mem::offset_of!(Keeper, dlc)),
                field(c"no_data", 2, std::mem::offset_of!(Keeper, no_data)),
                field(
                    c"transform_handle",
                    1,
                    std::mem::offset_of!(Keeper, transform_handle),
                ),
                field(
                    c"clock_simulated",
                    1,
                    std::mem::offset_of!(Keeper, clock_simulated),
                ),
                field(
                    c"safe_area_whole",
                    1,
                    std::mem::offset_of!(Keeper, safe_area_whole),
                ),
                field(
                    c"purchase_text_length",
                    2,
                    std::mem::offset_of!(Keeper, purchase_text_length),
                ),
                field(c"scope_off", 1, std::mem::offset_of!(Keeper, scope_off)),
                field(c"web_quiet", 1, std::mem::offset_of!(Keeper, web_quiet)),
            ],
            components: [ComponentInfo {
                name: c"Keeper".as_ptr(),
                size: size_of::<Keeper>() as u64,
                align: align_of::<Keeper>() as u64,
                fields: std::ptr::null(),
                field_count: 40,
                construct: Some(construct),
                destruct: Some(destruct),
                on_begin_play: None,
                on_tick: Some(on_tick),
                on_end_play: None,
            }],
            desc: ModuleDesc {
                abi_major: 1,
                abi_minor: 56,
                name: c"probe_abi_1_56".as_ptr(),
                language: 2, // Rust
                language_version: 2024,
                toolchain: c"rustc 1.100.1 (frozen ABI 1.56 probe)".as_ptr(),
                components: std::ptr::null(),
                component_count: 1,
                ext: std::ptr::null(),
            },
        });
        tables.components[0].fields = tables.fields.as_ptr();
        tables.desc.components = tables.components.as_ptr();
        tables
    });
    &tables.desc
}
