//! Safe access to the engine from inside callbacks.

use std::fmt;
use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicPtr, Ordering};

use ackee_script_api::*;

use glam::{Vec2, Vec3};

use crate::{Key, Transform};

static API: AtomicPtr<AckeeApi> = AtomicPtr::new(std::ptr::null_mut());

pub(crate) fn set_api(api: *const AckeeApi) {
    API.store(api.cast_mut(), Ordering::Relaxed);
}

/// The engine's API table, once the module has been loaded.
pub(crate) fn api_table() -> Option<&'static AckeeApi> {
    // SAFETY: the engine's API table is 'static once set.
    unsafe { API.load(Ordering::Relaxed).cast_const().as_ref() }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
}

impl LogLevel {
    fn raw(self) -> u32 {
        match self {
            Self::Trace => ACKEE_LOG_TRACE,
            Self::Debug => ACKEE_LOG_DEBUG,
            Self::Info => ACKEE_LOG_INFO,
            Self::Warn => ACKEE_LOG_WARN,
            Self::Error => ACKEE_LOG_ERROR,
        }
    }
}

/// Writes to the engine log. Works outside callbacks too (once the module is loaded).
pub fn log(level: LogLevel, message: &str) {
    let api = API.load(Ordering::Relaxed);
    if api.is_null() {
        eprintln!("[ackee module] {message}");
        return;
    }
    // SAFETY: the engine's API table is 'static; `log` accepts a null host.
    unsafe {
        ((*api).log)(
            std::ptr::null_mut(),
            level.raw(),
            message.as_ptr().cast(),
            message.len(),
        )
    };
}

/// An entity id.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Entity(pub(crate) AckeeEntity);

impl Entity {
    pub fn index(self) -> u32 {
        self.0.index
    }

    pub fn generation(self) -> u32 {
        self.0.generation
    }
}

/// The engine, as seen from inside a callback.
pub struct Context<'a> {
    pub(crate) raw: &'a AckeeContext,
}

impl fmt::Debug for Context<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Context")
            .field("entity", &self.entity())
            .finish()
    }
}

impl<'a> Context<'a> {
    /// # Safety
    /// `raw` must be a context passed by the engine to the current callback.
    #[doc(hidden)]
    pub unsafe fn from_raw(raw: &'a AckeeContext) -> Self {
        Self { raw }
    }

    pub(crate) fn api(&self) -> &AckeeApi {
        // SAFETY: the engine's API table is valid for the whole callback.
        unsafe { &*self.raw.api }
    }

    /// The entity that owns the component being called.
    pub fn entity(&self) -> Entity {
        Entity(self.raw.entity)
    }

    /// Seconds since the game started.
    pub fn elapsed(&self) -> f64 {
        // SAFETY: calling an engine function with the engine-provided host pointer.
        unsafe { (self.api().time_elapsed)(self.raw.host) }
    }

    /// This entity's transform in world space (identity if it has none). See
    /// [`Context::local_transform`] for the transform relative to its parent.
    pub fn transform(&self) -> Transform {
        self.transform_of(self.entity()).unwrap_or_default()
    }

    pub fn transform_of(&self, entity: Entity) -> Option<Transform> {
        let mut out = Transform::default().to_raw();
        // SAFETY: `out` is a valid, writable `AckeeTransform`.
        let status = unsafe { (self.api().get_transform)(self.raw.host, entity.0, &mut out) };
        (status == ACKEE_OK).then(|| Transform::from_raw(&out))
    }

    pub fn set_transform(&mut self, transform: &Transform) {
        self.set_transform_of(self.entity(), transform);
    }

    pub fn set_transform_of(&mut self, entity: Entity, transform: &Transform) -> bool {
        let raw = transform.to_raw();
        // SAFETY: `raw` is a valid `AckeeTransform`.
        unsafe { (self.api().set_transform)(self.raw.host, entity.0, &raw) == ACKEE_OK }
    }

    /// Edits this entity's transform; the change is written back when the guard drops.
    ///
    /// ```ignore
    /// ctx.transform_mut().rotate_y(0.5 * dt);
    /// ```
    pub fn transform_mut(&mut self) -> TransformMut<'_, 'a> {
        let value = self.transform();
        TransformMut { ctx: self, value }
    }

