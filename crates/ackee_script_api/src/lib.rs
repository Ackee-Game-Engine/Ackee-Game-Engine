//! The stable C ABI between the engine and gameplay modules written in C++ or Rust.
//!
//! Everything here is plain data (`#[repr(C)]`) or `extern "C"` function
//! pointers. The C header `sdk/cpp/include/ackee/ackee_api.h` is generated from
//! this file with cbindgen; `cargo test -p ackee_script_api` fails if it is out
//! of date, and `ACKEE_BLESS=1 cargo test -p ackee_script_api` regenerates it.
//!
//! # Module protocol
//! A module is a shared library exporting one function:
//!
//! ```c
//! const AckeeModuleDesc* ackee_module_init(const AckeeApi* api);
//! ```
//!
//! The host calls it once after loading. The returned description (and every
//! pointer inside it) must stay valid until the module is unloaded. The host
//! allocates each component object (`size`/`align` bytes) and calls
//! `construct` to initialize it in place and `destruct` before freeing it.
//! Callbacks return [`ACKEE_OK`] or [`ACKEE_ERROR`] and must never unwind
//! (no C++ exceptions or Rust panics may cross the boundary).
//!
//! # Versioning
//! A module is compatible when its `abi_major` equals the host's and its
//! `abi_minor` is not newer. New functions are only ever appended to
//! [`AckeeApi`], which bumps the minor version.
//!
//! The structs a module hands to the host ([`AckeeModuleDesc`], [`AckeeComponentInfo`],
//! [`AckeeFieldInfo`]) are frozen as they were in 1.2: modules own those arrays, so
//! their layout can't grow. Since 1.3, `AckeeModuleDesc` ends with an `ext` pointer
//! (read only when the module's `abi_minor` is at least 3) to an [`AckeeModuleExt`]
//! whose tables record their own sizes; new module data is appended there.

#![allow(non_camel_case_types)]

use std::ffi::{c_char, c_void};

/// Major ABI version. Bumped only for breaking changes.
pub const ACKEE_API_VERSION_MAJOR: u32 = 1;
/// Minor ABI version. Bumped when functions are appended to [`AckeeApi`].
pub const ACKEE_API_VERSION_MINOR: u32 = 3;

/// First minor version whose [`AckeeModuleDesc`] has the `ext` field.
pub const ACKEE_MODULE_EXT_MINOR: u32 = 3;

/// Name of the function every module exports.
pub const ACKEE_MODULE_INIT_SYMBOL: &str = "ackee_module_init";

/// Returns the ABI version as `major << 16 | minor`.
pub const fn ackee_api_packed_version() -> u32 {
    (ACKEE_API_VERSION_MAJOR << 16) | ACKEE_API_VERSION_MINOR
}

// ----- Status, languages, log levels -------------------------------------------------------

pub type AckeeStatus = i32;
pub const ACKEE_OK: AckeeStatus = 0;
pub const ACKEE_ERROR: AckeeStatus = 1;

pub const ACKEE_LANGUAGE_CPP: u32 = 1;
pub const ACKEE_LANGUAGE_RUST: u32 = 2;

pub const ACKEE_LOG_TRACE: u32 = 0;
pub const ACKEE_LOG_DEBUG: u32 = 1;
pub const ACKEE_LOG_INFO: u32 = 2;
pub const ACKEE_LOG_WARN: u32 = 3;
pub const ACKEE_LOG_ERROR: u32 = 4;

/// Property types for [`AckeeFieldInfo::type_`]. Values match `ackee_reflect::PropertyType`.
pub const ACKEE_PROPERTY_BOOL: u32 = 1;
pub const ACKEE_PROPERTY_I32: u32 = 2;
pub const ACKEE_PROPERTY_I64: u32 = 3;
pub const ACKEE_PROPERTY_U32: u32 = 4;
pub const ACKEE_PROPERTY_U64: u32 = 5;
pub const ACKEE_PROPERTY_F32: u32 = 6;
pub const ACKEE_PROPERTY_F64: u32 = 7;
pub const ACKEE_PROPERTY_VEC3: u32 = 8;
pub const ACKEE_PROPERTY_QUAT: u32 = 9;

// ----- Keys --------------------------------------------------------------------------------

