//! Rust SDK for Ackee gameplay modules.
//!
//! A module is a `cdylib` crate (edition 2024 or newer) that defines components and
//! exports them with [`module!`]:
//!
//! ```ignore
//! use ackee::prelude::*;
//!
//! #[derive(Component)]
//! pub struct Spinner {
//!     #[property]
//!     degrees_per_second: f32,
//! }
//!
//! impl Default for Spinner {
//!     fn default() -> Self {
//!         Self { degrees_per_second: 90.0 }
//!     }
//! }
//!
//! impl Behaviour for Spinner {
//!     fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
//!         ctx.transform_mut().rotate_y(self.degrees_per_second.to_radians() * dt);
//!     }
//! }
//!
//! ackee::module!("my_game", [Spinner]);
//! ```
//!
//! Panics inside callbacks are caught at the module boundary and reported to the
//! engine log; they never unwind into the engine.

mod context;
mod hierarchy;
mod key;
mod media;
mod transform;

use std::ffi::CStr;

pub use ackee_macros::Component;
pub use context::{CharacterMove, Context, Entity, LogLevel, RayHit, TransformMut, log};
pub use glam::{Quat, Vec2, Vec3};
pub use key::Key;
pub use media::{Align, Color, MouseButton, ProfileScope, Rect, text_width};
pub use transform::Transform;

/// Raw C ABI types, for advanced use.
pub mod ffi {
    pub use ackee_script_api::*;
}

/// The types most modules need.
pub mod prelude {
    pub use crate::{
        Align, Behaviour, CharacterMove, Color, Component, Context, Entity, Key, LogLevel,
        MouseButton, Quat, RayHit, Rect, Transform, Vec2, Vec3,
    };
}

/// A component type that can be attached to entities. Derive it with `#[derive(Component)]`.
pub trait Component: Default + 'static {
    /// Type name as seen by the engine (`module.Name`).
    const NAME: &'static CStr;
    /// Reflected properties (fields marked `#[property]`).
    const FIELDS: &'static [__private::FieldInfo];
}