    pub fn key_down(&self, key: Key) -> bool {
        // SAFETY: calling an engine function with the engine-provided host pointer.
        unsafe { (self.api().key_down)(self.raw.host, key as u32) }
    }

    pub fn key_pressed(&self, key: Key) -> bool {
        // SAFETY: as above.
        unsafe { (self.api().key_pressed)(self.raw.host, key as u32) }
    }

    pub fn is_alive(&self, entity: Entity) -> bool {
        // SAFETY: as above.
        unsafe { (self.api().entity_is_alive)(self.raw.host, entity.0) }
    }

    /// Spawns an empty entity.
    pub fn spawn(&mut self) -> Entity {
        // SAFETY: as above.
        Entity(unsafe { (self.api().spawn)(self.raw.host) })
    }

    /// Despawns an entity at the end of this frame's script update.
    pub fn despawn(&mut self, entity: Entity) -> bool {
        // SAFETY: as above.
        unsafe { (self.api().despawn)(self.raw.host, entity.0) == ACKEE_OK }
    }

    pub fn log(&self, level: LogLevel, message: impl fmt::Display) {
        log(level, &message.to_string());
    }

    pub fn info(&self, message: impl fmt::Display) {
        self.log(LogLevel::Info, message);
    }

    pub fn warn(&self, message: impl fmt::Display) {
        self.log(LogLevel::Warn, message);
    }

    // ----- ABI 1.1: names, globals, input actions ----------------------------------------

    /// The first entity with this name.
    pub fn find_entity(&self, name: &str) -> Option<Entity> {
        // SAFETY: `name` is valid UTF-8 for its length.
        let raw =
            unsafe { (self.api().find_entity)(self.raw.host, name.as_ptr().cast(), name.len()) };
        (raw.generation != 0).then_some(Entity(raw))
    }

    pub fn entity_name(&self, entity: Entity) -> Option<String> {
        // SAFETY: a null buffer with capacity 0 only queries the length.
        let length =
            unsafe { (self.api().entity_name)(self.raw.host, entity.0, std::ptr::null_mut(), 0) };
        if length == 0 {
            return None;
        }
        let mut buffer = vec![0u8; length];
        // SAFETY: `buffer` is writable for `length` bytes.
        unsafe {
            (self.api().entity_name)(self.raw.host, entity.0, buffer.as_mut_ptr().cast(), length)
        };
        String::from_utf8(buffer).ok()
    }

    /// A named number shared by all gameplay code and saved with the game (0 if unset).
    pub fn global(&self, name: &str) -> f64 {
        // SAFETY: `name` is valid for its length.
        unsafe { (self.api().global_get)(self.raw.host, name.as_ptr().cast(), name.len()) }
    }

    pub fn set_global(&mut self, name: &str, value: f64) {
        // SAFETY: `name` is valid for its length.
        unsafe { (self.api().global_set)(self.raw.host, name.as_ptr().cast(), name.len(), value) }
    }

    /// Is the named input action (from the game's input map) held?
    pub fn action_down(&self, action: &str) -> bool {
        // SAFETY: `action` is valid for its length.
        unsafe { (self.api().action_down)(self.raw.host, action.as_ptr().cast(), action.len()) }
    }

    /// Was the named input action pressed this frame?
    pub fn action_pressed(&self, action: &str) -> bool {
        // SAFETY: `action` is valid for its length.
        unsafe { (self.api().action_pressed)(self.raw.host, action.as_ptr().cast(), action.len()) }
    }

    /// A named input axis in [-1, 1].
    pub fn axis(&self, axis: &str) -> f32 {
        // SAFETY: `axis` is valid for its length.
        unsafe { (self.api().axis_value)(self.raw.host, axis.as_ptr().cast(), axis.len()) }
    }

    // ----- ABI 1.1: physics ---------------------------------------------------------------