pub const ACKEE_KEY_UNKNOWN: u32 = 0;
pub const ACKEE_KEY_A: u32 = 1;
pub const ACKEE_KEY_B: u32 = 2;
pub const ACKEE_KEY_C: u32 = 3;
pub const ACKEE_KEY_D: u32 = 4;
pub const ACKEE_KEY_E: u32 = 5;
pub const ACKEE_KEY_F: u32 = 6;
pub const ACKEE_KEY_G: u32 = 7;
pub const ACKEE_KEY_H: u32 = 8;
pub const ACKEE_KEY_I: u32 = 9;
pub const ACKEE_KEY_J: u32 = 10;
pub const ACKEE_KEY_K: u32 = 11;
pub const ACKEE_KEY_L: u32 = 12;
pub const ACKEE_KEY_M: u32 = 13;
pub const ACKEE_KEY_N: u32 = 14;
pub const ACKEE_KEY_O: u32 = 15;
pub const ACKEE_KEY_P: u32 = 16;
pub const ACKEE_KEY_Q: u32 = 17;
pub const ACKEE_KEY_R: u32 = 18;
pub const ACKEE_KEY_S: u32 = 19;
pub const ACKEE_KEY_T: u32 = 20;
pub const ACKEE_KEY_U: u32 = 21;
pub const ACKEE_KEY_V: u32 = 22;
pub const ACKEE_KEY_W: u32 = 23;
pub const ACKEE_KEY_X: u32 = 24;
pub const ACKEE_KEY_Y: u32 = 25;
pub const ACKEE_KEY_Z: u32 = 26;
pub const ACKEE_KEY_DIGIT_0: u32 = 27;
pub const ACKEE_KEY_DIGIT_1: u32 = 28;
pub const ACKEE_KEY_DIGIT_2: u32 = 29;
pub const ACKEE_KEY_DIGIT_3: u32 = 30;
pub const ACKEE_KEY_DIGIT_4: u32 = 31;
pub const ACKEE_KEY_DIGIT_5: u32 = 32;
pub const ACKEE_KEY_DIGIT_6: u32 = 33;
pub const ACKEE_KEY_DIGIT_7: u32 = 34;
pub const ACKEE_KEY_DIGIT_8: u32 = 35;
pub const ACKEE_KEY_DIGIT_9: u32 = 36;
pub const ACKEE_KEY_SPACE: u32 = 37;
pub const ACKEE_KEY_ENTER: u32 = 38;
pub const ACKEE_KEY_ESCAPE: u32 = 39;
pub const ACKEE_KEY_TAB: u32 = 40;
pub const ACKEE_KEY_BACKSPACE: u32 = 41;
pub const ACKEE_KEY_LEFT: u32 = 42;
pub const ACKEE_KEY_RIGHT: u32 = 43;
pub const ACKEE_KEY_UP: u32 = 44;
pub const ACKEE_KEY_DOWN: u32 = 45;
pub const ACKEE_KEY_SHIFT_LEFT: u32 = 46;
pub const ACKEE_KEY_SHIFT_RIGHT: u32 = 47;
pub const ACKEE_KEY_CONTROL_LEFT: u32 = 48;
pub const ACKEE_KEY_CONTROL_RIGHT: u32 = 49;
pub const ACKEE_KEY_ALT_LEFT: u32 = 50;
pub const ACKEE_KEY_ALT_RIGHT: u32 = 51;

pub const ACKEE_MOUSE_LEFT: u32 = 1;
pub const ACKEE_MOUSE_RIGHT: u32 = 2;
pub const ACKEE_MOUSE_MIDDLE: u32 = 3;

pub const ACKEE_ALIGN_LEFT: u32 = 0;
pub const ACKEE_ALIGN_CENTER: u32 = 1;
pub const ACKEE_ALIGN_RIGHT: u32 = 2;

// ----- Plain data --------------------------------------------------------------------------

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct AckeeEntity {
    pub index: u32,
    pub generation: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AckeeVec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AckeeVec2 {
    pub x: f32,
    pub y: f32,
}

/// Linear RGBA.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AckeeColor {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

/// A rectangle in UI units: top-left corner and size.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AckeeRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AckeeQuat {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AckeeTransform {
    pub translation: AckeeVec3,
    pub rotation: AckeeQuat,
    pub scale: AckeeVec3,
}

