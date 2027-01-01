//! The engine side of [`AckeeApi`]: functions modules call back into.

use ackee_abi_core::Out;
use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};

use ackee_core::Time;
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::{Entity, World};
use ackee_platform::{Input, KeyCode};
use ackee_scene::Transform;
use ackee_script_api::*;

use crate::{ScriptEvent, ScriptHost};
use crate::{from_abi_entity, to_abi_entity};

pub(crate) use crate::abi_table::HOST_API;

/// What a callback asked of the host that waits until it returns (ABI 1.25).
#[derive(Debug, Clone)]
pub(crate) enum HostRequest {
    Bind(crate::EventBinding),
    Unbind(crate::EventBinding),
    Add(Entity, String),
    Remove(Entity, String),
}

/// What one worker of a parallel tick queued.
pub(crate) struct WorkerQueues {
    pub(crate) despawns: Vec<Entity>,
    pub(crate) events: Vec<ScriptEvent>,
    pub(crate) refused: Vec<String>,
    pub(crate) commands: Vec<crate::module_commands::ModuleCommands>,
}

/// State behind the opaque `host` pointer during script callbacks.
pub(crate) struct HostState {
    /// Valid only while a callback runs (set by [`HostState::call_object`]).
    world: *mut World,
    elapsed: f64,
    despawns: Vec<Entity>,
    /// The host running the callbacks, for type lookups. Only read while callbacks run.
    pub(crate) script_host: *const ScriptHost,
    /// Objects whose callback or function is running; they can't be called or have their
    /// fields accessed through the engine meanwhile.
    pub(crate) active_objects: Vec<*mut u8>,
    /// The entities those objects belong to, innermost last.
    active_entities: Vec<Entity>,
    /// Events emitted during the callbacks, delivered afterwards.
    pub(crate) events: Vec<ScriptEvent>,
    /// Bindings and components added or removed during the callbacks, applied afterwards.
    pub(crate) requests: Vec<HostRequest>,
    /// Text read from engine components, kept alive until the callbacks finish.
    pub(crate) engine_text: Vec<String>,
    /// Set while this state belongs to a worker running a chunk of a parallel type's ticks.
    ///
    /// The engine API is then **refused by default**: only the calls explicitly marked
    /// parallel-safe go through, and everything else returns its default and is recorded in
    /// `refused`. Refusing by default is the only safe way round: a call nobody has audited
    /// could reach another entity's component, and a data race is a worse outcome than a
    /// feature that does not work in a parallel tick.
    pub(crate) parallel: bool,
    /// Type names whose callback reached for something the parallel subset does not allow.
    /// The host logs each one once, after the chunks are merged.
    pub(crate) refused: Vec<String>,
    /// The type whose callback is running, for that message.
    pub(crate) current_type: Option<String>,
    /// Where `ui_*` draws go (ABI 1.40): the calling entity and the world canvas it chose;
    /// the screen for any other caller.
    pub(crate) ui_target: Option<(Entity, Entity)>,
    /// The ABI minor the running callback's module was built against
    /// (`AckeeModuleDesc::abi_minor`); the host's own for graphs and the engine's own calls.
    /// A call whose answers changed keeps the old ones for an older module.
    pub(crate) caller_minor: u32,
    /// The module system whose `run` is calling (ABI 1.52), or null: what `system_query_next`
    /// and its siblings walk. Valid only while that call runs.
    pub(crate) system: *mut crate::systems::SystemRun<'static>,
    /// The running system's label, for messages.
    pub(crate) system_label: Option<String>,
    /// What `command_spawn` to `command_despawn` queued (ABI 1.52), in order.
    pub(crate) module_commands: crate::module_commands::ModuleCommands,
    /// Other workers' queues, merged in chunk order, each applied after this state's own.
    pub(crate) merged_commands: Vec<crate::module_commands::ModuleCommands>,
}

impl HostState {
    /// Whether `entity` is to be despawned at the end of the run.
    #[cfg(test)]
    pub(crate) fn is_despawning(&self, entity: Entity) -> bool {
        self.despawns.contains(&entity)
    }

