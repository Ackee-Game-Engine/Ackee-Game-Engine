//! ABI 1.57: a thermal imager's picture ([ADR 0159](../../../docs/adr/0159-a-thermal-view.md)),
//! the world's [`ThermalView`] resource, which the renderer reads each frame and draws on the Full
//! tier.

use ackee_ecs::World;
use ackee_render::{Renderer, ThermalView};
use ackee_script_api::*;

use crate::api::HostState;

/// Draws the frame as `view`, or with `None` as the light has it. False, leaving it as it was, for
/// a view that is not one; false, with the lit frame, where nothing will draw it: no renderer (a
/// headless run) or a renderer below the Full tier.
pub(crate) fn set_thermal_view(world: &mut World, view: Option<ThermalView>) -> bool {
    let Some(view) = view else {
        world.remove_resource::<ThermalView>();
        return true;
    };
    if !view.is_valid() {
        return false;
    }
    let drawn = world
        .resource::<Renderer>()
        .is_some_and(Renderer::has_thermal_view);
    if !drawn {
        world.remove_resource::<ThermalView>();
        return false;
    }
    world.insert_resource(view);
    true
}

pub(crate) fn thermal_view_set(
    _: &mut HostState,
    world: &mut World,
    view: Option<AckeeThermalView>,
) -> bool {
    set_thermal_view(
        world,
        view.map(|view| ThermalView {
            white_hot: view.white_hot != 0,
            gain: view.gain,
            noise: view.noise,
            resolution: view.resolution,
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_headless_world_has_no_imager_and_nonsense_changes_nothing() {
        let host = crate::ScriptHost::new();
        let mut state = HostState::new(&host);
        let mut world = World::new();
        let view = AckeeThermalView {
            white_hot: 1,
            gain: 1.0,
            noise: 0.2,
            resolution: 0.5,
        };
        assert!(!thermal_view_set(&mut state, &mut world, Some(view)));
        assert!(world.resource::<ThermalView>().is_none());
        let kept = ThermalView::default();
        world.insert_resource(kept);
        let bad = AckeeThermalView { gain: 0.0, ..view };
        assert!(!thermal_view_set(&mut state, &mut world, Some(bad)));
        assert_eq!(world.resource::<ThermalView>(), Some(&kept));
        assert!(thermal_view_set(&mut state, &mut world, None));
        assert!(world.resource::<ThermalView>().is_none());
    }
}
