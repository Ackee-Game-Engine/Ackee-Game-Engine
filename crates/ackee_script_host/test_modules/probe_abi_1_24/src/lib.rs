//! A gameplay module built the way a module compiled against ABI 1.24 is laid out.
//!
//! Like `probe_abi_1_23` and the older probes, it deliberately doesn't use the SDK or
//! `ackee_script_api`: what a 1.24 module knows is frozen here and must never change. It knows
//! the API table as 1.24 laid it out — 1,600 bytes on a 64-bit target, ending with Phase 35's
//! foot features and foot state — and reads only inside that; it describes itself as ABI 1.24
//! with the 1.3 extension pointer left null. A newer host must load it, hand it a table at least
//! that long, and answer the 1.24 calls where 1.24 put them (ADR 0001, ADR 0011).
#![expect(
    unsafe_code,
    reason = "a module written by hand against ABI 1.24, as a module built then would be"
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

/// The size of the 1.24 table on a 64-bit target, and where the entries this module calls are:
/// `foot_features_set` and `foot_state`, the two 1.24 added.
const API_1_24_SIZE: usize = 1600;
const FOOT_FEATURES_SET: usize = 1584;
const FOOT_STATE: usize = 1592;

/// `AckeeFootState` as 1.24 laid it out.
#[repr(C)]
#[derive(Clone, Copy)]
struct FootState {
    pinned_at: Vec3,
    toe_roll: f32,
    stride_ratio: f32,
    features: u32,
    locked: bool,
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

/// The component: counts ticks, climbs one unit a tick, and calls what a 1.24 module can.
#[repr(C)]
struct Keeper {
    ticks: i32,
    height: f32,
    /// The host's minor version, as the table says.
    host_minor: i32,
    /// The table is at least as long as 1.24's.
    table_holds_1_24: bool,
    /// Whether `foot_features_set` and `foot_state`, called from where 1.24 put them on an
    /// entity with no rig, answered as they should: with a failure, writing nothing.
    features_refused: bool,
    state_refused: bool,
}

unsafe extern "C" fn construct(object: *mut c_void) -> i32 {
    // SAFETY: the host passes memory for a `Keeper`.
    unsafe {
        object.cast::<Keeper>().write(Keeper {
            ticks: 0,
            height: 0.0,
            host_minor: 0,
            table_holds_1_24: false,
            features_refused: false,
            state_refused: false,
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
        this.table_holds_1_24 = api.struct_size as usize >= API_1_24_SIZE;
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
        if this.table_holds_1_24 {
            let table = context.api.cast::<u8>();
            type FeaturesSet =
                unsafe extern "C" fn(*mut c_void, Entity, *const c_char, usize, u32, bool) -> i32;
            type State = unsafe extern "C" fn(
                *mut c_void,
                Entity,
                *const c_char,
                usize,
                *mut FootState,
            ) -> i32;
            let features_set: FeaturesSet =
                table.add(FOOT_FEATURES_SET).cast::<FeaturesSet>().read();
            let state: State = table.add(FOOT_STATE).cast::<State>().read();
            let leg = b"left_leg";
            // ACKEE_FOOT_LOCK, for every foot.
            let status = features_set(context.host, context.entity, std::ptr::null(), 0, 1, true);
            this.features_refused = status != 0;
            let mut out = FootState {
                pinned_at: Vec3 {
                    x: 7.0,
                    y: 7.0,
                    z: 7.0,
                },
                toe_roll: 7.0,
                stride_ratio: 7.0,
                features: 7,
                locked: true,
            };
            let status = state(
                context.host,
                context.entity,
                leg.as_ptr().cast(),
                leg.len(),
                &mut out,
            );
            this.state_refused = status != 0 && out.features == 7 && out.locked;
        }
    }
    0
}

struct Tables {
    fields: [FieldInfo; 6],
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
                    c"table_holds_1_24",
                    1,
                    std::mem::offset_of!(Keeper, table_holds_1_24),
                ),
                field(
                    c"features_refused",
                    1,
                    std::mem::offset_of!(Keeper, features_refused),
                ),
                field(
                    c"state_refused",
                    1,
                    std::mem::offset_of!(Keeper, state_refused),
                ),
            ],
            components: [ComponentInfo {
                name: c"Keeper".as_ptr(),
                size: size_of::<Keeper>() as u64,
                align: align_of::<Keeper>() as u64,
                fields: std::ptr::null(),
                field_count: 6,
                construct: Some(construct),
                destruct: Some(destruct),
                on_begin_play: None,
                on_tick: Some(on_tick),
                on_end_play: None,
            }],
            desc: ModuleDesc {
                abi_major: 1,
                abi_minor: 24,
                name: c"probe_abi_1_24".as_ptr(),
                language: 2, // Rust
                language_version: 2024,
                toolchain: c"rustc 1.98.1 (frozen ABI 1.24 probe)".as_ptr(),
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