    pub(crate) fn new(host: &ScriptHost) -> Self {
        Self {
            world: std::ptr::null_mut(),
            elapsed: host.elapsed,
            despawns: Vec::new(),
            script_host: host,
            active_objects: Vec::new(),
            active_entities: Vec::new(),
            events: Vec::new(),
            requests: Vec::new(),
            engine_text: Vec::new(),
            parallel: false,
            refused: Vec::new(),
            current_type: None,
            ui_target: None,
            caller_minor: ACKEE_API_VERSION_MINOR,
            system: std::ptr::null_mut(),
            system_label: None,
            module_commands: Default::default(),
            merged_commands: Vec::new(),
        }
    }

    /// Points the state at a world for calls made outside `call_object` (a main-thread
    /// system's), or at none.
    pub(crate) fn set_world(&mut self, world: *mut World) {
        self.world = world;
    }

    /// The running system's walk, inside a system's `run`.
    pub(crate) fn system_run(&mut self) -> Option<&mut crate::systems::SystemRun<'static>> {
        // SAFETY: set only for the duration of a `run` call, to a walk that outlives it.
        unsafe { self.system.as_mut() }
    }

    /// What a system's run queued, its despawns among them, as one queue.
    pub(crate) fn take_system_commands(&mut self) -> crate::module_commands::ModuleCommands {
        let mut queue = std::mem::take(&mut self.module_commands);
        for entity in std::mem::take(&mut self.despawns) {
            queue.push(crate::module_commands::ModuleCommand::Despawn(
                to_abi_entity(entity),
            ));
        }
        queue
    }

    /// Every module command queue this state holds, its own first, then the merged ones in the
    /// order they were merged.
    pub(crate) fn take_module_commands(&mut self) -> Vec<crate::module_commands::ModuleCommands> {
        let mut out = vec![std::mem::take(&mut self.module_commands)];
        out.append(&mut self.merged_commands);
        out.retain(|q| !q.is_empty());
        out
    }

    /// A state for one worker running a chunk of a parallel type's entities.
    ///
    /// # Safety
    /// `world` must stay valid for the chunk, and every other worker's callbacks must touch
    /// only their own entities — which is what the parallel subset enforces.
    pub(crate) unsafe fn for_chunk(host: &ScriptHost, world: *mut World, type_name: &str) -> Self {
        let mut state = Self::new(host);
        state.world = world;
        state.parallel = true;
        state.current_type = Some(type_name.to_owned());
        state
    }

    /// Records that a callback reached outside the parallel subset.
    pub(crate) fn refuse(&mut self) {
        if let Some(name) = &self.current_type
            && !self.refused.contains(name)
        {
            self.refused.push(name.clone());
        }
    }

    /// Runs a module callback on `object` with a context for `entity`, as the host's own (a
    /// graph's, or an object whose module is not known here).
    pub(crate) fn call_object(
        &mut self,
        world: &mut World,
        entity: Entity,
        object: *mut u8,
        callback: impl FnOnce(*const AckeeContext) -> AckeeStatus,
    ) -> AckeeStatus {
        self.call_object_for(world, entity, object, ACKEE_API_VERSION_MINOR, callback)
    }

    /// [`HostState::call_object`] for an object of a module built against ABI minor `minor`.
    pub(crate) fn call_object_for(
        &mut self,
        world: &mut World,
        entity: Entity,
        object: *mut u8,
        minor: u32,
        callback: impl FnOnce(*const AckeeContext) -> AckeeStatus,
    ) -> AckeeStatus {
        let outer_minor = std::mem::replace(&mut self.caller_minor, minor);
        let previous = std::mem::replace(&mut self.world, world);
        self.active_objects.push(object);
        self.active_entities.push(entity);
        let context = AckeeContext {
            api: &HOST_API,
            host: (self as *mut Self).cast::<c_void>(),
            entity: to_abi_entity(entity),
        };
        let status = callback(&context);
        self.active_objects.pop();
        self.active_entities.pop();
        self.world = previous;
        self.caller_minor = outer_minor;
        status
    }

    /// [`HostState::call_object`] for a worker whose world pointer is already set.
    pub(crate) fn call_object_raw(
        &mut self,
        entity: Entity,
        object: *mut u8,
        callback: impl FnOnce(*const AckeeContext) -> AckeeStatus,
    ) -> AckeeStatus {
        self.active_objects.push(object);
        self.active_entities.push(entity);
        let context = AckeeContext {
            api: &HOST_API,
            host: (self as *mut Self).cast::<c_void>(),
            entity: to_abi_entity(entity),
        };
        let status = callback(&context);
        self.active_objects.pop();
        self.active_entities.pop();
        status
    }

    /// What this worker queued, for the caller to merge.
    pub(crate) fn into_queues(mut self) -> WorkerQueues {
        WorkerQueues {
            despawns: std::mem::take(&mut self.despawns),
            events: std::mem::take(&mut self.events),
            refused: std::mem::take(&mut self.refused),
            commands: self.take_module_commands(),
        }
    }

    /// Merges one worker's queues, keeping the order the chunks were produced in.
    pub(crate) fn merge_from_chunk(&mut self, queues: WorkerQueues) {
        let WorkerQueues {
            despawns,
            events,
            refused,
            commands,
        } = queues;
        self.merged_commands.extend(commands);
        for entity in despawns {
            if !self.despawns.contains(&entity) {
                self.despawns.push(entity);
            }
        }
        self.events.extend(events);
        for name in refused {
            if !self.refused.contains(&name) {
                self.refused.push(name);
            }
        }
    }

    /// The host running the callbacks, for the engine APIs it holds.
    pub(crate) fn script_host(&self) -> Option<&ScriptHost> {
        // SAFETY: the host outlives the callbacks it runs: it sets this pointer before calling
        // a module and the state does not outlive the call.
        unsafe { self.script_host.as_ref() }
    }

    /// The entity whose callback is running.
    pub(crate) fn current_entity(&self) -> Option<Entity> {
        self.active_entities.last().copied()
    }

    /// Whether one of the entity's callbacks is running: its component is the module's to use
    /// until it returns, and nobody else's to read.
    pub(crate) fn is_running(&self, entity: Entity) -> bool {
        self.active_entities.contains(&entity)
    }

    pub(crate) fn take_refusals(&mut self) -> Vec<String> {
        std::mem::take(&mut self.refused)
    }

    pub(crate) fn take_despawns(&mut self) -> Vec<Entity> {
        std::mem::take(&mut self.despawns)
    }
}