    pub fn velocity(&self, entity: Entity) -> Option<Vec3> {
        let mut out = AckeeVec3::default();
        // SAFETY: `out` is writable.
        let status = unsafe { (self.api().velocity_get)(self.raw.host, entity.0, &mut out) };
        (status == ACKEE_OK).then(|| Vec3::new(out.x, out.y, out.z))
    }

    pub fn set_velocity(&mut self, entity: Entity, velocity: Vec3) -> bool {
        let raw = raw_vec3(velocity);
        // SAFETY: `raw` is readable.
        unsafe { (self.api().velocity_set)(self.raw.host, entity.0, &raw) == ACKEE_OK }
    }

    pub fn apply_impulse(&mut self, entity: Entity, impulse: Vec3) -> bool {
        let raw = raw_vec3(impulse);
        // SAFETY: `raw` is readable.
        unsafe { (self.api().apply_impulse)(self.raw.host, entity.0, &raw) == ACKEE_OK }
    }

    /// Moves this entity's character controller by `desired` world units.
    pub fn move_character(&mut self, desired: Vec3, delta_seconds: f32) -> Option<CharacterMove> {
        let raw = raw_vec3(desired);
        let mut out = AckeeCharacterMove::default();
        // SAFETY: `raw` is readable and `out` writable.
        let status = unsafe {
            (self.api().move_character)(
                self.raw.host,
                self.raw.entity,
                &raw,
                delta_seconds,
                &mut out,
            )
        };
        (status == ACKEE_OK).then(|| CharacterMove {
            translation: Vec3::new(out.translation.x, out.translation.y, out.translation.z),
            grounded: out.grounded,
        })
    }

    /// Closest solid hit along a ray (sensors ignored).
    pub fn raycast(
        &self,
        origin: Vec3,
        direction: Vec3,
        max_distance: f32,
        exclude: Option<Entity>,
    ) -> Option<RayHit> {
        let (origin, direction) = (raw_vec3(origin), raw_vec3(direction));
        let mut out = AckeeRayHit::default();
        let exclude = exclude.map_or(AckeeEntity::default(), |e| e.0);
        // SAFETY: inputs are readable and `out` writable.
        let hit = unsafe {
            (self.api().raycast)(
                self.raw.host,
                &origin,
                &direction,
                max_distance,
                exclude,
                &mut out,
            )
        };
        hit.then(|| RayHit {
            entity: Entity(out.entity),
            distance: out.distance,
            point: Vec3::new(out.point.x, out.point.y, out.point.z),
            normal: Vec3::new(out.normal.x, out.normal.y, out.normal.z),
        })
    }

    /// Entities overlapping this entity's sensor collider.
    pub fn overlaps(&self) -> Vec<Entity> {
        self.collect_entities(|out, capacity| {
            // SAFETY: `out` holds `capacity` entities.
            unsafe { (self.api().overlaps)(self.raw.host, self.raw.entity, out, capacity) }
        })
    }

    /// Gathers the entities an engine function writes into a buffer of `capacity` entities,
    /// returning the total count: a small buffer first, then one of the right size.
    pub(crate) fn collect_entities(
        &self,
        fill: impl Fn(*mut AckeeEntity, u32) -> u32,
    ) -> Vec<Entity> {
        let mut buffer = [AckeeEntity::default(); 16];
        let count = fill(buffer.as_mut_ptr(), 16) as usize;
        if count <= buffer.len() {
            return buffer[..count].iter().map(|e| Entity(*e)).collect();
        }
        let mut all = vec![AckeeEntity::default(); count];
        let count = fill(all.as_mut_ptr(), count as u32);
        all.truncate(count as usize);
        all.into_iter().map(Entity).collect()
    }

    // ----- ABI 1.1: sound, status, prefabs, saves -----------------------------------------

    /// Plays a sound file relative to the game's asset directory. `volume` is linear.
    pub fn play_sound(&mut self, path: &str, volume: f32) {
        // SAFETY: `path` is valid for its length.
        unsafe { (self.api().play_sound)(self.raw.host, path.as_ptr().cast(), path.len(), volume) };
    }

