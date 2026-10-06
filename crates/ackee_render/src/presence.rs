//! Whether a world is drawn at all: the explicit answer to "is this run headless?" (Phase 23,
//! step 4).
//!
//! A world that is drawn has a [`Renderer`] resource, and for a long time code asked for the
//! renderer to find out whether it was headless: the animator a character gets, whether cloth
//! gets a `ClothRenderer`, whether hair simulates on the CPU. That makes "the renderer is
//! busy elsewhere" and "there is no renderer" the same answer, which is the wrong one the
//! moment the renderer's frame half draws on a thread of its own -- a windowed frame would
//! quietly turn into a headless one. So a drawn world carries a marker, [`Drawn`], which is
//! put in with the renderer ([`insert_renderer`]) and stays while the renderer is taken out or
//! lent away, and [`is_headless`] reads the marker and never the renderer. A system that only
//! wants to know whether the world is drawn needs no access to the renderer declared.

use ackee_ecs::World;

#[cfg(not(target_arch = "wasm32"))]
use crate::Renderer;

/// The mark of a world that is drawn (see the docs of the `presence` module).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Drawn;

/// Gives a world its renderer, and marks the world [`Drawn`]. Returns the renderer it had.
///
/// Not on the web, where wgpu's handles are not `Send` and a renderer is no world resource.
#[cfg(not(target_arch = "wasm32"))]
pub fn insert_renderer(world: &mut World, renderer: Renderer) -> Option<Renderer> {
    world.insert_resource(Drawn);
    world.insert_resource(renderer)
}

/// Takes a world's renderer away for good: the world is headless from here on. (To take the
/// renderer out for a moment, remove the resource itself and the world stays drawn.)
#[cfg(not(target_arch = "wasm32"))]
pub fn remove_renderer(world: &mut World) -> Option<Renderer> {
    world.remove_resource::<Drawn>();
    world.remove_resource::<Renderer>()
}

/// Whether `world` is headless: nothing draws it. Reads the [`Drawn`] marker, never the
/// renderer.
///
/// In a debug build, a world that has a renderer but no marker panics here -- a renderer put
/// in some other way than [`insert_renderer`], which would otherwise make every headless test
/// below it take the headless path in silence.
pub fn is_headless(world: &World) -> bool {
    let headless = !world.contains_resource::<Drawn>();
    #[cfg(not(target_arch = "wasm32"))]
    debug_assert!(
        !headless || !world.contains_resource::<Renderer>(),
        "this world has a renderer but is not marked `Drawn`: give a world its renderer with \
         `ackee_render::insert_renderer`"
    );
    headless
}