/// Runs `f` with the host state and world, catching panics (which must not unwind into C).
///
/// **Refused inside a parallel tick.** Most of the engine API can reach any entity, and a
/// parallel tick may only touch its own, so anything that has not been audited and marked
/// [`with_host_parallel_safe`] returns its default there. See [`HostState::parallel`].
pub(crate) fn with_host<T>(
    host: *mut c_void,
    default: T,
    f: impl FnOnce(&mut HostState, &mut World) -> T,
) -> T {
    with_host_inner(host, default, false, f)
}

/// [`with_host`] for a call that is safe inside a parallel tick: it reads shared state, or it
/// touches only the callback's own entity, or it queues a request in this worker's own state.
pub(crate) fn with_host_parallel_safe<T>(
    host: *mut c_void,
    default: T,
    f: impl FnOnce(&mut HostState, &mut World) -> T,
) -> T {
    with_host_inner(host, default, true, f)
}

/// [`with_host_parallel_safe`] for a call that names an entity: allowed in a parallel tick
/// only when that entity is the one whose callback is running.
pub(crate) fn with_host_own_entity<T: Clone>(
    host: *mut c_void,
    entity: Entity,
    default: T,
    f: impl FnOnce(&mut HostState, &mut World) -> T,
) -> T {
    let fallback = default.clone();
    with_host_inner(host, default, true, move |state, world| {
        if state.parallel && state.current_entity() != Some(entity) {
            state.refuse();
            return fallback;
        }
        f(state, world)
    })
}

fn with_host_inner<T>(
    host: *mut c_void,
    default: T,
    parallel_safe: bool,
    f: impl FnOnce(&mut HostState, &mut World) -> T,
) -> T {
    if host.is_null() {
        return default;
    }
    catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: modules only receive `host` pointers from `HostState::call`, which keeps
        // the state and its world pointer valid for the duration of the callback.
        let state = unsafe { &mut *host.cast::<HostState>() };
        if state.world.is_null() {
            return None;
        }
        if state.parallel && !parallel_safe {
            state.refuse();
            return None;
        }
        // SAFETY: as above. In a parallel tick the callbacks that reach here touch only their
        // own entity or read shared state, so the workers' worlds do not overlap.
        let world = unsafe { &mut *state.world };
        Some(f(state, world))
    }))
    .ok()
    .flatten()
    .unwrap_or(default)
}

