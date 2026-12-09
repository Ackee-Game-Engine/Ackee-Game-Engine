//! ABI 1.55: a scope's lens ([ADR 0154](../../../docs/adr/0154-a-scope-view.md)), the world's
//! [`ScopeView`] resource, which the renderer reads each frame and draws on the Full tier.

use ackee_core::math::Vec2;
use ackee_ecs::World;
use ackee_render::{Renderer, ScopeView};
use ackee_script_api::*;

use crate::api::HostState;

/// The lens a module asked for, as the renderer takes it.
pub(crate) fn from_abi(view: &AckeeScopeView) -> ScopeView {
    ScopeView {
        fov_degrees: view.fov_degrees,
        center: Vec2::new(view.center.x, view.center.y),
        radius: view.radius,
        feather: view.feather,
    }
}

/// Shows `view`, or with `None` takes the lens away. False, leaving the lens as it was, for a
/// view that is not one; false, with no lens, where nothing will draw it: no renderer (a
/// headless run) or a renderer below the Full tier.
pub(crate) fn set_scope_view(world: &mut World, view: Option<ScopeView>) -> bool {
    let Some(view) = view else {
        world.remove_resource::<ScopeView>();
        return true;
    };
    if !view.is_valid() {
        return false;
    }
    let drawn = world
        .resource::<Renderer>()
        .is_some_and(Renderer::has_scope_view);
    if !drawn {
        world.remove_resource::<ScopeView>();
        return false;
    }
    world.insert_resource(view);
    true
}

pub(crate) fn scope_view_set(
    _: &mut HostState,
    world: &mut World,
    view: Option<AckeeScopeView>,
) -> bool {
    set_scope_view(world, view.as_ref().map(from_abi))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(world: &mut World, view: Option<AckeeScopeView>) -> bool {
        let host = crate::ScriptHost::new();
        let mut state = HostState::new(&host);
        scope_view_set(&mut state, world, view)
    }

    /// A 6x scope on a 75 degree camera, in the middle of the screen.
    fn six_times() -> AckeeScopeView {
        AckeeScopeView {
            fov_degrees: 75.0 / 6.0,
            center: AckeeVec2 { x: 0.5, y: 0.5 },
            radius: 0.3,
            feather: 0.05,
        }
    }

    /// A world with a headless renderer on `tier`; `None` where there is no GPU or the tier
    /// cannot be had.
    fn world_with_renderer(tier: ackee_render::Tier) -> Option<World> {
        let mut renderer = match pollster::block_on(Renderer::headless(192, 128)) {
            Ok(renderer) => renderer,
            Err(ackee_render::RenderError::NoAdapter(e))
                if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() =>
            {
                eprintln!("skipping GPU test: no adapter available ({e})");
                return None;
            }
            Err(e) => panic!("failed to create headless renderer: {e}"),
        };
        if renderer.caps().tier != tier
            && let Err(message) = renderer.set_tier(tier)
        {
            eprintln!("skipping {tier:?}: {message}");
            return None;
        }
        let mut world = World::new();
        ackee_render::insert_renderer(&mut world, renderer);
        Some(world)
    }

    #[test]
    fn the_lens_is_the_view_asked_for() {
        let view = from_abi(&six_times());
        assert_eq!(view.fov_degrees, 12.5);
        assert_eq!(view.center, Vec2::new(0.5, 0.5));
        assert_eq!(view.radius, 0.3);
        assert_eq!(view.feather, 0.05);
    }

    #[test]
    fn a_headless_world_has_no_lens() {
        let mut world = World::new();
        assert!(!call(&mut world, Some(six_times())), "nothing draws it");
        assert!(world.resource::<ScopeView>().is_none());
        // A lens left from before the renderer went goes too.
        world.insert_resource(from_abi(&six_times()));
        assert!(!call(&mut world, Some(six_times())));
        assert!(world.resource::<ScopeView>().is_none());
        assert!(call(&mut world, None), "off is off, drawn or not");
    }

    #[test]
    fn a_view_that_is_not_one_is_refused_and_changes_nothing() {
        let mut world = World::new();
        let kept = from_abi(&six_times());
        world.insert_resource(kept);
        let refused = [
            AckeeScopeView {
                fov_degrees: 0.0,
                ..six_times()
            },
            AckeeScopeView {
                fov_degrees: 180.0,
                ..six_times()
            },
            AckeeScopeView {
                fov_degrees: f32::NAN,
                ..six_times()
            },
            AckeeScopeView {
                radius: 0.0,
                ..six_times()
            },
            AckeeScopeView {
                radius: -0.2,
                ..six_times()
            },
            AckeeScopeView {
                center: AckeeVec2 {
                    x: f32::INFINITY,
                    y: 0.5,
                },
                ..six_times()
            },
            AckeeScopeView {
                feather: f32::NAN,
                ..six_times()
            },
        ];
        for view in refused {
            assert!(!call(&mut world, Some(view)), "{view:?}");
            assert_eq!(world.resource::<ScopeView>(), Some(&kept), "{view:?}");
        }
    }

    #[test]
    fn the_full_tier_draws_the_lens_until_it_is_taken_away() {
        let Some(mut world) = world_with_renderer(ackee_render::Tier::Full) else {
            return;
        };
        assert!(call(&mut world, Some(six_times())));
        assert_eq!(world.resource::<ScopeView>(), Some(&from_abi(&six_times())));
        // A 4x scope off to the right, with a hard edge, in its place.
        let four = AckeeScopeView {
            fov_degrees: 75.0 / 4.0,
            center: AckeeVec2 { x: 0.7, y: 0.4 },
            radius: 0.25,
            feather: 0.0,
        };
        assert!(call(&mut world, Some(four)));
        assert_eq!(world.resource::<ScopeView>(), Some(&from_abi(&four)));
        // A centre off the screen is still a lens.
        let off = AckeeScopeView {
            center: AckeeVec2 { x: -0.5, y: 1.5 },
            ..four
        };
        assert!(call(&mut world, Some(off)));
        assert!(!call(
            &mut world,
            Some(AckeeScopeView {
                radius: 0.0,
                ..four
            })
        ));
        assert_eq!(world.resource::<ScopeView>(), Some(&from_abi(&off)));
        assert!(call(&mut world, None));
        assert!(world.resource::<ScopeView>().is_none());
        assert!(call(&mut world, None), "and off again");
    }

    #[test]
    fn the_downlevel_tier_draws_no_lens() {
        let Some(mut world) = world_with_renderer(ackee_render::Tier::Downlevel) else {
            return;
        };
        world.insert_resource(from_abi(&six_times()));
        assert!(!call(&mut world, Some(six_times())));
        assert!(world.resource::<ScopeView>().is_none());
        assert!(call(&mut world, None));
    }
}
