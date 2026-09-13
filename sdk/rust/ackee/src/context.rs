//! Safe access to the engine from inside callbacks.

use std::fmt;
use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicPtr, Ordering};

use ackee_script_api::*;

use crate::{Key, Transform};

static API: AtomicPtr<AckeeApi> = AtomicPtr::new(std::ptr::null_mut());

pub(crate) fn set_api(api: *const AckeeApi) {
    API.store(api.cast_mut(), Ordering::Relaxed);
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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
    raw: &'a AckeeContext,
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

    fn api(&self) -> &AckeeApi {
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

    /// This entity's transform (identity if it has none).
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
