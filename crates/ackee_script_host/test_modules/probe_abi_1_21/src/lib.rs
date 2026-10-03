//! A gameplay module built the way a module compiled against ABI 1.21 is laid out.
//!
//! Like `probe_abi_1_1`, it deliberately doesn't use the SDK or `ackee_script_api`: what a 1.21
//! module knows is frozen here and must never change. It knows the API table as 1.21 laid it
//! out — 1,448 bytes on a 64-bit target, ending with the consent calls — and reads only inside
//! that; it describes itself as ABI 1.21 with the 1.3 extension pointer left null. A newer host
//! must load it, hand it a table at least that long, and answer the 1.21 calls where 1.21 put
//! them (ADR 0001, ADR 0011).
#![expect(
    unsafe_code,
    reason = "a module written by hand against ABI 1.21, as a module built then would be"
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

/// The size of the 1.21 table on a 64-bit target, and where its last three entries are:
/// `consent_get`, `consent_set` and `crash_reports_pending`.
const API_1_21_SIZE: usize = 1448;
const CONSENT_GET: usize = 1424;
const CRASH_REPORTS_PENDING: usize = 1440;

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

/// The component: counts ticks, climbs one unit a tick, and reads what a 1.21 module can.
#[repr(C)]
struct Keeper {
    ticks: i32,
    height: f32,
    /// The host's minor version, as the table says.
    host_minor: i32,
    /// The table is at least as long as 1.21's.
    table_holds_1_21: bool,
    /// `consent_get(crash reports)` and `crash_reports_pending()`, from where 1.21 put them.
    consent: i32,
    pending: i32,
}

unsafe extern "C" fn construct(object: *mut c_void) -> i32 {
    // SAFETY: the host passes memory for a `Keeper`.
    unsafe {
        object.cast::<Keeper>().write(Keeper {
            ticks: 0,
            height: 0.0,
            host_minor: 0,
            table_holds_1_21: false,
            consent: 7,
            pending: 7,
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
        this.table_holds_1_21 = api.struct_size as usize >= API_1_21_SIZE;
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
        if this.table_holds_1_21 {
            let table = context.api.cast::<u8>();
            let consent_get: unsafe extern "C" fn(*mut c_void, u32) -> i32 = table
                .add(CONSENT_GET)
                .cast::<unsafe extern "C" fn(*mut c_void, u32) -> i32>()
                .read();
            let pending: unsafe extern "C" fn(*mut c_void) -> u32 = table
                .add(CRASH_REPORTS_PENDING)
                .cast::<unsafe extern "C" fn(*mut c_void) -> u32>()
                .read();
            this.consent = consent_get(context.host, 0);
            this.pending = pending(context.host) as i32;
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
                    c"table_holds_1_21",
                    1,
                    std::mem::offset_of!(Keeper, table_holds_1_21),
                ),
                field(c"consent", 2, std::mem::offset_of!(Keeper, consent)),
                field(c"pending", 2, std::mem::offset_of!(Keeper, pending)),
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
                abi_minor: 21,
                name: c"probe_abi_1_21".as_ptr(),
                language: 2, // Rust
                language_version: 2024,
                toolchain: c"rustc 1.96.0 (frozen ABI 1.21 probe)".as_ptr(),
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