pub(crate) fn log(level: u32, message: std::borrow::Cow<'_, str>) {
    match level {
        ACKEE_LOG_TRACE => ackee_core::log::trace!(target: "script", "{message}"),
        ACKEE_LOG_DEBUG => ackee_core::log::debug!(target: "script", "{message}"),
        ACKEE_LOG_INFO => ackee_core::log::info!(target: "script", "{message}"),
        ACKEE_LOG_WARN => ackee_core::log::warn!(target: "script", "{message}"),
        _ => ackee_core::log::error!(target: "script", "{message}"),
    }
}

pub(crate) fn time_elapsed(state: &mut HostState, world: &mut World) -> f64 {
    world
        .resource::<Time>()
        .map_or(state.elapsed, |t| f64::from(t.elapsed_secs()))
}

pub(crate) fn entity_is_alive(_: &mut HostState, world: &mut World, entity: AckeeEntity) -> bool {
    world.is_alive(from_abi_entity(entity))
}

pub(crate) fn spawn(_: &mut HostState, world: &mut World) -> AckeeEntity {
    to_abi_entity(world.spawn())
}

pub(crate) fn despawn(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
) -> AckeeStatus {
    // The despawn is queued in this worker's own state and merged in entity order afterwards.
    let entity = from_abi_entity(entity);
    if !world.is_alive(entity) {
        return ACKEE_ERROR;
    }
    if !state.despawns.contains(&entity) {
        state.despawns.push(entity);
    }
    ACKEE_OK
}

pub(crate) fn get_transform(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    out: Out<'_, AckeeTransform>,
) -> AckeeStatus {
    let entity = from_abi_entity(entity);
    // Composing a world transform walks the parents, and another worker may be writing one of
    // them. A parallel tick may read its own transform only when it is a root.
    if state.parallel && world.has::<ackee_scene::Parent>(entity) {
        state.refuse();
        return ACKEE_ERROR;
    }
    match ackee_scene::hierarchy::world_transform(world, entity) {
        Some(t) => {
            out.write(to_abi_transform(&t));
            ACKEE_OK
        }
        None => ACKEE_ERROR,
    }
}

pub(crate) fn set_transform(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    value: AckeeTransform,
) -> AckeeStatus {
    let entity = from_abi_entity(entity);
    let transform = from_abi_transform(&value);
    // In a parallel tick: only its own transform, only if it is a root (a parented write goes
    // up the hierarchy) and only if there is one already (adding a component moves the entity
    // between archetypes, which no worker may do).
    if state.parallel
        && (world.has::<ackee_scene::Parent>(entity) || !world.has::<Transform>(entity))
    {
        state.refuse();
        return ACKEE_ERROR;
    }
    if world.has::<ackee_scene::Parent>(entity) {
        ackee_scene::hierarchy::set_world_transform(world, entity, transform);
        return ACKEE_OK;
    }
    if let Some(existing) = world.get_mut::<Transform>(entity) {
        *existing = transform;
        return ACKEE_OK;
    }
    match world.insert(entity, transform) {
        Ok(()) => ACKEE_OK,
        Err(_) => ACKEE_ERROR,
    }
}

pub(crate) fn key_down(_: &mut HostState, world: &mut World, key: u32) -> bool {
    key_code(key).is_some_and(|k| {
        world
            .resource::<Input>()
            .is_some_and(|input| input.key_down(k))
    })
}

pub(crate) fn key_pressed(_: &mut HostState, world: &mut World, key: u32) -> bool {
    key_code(key).is_some_and(|k| {
        world
            .resource::<Input>()
            .is_some_and(|input| input.key_pressed(k))
    })
}

pub(crate) fn to_abi_transform(t: &Transform) -> AckeeTransform {
    AckeeTransform {
        translation: AckeeVec3 {
            x: t.translation.x,
            y: t.translation.y,
            z: t.translation.z,
        },
        rotation: AckeeQuat {
            x: t.rotation.x,
            y: t.rotation.y,
            z: t.rotation.z,
            w: t.rotation.w,
        },
        scale: AckeeVec3 {
            x: t.scale.x,
            y: t.scale.y,
            z: t.scale.z,
        },
    }
}

