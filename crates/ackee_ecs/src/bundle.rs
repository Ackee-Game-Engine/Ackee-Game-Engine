//! Bundles: groups of components inserted together when spawning.

use std::mem::ManuallyDrop;

use crate::component::{Component, ComponentId};
use crate::world::World;

/// A single component or a (possibly nested) tuple of components.
///
/// # Safety
/// `take_components` must call `f` exactly once per id pushed by
/// `register_components`, in the same order, each time with a pointer to a
/// valid value of that component type whose ownership is handed to `f`.
pub unsafe trait Bundle: Send + Sync + 'static {
    fn register_components(world: &mut World, ids: &mut Vec<ComponentId>);
    fn take_components(self, f: &mut dyn FnMut(*const u8));
}

// SAFETY: registers exactly one id and hands over exactly one value of type T.
unsafe impl<T: Component> Bundle for T {
    fn register_components(world: &mut World, ids: &mut Vec<ComponentId>) {
        ids.push(world.register_component::<T>());
    }

    fn take_components(self, f: &mut dyn FnMut(*const u8)) {
        // The value's bytes are moved out by `f`; ManuallyDrop prevents a second drop.
        let value = ManuallyDrop::new(self);
        f((&*value as *const T).cast());
    }
}

macro_rules! impl_bundle_for_tuple {
    ($($name:ident),*) => {
        // SAFETY: delegates to each element in order, so ids and values line up.
        unsafe impl<$($name: Bundle),*> Bundle for ($($name,)*) {
            #[allow(unused_variables)]
            fn register_components(world: &mut World, ids: &mut Vec<ComponentId>) {
                $($name::register_components(world, ids);)*
            }

            #[allow(unused_variables, non_snake_case)]
            fn take_components(self, f: &mut dyn FnMut(*const u8)) {
                let ($($name,)*) = self;
                $($name.take_components(f);)*
            }
        }
    };
}

impl_bundle_for_tuple!();
impl_bundle_for_tuple!(A);
impl_bundle_for_tuple!(A, B);
impl_bundle_for_tuple!(A, B, C);
impl_bundle_for_tuple!(A, B, C, D);
impl_bundle_for_tuple!(A, B, C, D, E);
impl_bundle_for_tuple!(A, B, C, D, E, F);
impl_bundle_for_tuple!(A, B, C, D, E, F, G);
impl_bundle_for_tuple!(A, B, C, D, E, F, G, H);