    /// Replaces the status line shown by the player.
    /// Focuses an entity's physical camera, in metres. A focus pull is this called every
    /// tick with a number that moves.
    ///
    /// False where the entity has no camera, or where its camera has no `physical` section:
    /// a lens that does not exist cannot be focused, and the scene is where one is given.
    pub fn set_camera_focus(&mut self, entity: Entity, metres: f32) -> bool {
        // SAFETY: the host validates the entity.
        unsafe {
            (self.api().camera_set_focus_distance)(self.raw.host, entity.0, metres) == ACKEE_OK
        }
    }

    /// Turns an entity's exposure compensation dial, in stops. Positive opens up.
    pub fn set_camera_exposure_compensation(&mut self, entity: Entity, stops: f32) -> bool {
        // SAFETY: the host validates the entity.
        unsafe {
            (self.api().camera_set_exposure_compensation)(self.raw.host, entity.0, stops)
                == ACKEE_OK
        }
    }

    /// Sets a global material parameter: one `vec4` every material that names it
    /// multiplies by, changed for the next frame without a material being rebuilt.
    ///
    /// This is how gameplay says how wet the street is, or how far into the night it is, in
    /// one place for the whole scene. Materials name the parameters they use in their own
    /// files; see the rendering chapter of the book.
    pub fn set_material_parameter(&mut self, name: &str, value: [f32; 4]) -> bool {
        // SAFETY: the host copies the name and reads four floats.
        let status = unsafe {
            (self.api().material_parameter_set)(
                self.raw.host,
                name.as_ptr().cast(),
                name.len(),
                value.as_ptr(),
            )
        };
        status == ackee_script_api::ACKEE_OK
    }

    /// Reads one back. A parameter nobody has set reads as ones, because a material
    /// multiplying by an unset parameter is a material that has not changed.
    pub fn material_parameter(&mut self, name: &str) -> [f32; 4] {
        let mut value = [1.0f32; 4];
        // SAFETY: the host copies the name and writes four floats.
        unsafe {
            (self.api().material_parameter_get)(
                self.raw.host,
                name.as_ptr().cast(),
                name.len(),
                value.as_mut_ptr(),
            );
        }
        value
    }

    pub fn set_status(&mut self, text: &str) {
        // SAFETY: `text` is valid for its length.
        unsafe { (self.api().set_status_text)(self.raw.host, text.as_ptr().cast(), text.len()) };
    }