/// Lifecycle callbacks, in the spirit of Unity's `Start`/`Update` and Unreal's `BeginPlay`/`Tick`.
pub trait Behaviour: Component {
    /// Called once, on the first update after the component is added.
    fn on_begin_play(&mut self, _ctx: &mut Context<'_>) {}
    /// Called every frame with the frame time in seconds.
    fn on_tick(&mut self, _ctx: &mut Context<'_>, _delta_seconds: f32) {}
    /// Called once per fixed simulation step (60 per second by default), before physics,
    /// with the step length in seconds. Starts after `on_begin_play`.
    fn on_fixed_tick(&mut self, _ctx: &mut Context<'_>, _step_seconds: f32) {}
    /// Called when the entity is despawned (if play had begun).
    fn on_end_play(&mut self, _ctx: &mut Context<'_>) {}
}

/// Types that can be reflected properties.
///
/// # Safety
/// `TYPE` must be the `ACKEE_PROPERTY_*` constant whose memory layout matches `Self`.
pub unsafe trait Property {
    const TYPE: u32;
}

macro_rules! impl_property {
    ($($ty:ty => $id:ident),* $(,)?) => {
        $(
            // SAFETY: the constant names the matching primitive layout.
            unsafe impl Property for $ty {
                const TYPE: u32 = ffi::$id;
            }
        )*
    };
}

impl_property! {
    bool => ACKEE_PROPERTY_BOOL,
    i32 => ACKEE_PROPERTY_I32,
    i64 => ACKEE_PROPERTY_I64,
    u32 => ACKEE_PROPERTY_U32,
    u64 => ACKEE_PROPERTY_U64,
    f32 => ACKEE_PROPERTY_F32,
    f64 => ACKEE_PROPERTY_F64,
    Vec3 => ACKEE_PROPERTY_VEC3,
    Quat => ACKEE_PROPERTY_QUAT,
}

// glam layouts relied on by the Vec3/Quat property types.
const _: () = {
    assert!(size_of::<Vec3>() == 12);
    assert!(size_of::<Quat>() == 16);
    assert!(size_of::<bool>() == 1);
};

/// Exports the module entry point. Use exactly once per module crate.
///
/// ```ignore
/// ackee::module!("my_game", [Spinner, Health]);
/// ```
#[macro_export]
macro_rules! module {
    ($name:literal, [$($component:ty),* $(,)?]) => {
        /// Entry point called by the Ackee engine after loading this module.
        ///
        /// # Safety
        /// Must only be called by the engine, with a valid API table.
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn ackee_module_init(
            api: *const $crate::ffi::AckeeApi,
        ) -> *const $crate::ffi::AckeeModuleDesc {
            static DESC: ::std::sync::OnceLock<$crate::__private::ModuleDesc> = ::std::sync::OnceLock::new();
            $crate::__private::init_module(api, || {
                DESC.get_or_init(|| {
                    $crate::__private::ModuleDesc::new(
                        ::core::concat!($name, "\0"),
                        $crate::__private::module_edition!(),
                        ::std::vec![$($crate::__private::component_entry::<$component>()),*],
                    )
                })
            })
        }
    };
}

#[doc(hidden)]
pub mod __private {
    use std::ffi::{CStr, c_void};
    use std::panic::{AssertUnwindSafe, catch_unwind};

    pub use ackee_macros::__module_edition as module_edition;
    use ackee_script_api::*;

    use crate::{Behaviour, Component, Context, LogLevel};

    /// An [`AckeeFieldInfo`] that can live in a `const`.
    #[repr(transparent)]
    #[derive(Debug, Clone, Copy)]
    pub struct FieldInfo(AckeeFieldInfo);

    impl FieldInfo {
        pub const fn new(name: &'static CStr, type_: u32, offset: usize) -> Self {
            assert!(offset <= u32::MAX as usize, "property offset too large");
            Self(AckeeFieldInfo {
                name: name.as_ptr(),
                type_,
                offset: offset as u32,
            })
        }
    }

    /// Owns the module description handed to the engine.
    #[derive(Debug)]
    pub struct ModuleDesc {
        desc: AckeeModuleDesc,
        _components: Vec<AckeeComponentInfo>,
        _component_exts: Vec<AckeeComponentExt>,
        _ext: Box<AckeeModuleExt>,
    }

    // SAFETY: the description only points at `'static` data and this struct's own
    // heap buffers, and is never mutated after construction.
    unsafe impl Send for ModuleDesc {}
    // SAFETY: as above.
    unsafe impl Sync for ModuleDesc {}

    /// One component's entries in the module description.
    #[derive(Debug, Clone, Copy)]
    pub struct ComponentEntry {
        pub info: AckeeComponentInfo,
        pub ext: AckeeComponentExt,
    }

    impl ModuleDesc {
        pub fn new(
            name_with_nul: &'static str,
            edition: u32,
            entries: Vec<ComponentEntry>,
        ) -> Self {
            let toolchain = concat!(env!("ACKEE_RUSTC_VERSION"), "\0");
            let components: Vec<AckeeComponentInfo> = entries.iter().map(|e| e.info).collect();
            let component_exts: Vec<AckeeComponentExt> = entries.iter().map(|e| e.ext).collect();
            let ext = Box::new(AckeeModuleExt {
                struct_size: size_of::<AckeeModuleExt>() as u32,
                component_ext_size: size_of::<AckeeComponentExt>() as u32,
                component_ext: component_exts.as_ptr(),
            });
            let desc = AckeeModuleDesc {
                abi_major: ACKEE_API_VERSION_MAJOR,
                abi_minor: ACKEE_API_VERSION_MINOR,
                name: name_with_nul.as_ptr().cast(),
                language: ACKEE_LANGUAGE_RUST,
                language_version: edition,
                toolchain: toolchain.as_ptr().cast(),
                components: components.as_ptr(),
                component_count: u32::try_from(components.len()).expect("too many components"),
                ext: &*ext,
            };
            Self {
                desc,
                _components: components,
                _component_exts: component_exts,
                _ext: ext,
            }
        }
    }

    pub fn init_module(
        api: *const AckeeApi,
        desc: impl FnOnce() -> &'static ModuleDesc,
    ) -> *const AckeeModuleDesc {
        crate::context::set_api(api);
        catch_unwind(AssertUnwindSafe(|| &desc().desc as *const AckeeModuleDesc))
            .unwrap_or(std::ptr::null())
    }

    pub const fn component_info<T: Behaviour>() -> AckeeComponentInfo {
        AckeeComponentInfo {
            name: T::NAME.as_ptr(),
            size: size_of::<T>() as u64,
            align: align_of::<T>() as u64,
            fields: T::FIELDS.as_ptr().cast(),
            field_count: T::FIELDS.len() as u32,
            construct: Some(construct::<T>),
            destruct: Some(destruct::<T>),
            on_begin_play: Some(on_begin_play::<T>),
            on_tick: Some(on_tick::<T>),
            on_end_play: Some(on_end_play::<T>),
        }
    }

    pub const fn component_entry<T: Behaviour>() -> ComponentEntry {
        ComponentEntry {
            info: component_info::<T>(),
            ext: AckeeComponentExt {
                on_fixed_tick: Some(on_fixed_tick::<T>),
            },
        }
    }

    unsafe extern "C" fn on_fixed_tick<T: Behaviour>(
        object: *mut c_void,
        ctx: *const AckeeContext,
        step: f32,
    ) -> AckeeStatus {
        // SAFETY: forwarded engine contract.
        unsafe {
            with_object::<T>(object, ctx, "on_fixed_tick", |this, ctx| {
                this.on_fixed_tick(ctx, step)
            })
        }
    }

    fn guard<T: Component>(callback: &str, f: impl FnOnce()) -> AckeeStatus {
        match catch_unwind(AssertUnwindSafe(f)) {
            Ok(()) => ACKEE_OK,
            Err(payload) => {
                let message = payload
                    .downcast_ref::<&str>()
                    .map(|s| (*s).to_owned())
                    .or_else(|| payload.downcast_ref::<String>().cloned())
                    .unwrap_or_else(|| "non-string panic payload".into());
                let type_name = T::NAME.to_str().unwrap_or("?");
                crate::log(
                    LogLevel::Error,
                    &format!("{type_name}::{callback} panicked: {message}"),
                );
                ACKEE_ERROR
            }
        }
    }

    unsafe extern "C" fn construct<T: Behaviour>(object: *mut c_void) -> AckeeStatus {
        // SAFETY: the engine passes a fresh allocation sized and aligned for `T`.
        guard::<T>("construct", || unsafe {
            object.cast::<T>().write(T::default())
        })
    }

    unsafe extern "C" fn destruct<T: Behaviour>(object: *mut c_void) {
        // SAFETY: the engine passes a live `T` exactly once.
        let _ = guard::<T>("drop", || unsafe { object.cast::<T>().drop_in_place() });
    }

    /// # Safety
    /// `object` must be a live `T` and `ctx` a valid context, both for the duration of the call.
    unsafe fn with_object<T: Behaviour>(
        object: *mut c_void,
        ctx: *const AckeeContext,
        callback: &str,
        f: impl FnOnce(&mut T, &mut Context<'_>),
    ) -> AckeeStatus {
        guard::<T>(callback, || {
            // SAFETY: caller contract; the engine never calls into the same object re-entrantly.
            let (this, raw) = unsafe { (&mut *object.cast::<T>(), &*ctx) };
            // SAFETY: `raw` comes from the engine.
            let mut context = unsafe { Context::from_raw(raw) };
            f(this, &mut context);
        })
    }

    unsafe extern "C" fn on_begin_play<T: Behaviour>(
        object: *mut c_void,
        ctx: *const AckeeContext,
    ) -> AckeeStatus {
        // SAFETY: forwarded engine contract.
        unsafe {
            with_object::<T>(object, ctx, "on_begin_play", |this, ctx| {
                this.on_begin_play(ctx)
            })
        }
    }

    unsafe extern "C" fn on_tick<T: Behaviour>(
        object: *mut c_void,
        ctx: *const AckeeContext,
        dt: f32,
    ) -> AckeeStatus {
        // SAFETY: forwarded engine contract.
        unsafe { with_object::<T>(object, ctx, "on_tick", |this, ctx| this.on_tick(ctx, dt)) }
    }

    unsafe extern "C" fn on_end_play<T: Behaviour>(
        object: *mut c_void,
        ctx: *const AckeeContext,
    ) -> AckeeStatus {
        // SAFETY: forwarded engine contract.
        unsafe {
            with_object::<T>(object, ctx, "on_end_play", |this, ctx| {
                this.on_end_play(ctx)
            })
        }
    }
}