/// One reflected property of a component type.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeFieldInfo {
    /// NUL-terminated UTF-8 name.
    pub name: *const c_char,
    /// One of the `ACKEE_PROPERTY_*` constants.
    pub type_: u32,
    /// Byte offset from the start of the object.
    pub offset: u32,
}

/// Per-call context handed to component callbacks.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeContext {
    pub api: *const AckeeApi,
    /// Opaque host state; pass it back to every [`AckeeApi`] function.
    pub host: *mut c_void,
    /// The entity that owns the component being called.
    pub entity: AckeeEntity,
}

/// Initializes a host-allocated object in place.
pub type AckeeConstructFn = unsafe extern "C" fn(object: *mut c_void) -> AckeeStatus;
/// Destroys an object in place; the host frees the memory afterwards.
pub type AckeeDestructFn = unsafe extern "C" fn(object: *mut c_void);
pub type AckeeCallbackFn =
    unsafe extern "C" fn(object: *mut c_void, context: *const AckeeContext) -> AckeeStatus;
pub type AckeeTickFn = unsafe extern "C" fn(
    object: *mut c_void,
    context: *const AckeeContext,
    delta_seconds: f32,
) -> AckeeStatus;

/// A component type exported by a module.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeComponentInfo {
    /// NUL-terminated UTF-8 type name, unique within the module (e.g. `"Spinner"`).
    pub name: *const c_char,
    pub size: u64,
    pub align: u64,
    pub fields: *const AckeeFieldInfo,
    pub field_count: u32,
    // Function types are spelled out (not the aliases above) so cbindgen emits
    // nullable function pointers. Signatures must match the aliases.
    /// Required. See [`AckeeConstructFn`].
    pub construct: Option<unsafe extern "C" fn(object: *mut c_void) -> AckeeStatus>,
    /// Required. See [`AckeeDestructFn`].
    pub destruct: Option<unsafe extern "C" fn(object: *mut c_void)>,
    pub on_begin_play: Option<
        unsafe extern "C" fn(object: *mut c_void, context: *const AckeeContext) -> AckeeStatus,
    >,
    pub on_tick: Option<
        unsafe extern "C" fn(
            object: *mut c_void,
            context: *const AckeeContext,
            delta_seconds: f32,
        ) -> AckeeStatus,
    >,
    pub on_end_play: Option<
        unsafe extern "C" fn(object: *mut c_void, context: *const AckeeContext) -> AckeeStatus,
    >,
}

/// What `ackee_module_init` returns.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeModuleDesc {
    pub abi_major: u32,
    pub abi_minor: u32,
    /// NUL-terminated module name; component types are addressed as `module.Type`.
    pub name: *const c_char,
    /// `ACKEE_LANGUAGE_CPP` or `ACKEE_LANGUAGE_RUST`.
    pub language: u32,
    /// C++: the `__cplusplus` value (e.g. 202002). Rust: the edition (e.g. 2024).
    pub language_version: u32,
    /// NUL-terminated compiler description, e.g. `"rustc 1.98.1"` or `"MSVC 19.44"`.
    pub toolchain: *const c_char,
    pub components: *const AckeeComponentInfo,
    pub component_count: u32,

    // ----- ABI 1.3 --------------------------------------------------------------------------
    /// Extension data, or null. Only present (and read) when `abi_minor >= 3`.
    pub ext: *const AckeeModuleExt,
}

/// Module data added after 1.2. Append-only: the host reads only the fields that fit in
/// `struct_size`, and each table entry only up to the table's entry size.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeModuleExt {
    /// `sizeof(AckeeModuleExt)` as built by the module.
    pub struct_size: u32,
    /// `sizeof(AckeeComponentExt)` as built by the module.
    pub component_ext_size: u32,
    /// One entry per component, in the order of [`AckeeModuleDesc::components`], each
    /// `component_ext_size` bytes; or null.
    pub component_ext: *const AckeeComponentExt,
}

/// Component callbacks and data added after 1.2.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeComponentExt {
    /// Called once per fixed simulation step (before physics) with the fixed step length,
    /// for objects that have begun play (`on_begin_play` comes with the first frame
    /// update, so an object added during a frame gets fixed ticks from the next frame).
    pub on_fixed_tick: Option<
        unsafe extern "C" fn(
            object: *mut c_void,
            context: *const AckeeContext,
            step_seconds: f32,
        ) -> AckeeStatus,
    >,
}