    /// A named graphics setting, for a game that puts its own options menu on screen.
    ///
    /// `dynamic_gi`, `reflections`, `ray_traced_reflections`, `ambient_occlusion` and
    /// `tonemapping` read back 0 or 1; `reflection_resolution` is 0 half, 1 full; `bloom`,
    /// `exposure` and `virtual_geometry_error` read their value. `motion_blur` is 0 off, or a
    /// strength on the scene's motion blur up to 2 (its shutter times the strength, the default
    /// shutter where the scene has none, a full shutter at most): 1 is the blur as set up.
    ///
    /// `anti_aliasing` is 0 off, 1 FXAA, 2 TAA, 3 FSR, 4 DLSS. On the Full tier FSR is the FSR 3.1
    /// port, and DLSS runs where it can (an NVIDIA RTX GPU, NVIDIA Streamline beside the
    /// executable, and only in the windowed player) and falls back to FSR 3 elsewhere. Below the
    /// Full tier both draw at the quality mode's scale with TAA and upscale with FSR 1.
    /// `upscaler_quality` is 0 Native (DLAA), 1 Quality (1.5x per axis), 2 Balanced (1.7x),
    /// 3 Performance (2x), 4 Ultra Performance (3x); DLSS draws at NVIDIA's recommended size for the
    /// mode. `sharpness` is FSR's sharpening, 0 (off) to 1, 0.8 by default; DLSS ignores it.
    /// `render_scale` is the scene's size over the window's (0.25 to 2; the UI stays at the
    /// window's); while FSR or DLSS is chosen it is the upscaler's scale, and setting it overrides
    /// the quality mode's, up to 1.
    ///
    /// `ray_reconstruction` (0 or 1, on by default) lets DLSS denoise traced reflections with Ray
    /// Reconstruction where it can.
    ///
    /// `frame_generation` shows generated frames between the rendered ones: 0 off (the
    /// default), 1 one between every two (2X), and with DLSS on a card that can, 3 to 6 for 3X to
    /// 6X and 7 for as many as hold `frame_generation_target` frames a second (0, the default, is
    /// the display's rate). `frame_generation_max` (read-only) is the most this machine shows for
    /// each rendered frame, and more than that is given as that. `frame_generation_paused`, 1 while
    /// the game shows a menu over the whole screen, stops it; the engine does so itself while the
    /// game is paused or loading. It is stored everywhere and only the windowed player generates.
    ///
    /// `dynamic_resolution` (0 or 1, off by default) moves the render
    /// scale between `dynamic_resolution_min` and `dynamic_resolution_max` (0.25 to 2; 0.5 and 1
    /// by default) to hold a GPU frame time of `dynamic_resolution_budget` milliseconds (1 to
    /// 1000; 16.6 by default); only the windowed player runs it, and not while it replays a
    /// recording. While it runs, `render_scale` reads the scale it chose.
    ///
    /// `vsync` (0 or 1, on by default) waits for the display's refresh; off does not, and does not
    /// tear where the GPU offers Mailbox. `vsync_mode` is the same as a mode: 0 off, 1 on,
    /// 2 adaptive (a late frame is shown at once, torn), 3 tearing (the least latency).
    /// `frame_rate_limit` holds the window to that many rendered frames a second (1 to 1000; 0,
    /// the default, is none); with V-Sync on, a limit at or above the display's refresh is left to
    /// V-Sync. All three take effect at once, are stored everywhere and only a window acts on
    /// them. `present_mode` (1 FIFO, 2 FIFO relaxed, 3 Mailbox, 4 Immediate, 0 without a window),
    /// `present_mode_available_fifo`, `_fifo_relaxed`, `_mailbox` and `_immediate`, and
    /// `display_refresh_rate` (hertz, 0 where not known) are read-only.
    ///
    /// `low_latency` is the GPU driver's low latency mode, NVIDIA Reflex where the window has
    /// it: 0 off (the default), 1 on, 2 on with boost. It is stored everywhere and acted on by a
    /// window whose driver has the mode; while it is on the driver paces the frames and keeps
    /// `frame_rate_limit` itself. `low_latency_available` (1 NVIDIA Reflex, 0 none),
    /// `latency_ms` (the engine's own measure, from a frame's input being read to its present)
    /// and `latency_driver_ms` (the driver's, from the simulation's start to the GPU finishing
    /// the frame; 0 until it reports) are read-only. [`Context::low_latency_reason`] and
    /// [`Context::latency_report`] say more.
    ///
    /// `dlss_model` chooses the network DLSS Super Resolution runs: 0 Auto (NVIDIA's choice for
    /// the quality mode and the card, the default), 1 Transformer, 2 CNN (deprecated by NVIDIA),
    /// 3 Transformer 2 (DLSS 4.5's); it takes effect from the next frame while DLSS draws.
    /// `dlss_model_active` (read-only) is what runs, 0 while DLSS does not draw; another than was
    /// asked for means that NVIDIA's library did not take it.
    /// `ray_reconstruction_model_active` reads 1 while Ray Reconstruction, always a Transformer
    /// model, draws.
    ///
    /// `upscaler_available_fsr` (always 1), `upscaler_available_dlss`,
    /// `upscaler_available_ray_reconstruction` and `frame_generation_available` read 1 where that
    /// feature runs as itself here, and `dynamic_resolution_scale` reads the render scale in use
    /// (the fixed one wherever the controller does not run), and `tier` the rendering tier, 2
    /// Full and 1 Downlevel; none of them can be written. An unknown name reads 0.
    pub fn graphics(&self, name: &str) -> f32 {
        // SAFETY: `name` is valid for its length.
        unsafe { (self.api().graphics_get)(self.raw.host, name.as_ptr().cast(), name.len()) }
    }