pub(crate) fn from_abi_transform(t: &AckeeTransform) -> Transform {
    Transform {
        translation: Vec3::new(t.translation.x, t.translation.y, t.translation.z),
        rotation: Quat::from_xyzw(t.rotation.x, t.rotation.y, t.rotation.z, t.rotation.w),
        scale: Vec3::new(t.scale.x, t.scale.y, t.scale.z),
    }
}

/// The ABI's code for a key (ABI 1.49's bindings): `ACKEE_KEY_UNKNOWN` for one it has none for.
pub(crate) fn abi_key(key: KeyCode) -> u32 {
    (ACKEE_KEY_A..=ACKEE_KEY_DELETE)
        .find(|&code| key_code(code) == Some(key))
        .unwrap_or(ACKEE_KEY_UNKNOWN)
}

pub(crate) fn key_code(key: u32) -> Option<KeyCode> {
    use KeyCode::*;
    const LETTERS: [KeyCode; 26] = [
        KeyA, KeyB, KeyC, KeyD, KeyE, KeyF, KeyG, KeyH, KeyI, KeyJ, KeyK, KeyL, KeyM, KeyN, KeyO,
        KeyP, KeyQ, KeyR, KeyS, KeyT, KeyU, KeyV, KeyW, KeyX, KeyY, KeyZ,
    ];
    const DIGITS: [KeyCode; 10] = [
        Digit0, Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9,
    ];
    Some(match key {
        ACKEE_KEY_A..=ACKEE_KEY_Z => LETTERS[(key - ACKEE_KEY_A) as usize],
        ACKEE_KEY_DIGIT_0..=ACKEE_KEY_DIGIT_9 => DIGITS[(key - ACKEE_KEY_DIGIT_0) as usize],
        ACKEE_KEY_SPACE => Space,
        ACKEE_KEY_ENTER => Enter,
        ACKEE_KEY_ESCAPE => Escape,
        ACKEE_KEY_TAB => Tab,
        ACKEE_KEY_BACKSPACE => Backspace,
        ACKEE_KEY_LEFT => ArrowLeft,
        ACKEE_KEY_RIGHT => ArrowRight,
        ACKEE_KEY_UP => ArrowUp,
        ACKEE_KEY_DOWN => ArrowDown,
        ACKEE_KEY_SHIFT_LEFT => ShiftLeft,
        ACKEE_KEY_SHIFT_RIGHT => ShiftRight,
        ACKEE_KEY_CONTROL_LEFT => ControlLeft,
        ACKEE_KEY_CONTROL_RIGHT => ControlRight,
        ACKEE_KEY_ALT_LEFT => AltLeft,
        ACKEE_KEY_ALT_RIGHT => AltRight,
        ACKEE_KEY_BACKQUOTE => Backquote,
        ACKEE_KEY_MINUS => Minus,
        ACKEE_KEY_EQUAL => Equal,
        ACKEE_KEY_PERIOD => Period,
        ACKEE_KEY_F1 => F1,
        // ABI 1.51.
        ACKEE_KEY_HOME => Home,
        ACKEE_KEY_END => End,
        ACKEE_KEY_DELETE => Delete,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_mapping_covers_ranges() {
        assert_eq!(key_code(ACKEE_KEY_A), Some(KeyCode::KeyA));
        assert_eq!(key_code(ACKEE_KEY_Z), Some(KeyCode::KeyZ));
        assert_eq!(key_code(ACKEE_KEY_DIGIT_7), Some(KeyCode::Digit7));
        assert_eq!(key_code(ACKEE_KEY_ALT_RIGHT), Some(KeyCode::AltRight));
        assert_eq!(key_code(ACKEE_KEY_BACKQUOTE), Some(KeyCode::Backquote));
        assert_eq!(key_code(ACKEE_KEY_MINUS), Some(KeyCode::Minus));
        assert_eq!(key_code(ACKEE_KEY_EQUAL), Some(KeyCode::Equal));
        assert_eq!(key_code(ACKEE_KEY_PERIOD), Some(KeyCode::Period));
        assert_eq!(key_code(ACKEE_KEY_F1), Some(KeyCode::F1));
        assert_eq!(key_code(ACKEE_KEY_HOME), Some(KeyCode::Home));
        assert_eq!(key_code(ACKEE_KEY_END), Some(KeyCode::End));
        assert_eq!(key_code(ACKEE_KEY_DELETE), Some(KeyCode::Delete));
        assert_eq!(key_code(ACKEE_KEY_DELETE + 1), None);
        assert_eq!(abi_key(KeyCode::Delete), ACKEE_KEY_DELETE);
        assert_eq!(abi_key(KeyCode::F2), ACKEE_KEY_UNKNOWN);
        assert_eq!(key_code(ACKEE_KEY_UNKNOWN), None);
        assert_eq!(key_code(999), None);
    }

    #[test]
    fn transform_round_trips_through_abi() {
        let t = Transform::from_xyz(1.0, 2.0, 3.0)
            .looking_at(Vec3::ZERO, Vec3::Y)
            .with_scale(Vec3::splat(2.0));
        assert_eq!(from_abi_transform(&to_abi_transform(&t)), t);
    }

    #[test]
    fn api_functions_are_safe_with_null_host() {
        // SAFETY: null host pointers are explicitly handled.
        unsafe {
            assert!(!(HOST_API.entity_is_alive)(
                std::ptr::null_mut(),
                AckeeEntity::default()
            ));
            assert_eq!(
                (HOST_API.despawn)(std::ptr::null_mut(), AckeeEntity::default()),
                ACKEE_ERROR
            );
            (HOST_API.log)(std::ptr::null_mut(), ACKEE_LOG_INFO, c"hi".as_ptr(), 2);
        }
    }

    /// The calls ABI 1.10 added, which take pointers of their own on top of the host's.
    #[test]
    fn the_phase_19_calls_are_safe_with_null_pointers() {
        let mut value = [0.0f32; 4];
        // SAFETY: every one of these is a null the call is documented to reject.
        unsafe {
            assert_eq!(
                (HOST_API.camera_set_focus_distance)(
                    std::ptr::null_mut(),
                    AckeeEntity::default(),
                    4.0
                ),
                ACKEE_ERROR
            );
            assert_eq!(
                (HOST_API.camera_set_exposure_compensation)(
                    std::ptr::null_mut(),
                    AckeeEntity::default(),
                    1.0
                ),
                ACKEE_ERROR
            );
            // A null host, then a valid-looking name with a null value: the second is the one
            // that would read four floats out of nothing.
            assert_eq!(
                (HOST_API.material_parameter_set)(
                    std::ptr::null_mut(),
                    c"wetness".as_ptr(),
                    7,
                    [1.0f32; 4].as_ptr()
                ),
                ACKEE_ERROR
            );
            assert_eq!(
                (HOST_API.material_parameter_set)(
                    std::ptr::null_mut(),
                    c"wetness".as_ptr(),
                    7,
                    std::ptr::null()
                ),
                ACKEE_ERROR
            );
            assert_eq!(
                (HOST_API.material_parameter_get)(
                    std::ptr::null_mut(),
                    c"wetness".as_ptr(),
                    7,
                    value.as_mut_ptr()
                ),
                ACKEE_ERROR
            );
            assert_eq!(value, [0.0; 4], "and it wrote nothing");
        }
    }

    /// The character calls ABI 1.14 added. Each one takes a name, and several take vectors or an
    /// output of their own: a null in any of those positions is refused rather than read.
    #[test]
    fn the_character_calls_are_safe_with_null_pointers() {
        let null = std::ptr::null_mut();
        let entity = AckeeEntity::default();
        let mut position = AckeeVec3::default();
        let mut value = AckeeValue {
            type_: ACKEE_PROPERTY_F32,
            _reserved: 0,
            data: AckeeValueData { f32_: 3.0 },
        };
        // SAFETY: every one of these is a null the call is documented to reject, and the
        // non-null pointers are valid for the call.
        unsafe {
            // A null host: the value pointer is valid, so what is checked is the host.
            assert_eq!(
                (HOST_API.animation_set_parameter)(null, entity, c"speed".as_ptr(), 5, &value),
                ACKEE_ERROR
            );
            // A live-looking name with no value: this is the one that would read a union out of
            // nothing.
            assert_eq!(
                (HOST_API.animation_set_parameter)(
                    null,
                    entity,
                    c"speed".as_ptr(),
                    5,
                    std::ptr::null()
                ),
                ACKEE_ERROR
            );
            assert_eq!(
                (HOST_API.animation_get_parameter)(
                    null,
                    entity,
                    c"speed".as_ptr(),
                    5,
                    std::ptr::null_mut()
                ),
                ACKEE_ERROR
            );
            assert_eq!(
                (HOST_API.animation_get_parameter)(null, entity, c"speed".as_ptr(), 5, &mut value),
                ACKEE_ERROR
            );
            assert_eq!(value.data.f32_, 3.0, "and it wrote nothing");
            assert_eq!(
                (HOST_API.animation_play_graph)(null, entity, c"a.animgraph.ron".as_ptr(), 15),
                ACKEE_ERROR
            );
            assert_eq!(
                (HOST_API.animation_state)(
                    null,
                    entity,
                    c"Locomotion".as_ptr(),
                    10,
                    std::ptr::null_mut(),
                    0
                ),
                0
            );
            assert_eq!(
                (HOST_API.ik_set_target)(
                    null,
                    entity,
                    c"LeftHand".as_ptr(),
                    8,
                    std::ptr::null(),
                    std::ptr::null(),
                    1.0
                ),
                ACKEE_ERROR
            );
            assert_eq!(
                (HOST_API.ik_set_target)(
                    null,
                    entity,
                    c"LeftHand".as_ptr(),
                    8,
                    &position,
                    std::ptr::null(),
                    1.0
                ),
                ACKEE_ERROR
            );
            assert_eq!(
                (HOST_API.ik_clear_target)(null, entity, c"LeftHand".as_ptr(), 8),
                ACKEE_ERROR
            );
            assert_eq!(
                (HOST_API.ik_set_target_socket)(
                    null,
                    entity,
                    c"LeftHand".as_ptr(),
                    8,
                    entity,
                    c"Grip".as_ptr(),
                    4,
                    1.0
                ),
                ACKEE_ERROR
            );
            assert_eq!(
                (HOST_API.look_at)(null, entity, c"Head".as_ptr(), 4, std::ptr::null(), 1.0),
                ACKEE_ERROR
            );
            assert_eq!(
                (HOST_API.look_at_clear)(null, entity, c"Head".as_ptr(), 4),
                ACKEE_ERROR
            );
            assert_eq!(
                (HOST_API.foot_placement_set)(null, entity, true),
                ACKEE_ERROR
            );
            assert_eq!(
                (HOST_API.socket_transform)(
                    null,
                    entity,
                    c"Grip".as_ptr(),
                    4,
                    &mut position,
                    std::ptr::null_mut()
                ),
                ACKEE_ERROR
            );
            assert_eq!(
                (position.x, position.y, position.z),
                (0.0, 0.0, 0.0),
                "and it wrote nothing"
            );
            assert_eq!(
                (HOST_API.morph_set_weight)(null, entity, c"jawOpen".as_ptr(), 7, 0.5),
                ACKEE_ERROR
            );
            assert_eq!(
                (HOST_API.morph_get_weight)(null, entity, c"jawOpen".as_ptr(), 7),
                0.0
            );
            assert_eq!(
                (HOST_API.face_set_weight)(null, entity, c"jawOpen".as_ptr(), 7, 0.5),
                ACKEE_ERROR
            );
            assert_eq!(
                (HOST_API.face_play_performance)(null, entity, c"a.facecap.ron".as_ptr(), 13, true),
                ACKEE_ERROR
            );
            assert_eq!((HOST_API.face_stop)(null, entity), ACKEE_ERROR);
            assert_eq!(
                (HOST_API.character_set_variant)(null, entity, c"Winter".as_ptr(), 6),
                ACKEE_ERROR
            );
            assert_eq!((HOST_API.animation_event_count)(null, entity), 0);
            let (mut clip_length, mut name_length) = (7usize, 7usize);
            assert_eq!(
                (HOST_API.animation_event)(
                    null,
                    entity,
                    0,
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null_mut(),
                    0,
                    &mut clip_length,
                    &mut name_length
                ),
                ACKEE_ERROR
            );
            assert_eq!(
                (clip_length, name_length),
                (7, 7),
                "an event nobody fired sets no length"
            );
            // A name that is not UTF-8 is refused wherever one is taken, whatever the host.
            let bad = [0xffu8, 0xfe];
            assert_eq!(
                (HOST_API.animation_play_graph)(null, entity, bad.as_ptr().cast(), bad.len()),
                ACKEE_ERROR
            );
            assert_eq!(
                (HOST_API.morph_get_weight)(null, entity, bad.as_ptr().cast(), bad.len()),
                0.0
            );
        }
    }
}