/// Engine functions available to modules. Append-only; see the crate docs.
///
/// Every function takes the `host` pointer from [`AckeeContext`]. Only `log` may be
/// called with a null `host` (outside of callbacks).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeApi {
    pub abi_major: u32,
    pub abi_minor: u32,
    /// `sizeof(AckeeApi)` as built by the host.
    pub struct_size: u32,
    /// Writes a UTF-8 message (not necessarily NUL-terminated) to the engine log.
    pub log:
        unsafe extern "C" fn(host: *mut c_void, level: u32, message: *const c_char, length: usize),
    /// Seconds since the game started.
    pub time_elapsed: unsafe extern "C" fn(host: *mut c_void) -> f64,
    pub entity_is_alive: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> bool,
    /// Spawns an empty entity immediately.
    pub spawn: unsafe extern "C" fn(host: *mut c_void) -> AckeeEntity,
    /// Despawns an entity (and its children) at the end of the current script update.
    pub despawn: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> AckeeStatus,
    /// The entity's transform in world space (composed through its parents).
    pub get_transform: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        out: *mut AckeeTransform,
    ) -> AckeeStatus,
    /// Places the entity at a world-space transform (adding a transform if missing); for a
    /// child, its local transform is set to whatever achieves that.
    pub set_transform: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        value: *const AckeeTransform,
    ) -> AckeeStatus,
    /// Is the key (an `ACKEE_KEY_*` constant) held?
    pub key_down: unsafe extern "C" fn(host: *mut c_void, key: u32) -> bool,
    /// Was the key pressed this frame?
    pub key_pressed: unsafe extern "C" fn(host: *mut c_void, key: u32) -> bool,

    // ----- ABI 1.1 --------------------------------------------------------------------------
    // Names and paths are UTF-8, passed as pointer + length (not NUL-terminated).
    /// First entity with this name, or an entity with generation 0 if none.
    pub find_entity:
        unsafe extern "C" fn(host: *mut c_void, name: *const c_char, length: usize) -> AckeeEntity,
    /// Writes up to `capacity` bytes of the entity's name to `out`; returns the full length
    /// (0 if the entity has no name).
    pub entity_name: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        out: *mut c_char,
        capacity: usize,
    ) -> usize,
    /// A named number shared by all gameplay code and saved with the game (0 if unset).
    pub global_get:
        unsafe extern "C" fn(host: *mut c_void, name: *const c_char, length: usize) -> f64,
    pub global_set:
        unsafe extern "C" fn(host: *mut c_void, name: *const c_char, length: usize, value: f64),
    /// Is any binding of the named input action held?
    pub action_down:
        unsafe extern "C" fn(host: *mut c_void, name: *const c_char, length: usize) -> bool,
    /// Was any binding of the named input action pressed this frame?
    pub action_pressed:
        unsafe extern "C" fn(host: *mut c_void, name: *const c_char, length: usize) -> bool,
    /// Value of a named input axis in [-1, 1].
    pub axis_value:
        unsafe extern "C" fn(host: *mut c_void, name: *const c_char, length: usize) -> f32,
    pub velocity_get: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        out: *mut AckeeVec3,
    ) -> AckeeStatus,
    pub velocity_set: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        value: *const AckeeVec3,
    ) -> AckeeStatus,
    pub apply_impulse: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        impulse: *const AckeeVec3,
    ) -> AckeeStatus,
    /// Moves a character-controller entity by `desired` (world units), sliding along
    /// obstacles, climbing steps and pushing dynamic bodies.
    pub move_character: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        desired: *const AckeeVec3,
        delta_seconds: f32,
        out: *mut AckeeCharacterMove,
    ) -> AckeeStatus,
    /// Closest solid hit along a ray (sensors ignored); `exclude` may be a zero entity.
    pub raycast: unsafe extern "C" fn(
        host: *mut c_void,
        origin: *const AckeeVec3,
        direction: *const AckeeVec3,
        max_distance: f32,
        exclude: AckeeEntity,
        out: *mut AckeeRayHit,
    ) -> bool,
    /// Entities overlapping the entity's sensor collider. Writes up to `capacity` entities and
    /// returns the total count.
    pub overlaps: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        out: *mut AckeeEntity,
        capacity: u32,
    ) -> u32,
    /// Plays a sound file, relative to the game's asset directory. `volume` is linear.
    pub play_sound: unsafe extern "C" fn(
        host: *mut c_void,
        path: *const c_char,
        length: usize,
        volume: f32,
    ) -> AckeeStatus,
    /// Short status line shown by the player (window title); replaces the previous one.
    pub set_status_text:
        unsafe extern "C" fn(host: *mut c_void, text: *const c_char, length: usize),
    /// Spawns a prefab (relative to the asset directory) at `transform`. The returned entity
    /// exists immediately; its components are added at the end of the script update.
    pub spawn_prefab: unsafe extern "C" fn(
        host: *mut c_void,
        path: *const c_char,
        length: usize,
        transform: *const AckeeTransform,
    ) -> AckeeEntity,
    /// Saves the game to a named slot at the end of the frame.
    pub request_save:
        unsafe extern "C" fn(host: *mut c_void, slot: *const c_char, length: usize) -> AckeeStatus,
    /// Loads the game from a named slot at the end of the frame (replacing the scene).
    pub request_load:
        unsafe extern "C" fn(host: *mut c_void, slot: *const c_char, length: usize) -> AckeeStatus,

    // ----- ABI 1.2 --------------------------------------------------------------------------
    // UI positions and sizes are in UI units: the screen is 720 units tall, (0, 0) top left.
    /// Mouse cursor position in UI units; false if the cursor is outside the game view.
    pub mouse_position: unsafe extern "C" fn(host: *mut c_void, out: *mut AckeeVec2) -> bool,
    /// Is the mouse button (`ACKEE_MOUSE_*`) held?
    pub mouse_down: unsafe extern "C" fn(host: *mut c_void, button: u32) -> bool,
    /// Was the mouse button pressed this frame?
    pub mouse_pressed: unsafe extern "C" fn(host: *mut c_void, button: u32) -> bool,
    /// A number in [0, 1) from the game's seeded random generator (the same sequence on every
    /// run of a scene).
    pub random: unsafe extern "C" fn(host: *mut c_void) -> f64,
    /// Screen size in UI units (the height is always 720).
    pub ui_screen_size: unsafe extern "C" fn(host: *mut c_void, out: *mut AckeeVec2),
    /// Draws a filled rectangle this frame.
    pub ui_rect:
        unsafe extern "C" fn(host: *mut c_void, rect: *const AckeeRect, color: *const AckeeColor),
    /// Draws a line of text this frame. `(x, y)` is the top of the line at its left, center
    /// or right edge (`ACKEE_ALIGN_*`); `size` is the line height in UI units.
    pub ui_text: unsafe extern "C" fn(
        host: *mut c_void,
        x: f32,
        y: f32,
        size: f32,
        color: *const AckeeColor,
        align: u32,
        text: *const c_char,
        length: usize,
    ),
    /// Draws an image file (relative to the asset directory) this frame.
    pub ui_image: unsafe extern "C" fn(
        host: *mut c_void,
        rect: *const AckeeRect,
        color: *const AckeeColor,
        path: *const c_char,
        length: usize,
    ) -> AckeeStatus,
    /// Emits particles from the entity's particle emitter at the end of the frame.
    pub particles_burst:
        unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity, count: u32) -> AckeeStatus,
    pub particles_set_emitting:
        unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity, emitting: bool) -> AckeeStatus,
    /// Plays a skeletal animation clip by name, cross-fading over `blend_seconds`.
    pub animation_play: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        name: *const c_char,
        length: usize,
        blend_seconds: f32,
        looping: bool,
    ) -> AckeeStatus,
    pub animation_set_speed:
        unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity, speed: f32) -> AckeeStatus,
    /// Seconds into the current clip, or a negative number if the entity has no animator.
    pub animation_time: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> f32,
    /// Plays a named sprite sheet animation.
    pub sprite_play: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        name: *const c_char,
        length: usize,
    ) -> AckeeStatus,
    /// Shows a sprite sheet frame (stopping any sprite animation).
    pub sprite_set_frame:
        unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity, frame: u32) -> AckeeStatus,
    pub sprite_set_color: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        color: *const AckeeColor,
    ) -> AckeeStatus,
    pub sprite_set_flip: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        flip_x: bool,
        flip_y: bool,
    ) -> AckeeStatus,
    /// Starts a named profiler scope; close it with `profile_end` in the same callback.
    pub profile_begin: unsafe extern "C" fn(host: *mut c_void, name: *const c_char, length: usize),
    pub profile_end: unsafe extern "C" fn(host: *mut c_void),

    // ----- ABI 1.3 --------------------------------------------------------------------------
    /// Number of fixed simulation steps so far; inside `on_fixed_tick`, the current step
    /// (starting at 1).
    pub fixed_tick: unsafe extern "C" fn(host: *mut c_void) -> u64,
    /// Length of a fixed simulation step in seconds.
    pub fixed_step_seconds: unsafe extern "C" fn(host: *mut c_void) -> f32,
    /// The entity's transform relative to its parent (the world transform if it has none).
    pub get_local_transform: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        out: *mut AckeeTransform,
    ) -> AckeeStatus,
    /// Sets the entity's transform relative to its parent (adding a transform if missing).
    pub set_local_transform: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        value: *const AckeeTransform,
    ) -> AckeeStatus,
    /// The entity's parent, or an entity with generation 0 if it has none.
    pub get_parent: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> AckeeEntity,
    /// Makes `parent` the entity's parent (appending it to the parent's children), or
    /// detaches it when `parent` has generation 0. With `keep_world_transform` the entity
    /// stays where it is; otherwise it keeps its local transform. Fails on cycles.
    pub set_parent: unsafe extern "C" fn(
        host: *mut c_void,
        entity: AckeeEntity,
        parent: AckeeEntity,
        keep_world_transform: bool,
    ) -> AckeeStatus,
    pub child_count: unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity) -> u32,
    /// The child at `index`, or an entity with generation 0 if out of range.
    pub child_at:
        unsafe extern "C" fn(host: *mut c_void, entity: AckeeEntity, index: u32) -> AckeeEntity,
}