    /// Sets a named graphics setting. False for a name the engine doesn't know or a read-only
    /// one, a value out of range, or a setting this GPU can't do — ray tracing without ray
    /// queries, or anything but the Full tier for global illumination and reflections.
    pub fn set_graphics(&mut self, name: &str, value: f32) -> bool {
        // SAFETY: `name` is valid for its length.
        unsafe { (self.api().graphics_set)(self.raw.host, name.as_ptr().cast(), name.len(), value) }
    }

    /// The size of the window the game is drawing into, in physical pixels.
    pub fn resolution(&self) -> (u32, u32) {
        let mut out = AckeeVec2 { x: 0.0, y: 0.0 };
        // SAFETY: `out` is writable.
        unsafe { (self.api().resolution_get)(self.raw.host, &mut out) };
        (out.x as u32, out.y as u32)
    }

    /// Asks the window for a size, in physical pixels. The request reaches the window at the
    /// end of the frame, so reading the resolution back in the same frame still gives the old
    /// one. False without a window: a headless run, a server, or the editor's viewport. A
    /// fullscreen window keeps its monitor's size: [`Context::set_window_mode`] changes the
    /// mode, and the size with it.
    pub fn set_resolution(&mut self, width: u32, height: u32) -> bool {
        // SAFETY: no pointers.
        unsafe { (self.api().resolution_set)(self.raw.host, width, height) }
    }

    /// How far the mouse moved this frame, in the device's own counts. Raw motion rather than
    /// the cursor, so it keeps arriving while a captured cursor is pinned to the window's edge:
    /// what a first-person camera turns with.
    pub fn mouse_delta(&self) -> Vec2 {
        let mut out = AckeeVec2 { x: 0.0, y: 0.0 };
        // SAFETY: `out` is writable.
        unsafe { (self.api().mouse_delta)(self.raw.host, &mut out) };
        Vec2::new(out.x, out.y)
    }

    /// Captures the mouse for the window - confined and hidden - or releases it. Release it
    /// while a menu is up.
    pub fn capture_mouse(&mut self, captured: bool) {
        // SAFETY: no pointers.
        unsafe { (self.api().mouse_capture)(self.raw.host, captured) };
    }

    /// Whether a save slot holds a save.
    pub fn save_exists(&self, slot: &str) -> bool {
        // SAFETY: `slot` is valid for its length; an empty name and a null `out` only ask
        // whether the slot exists.
        unsafe {
            (self.api().save_peek)(
                self.raw.host,
                slot.as_ptr().cast(),
                slot.len(),
                std::ptr::null(),
                0,
                std::ptr::null_mut(),
            )
        }
    }

    /// A global as a save slot holds it, without loading the save: `None` when the slot is
    /// empty, 0 when the save has no such global. What a slot menu shows beside each slot.
    pub fn save_peek(&self, slot: &str, name: &str) -> Option<f64> {
        let mut out = 0.0;
        // SAFETY: both strings are valid for their lengths and `out` is writable.
        let found = unsafe {
            (self.api().save_peek)(
                self.raw.host,
                slot.as_ptr().cast(),
                slot.len(),
                name.as_ptr().cast(),
                name.len(),
                &mut out,
            )
        };
        found.then_some(out)
    }

    /// Closes the game after this frame.
    pub fn quit(&mut self) {
        // SAFETY: no pointers.
        unsafe { (self.api().quit)(self.raw.host) };
    }

    // ----- ABI 1.13: settings that outlive saves, and putting the scene back ---------------

    /// A player setting: a number kept between runs, apart from any save - a key binding, a
    /// volume, a graphics choice. `None` when nothing has been stored under the name, which is
    /// how a game tells "never set" from zero and knows to use its default.
    pub fn setting(&self, name: &str) -> Option<f64> {
        let mut out = 0.0;
        // SAFETY: `name` is valid for its length and `out` is writable.
        let found = unsafe {
            (self.api().setting_get)(self.raw.host, name.as_ptr().cast(), name.len(), &mut out)
        };
        found.then_some(out)
    }

    /// Stores a player setting. It reads back at once, and the engine writes it beside the
    /// saves at the end of the frame, so it is there the next time the game starts, whatever
    /// is loaded or reloaded in between.
    pub fn set_setting(&mut self, name: &str, value: f64) {
        // SAFETY: `name` is valid for its length.
        unsafe { (self.api().setting_set)(self.raw.host, name.as_ptr().cast(), name.len(), value) };
    }

    /// Forgets a player setting, so that [`Context::setting`] is `None` for it again.
    pub fn clear_setting(&mut self, name: &str) {
        self.set_setting(name, f64::NAN);
    }

    /// Puts the startup scene back as it was, at the end of the frame: every entity the scene
    /// file has, where the file has it, and the globals it names at the values it gives them.
    /// This component goes with the rest and begins play again. Globals the scene does not
    /// name keep their values, which is how to tell the fresh scene why it was reloaded: set
    /// one before calling this and read it in `on_begin_play`.
    pub fn reload_scene(&mut self) {
        // SAFETY: no pointers.
        unsafe { (self.api().scene_reload)(self.raw.host) };
    }

    /// Replaces the scene with another scene file, at the end of the frame (ABI 1.16): a game
    /// with more than one level going from one to the next. `path` is relative to the asset
    /// directory, like every path in a scene.
    ///
    /// It is [`Context::reload_scene`] with a different file. Globals the new scene does not
    /// name are carried over, which is how the level that is leaving tells the one that is
    /// arriving what the player is carrying; and the file becomes the scene `reload_scene`
    /// puts back, so "restart" restarts the level being played.
    ///
    /// False on a host older than ABI 1.16, which has no such call, and for an empty path. A
    /// file that is missing or does not parse is only found out at the end of the frame: the
    /// engine logs it and leaves the scene as it was.
    pub fn load_scene(&mut self, path: &str) -> bool {
        if self.api().abi_minor < ackee_script_api::ACKEE_SCENE_LOAD_MINOR {
            return false;
        }
        // SAFETY: `path` is valid for its length.
        unsafe {
            (self.api().scene_load)(self.raw.host, path.as_ptr().cast(), path.len()) == ACKEE_OK
        }
    }

    /// Spawns a prefab; its components are added at the end of this frame's script update.
    pub fn spawn_prefab(&mut self, path: &str, transform: &Transform) -> Entity {
        let raw = transform.to_raw();
        // SAFETY: `path` is valid for its length and `raw` is readable.
        Entity(unsafe {
            (self.api().spawn_prefab)(self.raw.host, path.as_ptr().cast(), path.len(), &raw)
        })
    }

    /// Saves the game to a named slot at the end of the frame.
    pub fn save_game(&mut self, slot: &str) {
        // SAFETY: `slot` is valid for its length.
        unsafe { (self.api().request_save)(self.raw.host, slot.as_ptr().cast(), slot.len()) };
    }

    /// Loads the game from a named slot at the end of the frame.
    pub fn load_game(&mut self, slot: &str) {
        // SAFETY: `slot` is valid for its length.
        unsafe { (self.api().request_load)(self.raw.host, slot.as_ptr().cast(), slot.len()) };
    }
}

/// Result of [`Context::move_character`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharacterMove {
    pub translation: Vec3,
    pub grounded: bool,
}

/// Result of [`Context::raycast`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RayHit {
    pub entity: Entity,
    pub distance: f32,
    pub point: Vec3,
    pub normal: Vec3,
}

pub(crate) fn raw_vec3(v: Vec3) -> AckeeVec3 {
    AckeeVec3 {
        x: v.x,
        y: v.y,
        z: v.z,
    }
}

/// Guard returned by [`Context::transform_mut`].
pub struct TransformMut<'c, 'a> {
    ctx: &'c mut Context<'a>,
    value: Transform,
}

impl fmt::Debug for TransformMut<'_, '_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.value.fmt(f)
    }
}

impl Deref for TransformMut<'_, '_> {
    type Target = Transform;

    fn deref(&self) -> &Transform {
        &self.value
    }
}

impl DerefMut for TransformMut<'_, '_> {
    fn deref_mut(&mut self) -> &mut Transform {
        &mut self.value
    }
}

impl Drop for TransformMut<'_, '_> {
    fn drop(&mut self) {
        let value = self.value;
        self.ctx.set_transform(&value);
    }
}