/// Result of [`AckeeApi::move_character`].
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AckeeCharacterMove {
    pub translation: AckeeVec3,
    pub grounded: bool,
}

/// Result of [`AckeeApi::raycast`].
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AckeeRayHit {
    pub entity: AckeeEntity,
    pub distance: f32,
    pub point: AckeeVec3,
    pub normal: AckeeVec3,
}

/// Signature of the exported `ackee_module_init` function.
pub type AckeeModuleInitFn = unsafe extern "C" fn(api: *const AckeeApi) -> *const AckeeModuleDesc;

// Layout guarantees shared with the C++ SDK (`sdk/cpp/tests` checks the same values).
const _: () = {
    assert!(size_of::<AckeeEntity>() == 8);
    assert!(size_of::<AckeeVec3>() == 12);
    assert!(size_of::<AckeeQuat>() == 16);
    assert!(size_of::<AckeeTransform>() == 40);
    assert!(size_of::<AckeeCharacterMove>() == 16);
    assert!(size_of::<AckeeRayHit>() == 36);
    assert!(size_of::<AckeeVec2>() == 8);
    assert!(size_of::<AckeeColor>() == 16);
    assert!(size_of::<AckeeRect>() == 16);
    assert!(std::mem::offset_of!(AckeeTransform, rotation) == 12);
    assert!(std::mem::offset_of!(AckeeTransform, scale) == 28);
};

/// Size of an [`AckeeModuleDesc`] built against ABI 1.0–1.2 (everything before `ext`).
#[cfg(target_pointer_width = "64")]
pub const ACKEE_MODULE_DESC_V1_SIZE: usize = 48;
#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(std::mem::offset_of!(AckeeModuleDesc, ext) == ACKEE_MODULE_DESC_V1_SIZE);
    assert!(size_of::<AckeeModuleDesc>() == 56);
    assert!(size_of::<AckeeModuleExt>() == 16);
    assert!(size_of::<AckeeComponentExt>() == 8);
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_version_round_trips() {
        let v = ackee_api_packed_version();
        assert_eq!(v >> 16, ACKEE_API_VERSION_MAJOR);
        assert_eq!(v & 0xFFFF, ACKEE_API_VERSION_MINOR);
    }

    #[test]
    fn property_constants_match_reflection() {
        // Keep in sync with ackee_reflect::PropertyType (checked there via from_raw).
        assert_eq!(ACKEE_PROPERTY_BOOL, 1);
        assert_eq!(ACKEE_PROPERTY_QUAT, 9);
    }
}
