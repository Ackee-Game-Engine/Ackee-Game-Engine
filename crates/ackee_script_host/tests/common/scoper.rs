//! A scope's lens from gameplay code (`Scoper` in the Rust probe, `CppScoper` in the C++ one):
//! ABI 1.55, ADR 0154.

use ackee_ecs::World;
use ackee_reflect::PropertyValue;
use ackee_render::{RenderError, Renderer, ScopeView, Tier};
use ackee_scene::Transform;
use ackee_script_host::ScriptHost;

/// Gives the world a headless renderer on the Full tier, which draws a lens. False (with a
/// message) where there is no GPU, unless `ACKEE_REQUIRE_GPU=1`, or no Full tier.
pub fn scope_world(world: &mut World) -> bool {
    let renderer = match pollster::block_on(Renderer::headless(64, 64)) {
        Ok(renderer) => renderer,
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            return false;
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    };
    if renderer.caps().tier != Tier::Full {
        eprintln!("skipping: the GPU has no Full tier, which draws the lens");
        return false;
    }
    ackee_render::insert_renderer(world, renderer);
    true
}

/// Raises a 6x scope, tries one with no radius, switches to a 4x one and lowers it, and checks
/// what the probe was answered and what the world was left with. `drawn`: the world has a
/// renderer that draws a lens ([`scope_world`]); otherwise it is headless, and no lens is shown.
pub fn check_scoper(host: &mut ScriptHost, world: &mut World, type_name: &str, drawn: bool) {
    let entity = world.spawn_bundle(Transform::default());
    host.add_script(world, entity, type_name).unwrap();
    let get = |host: &ScriptHost, world: &World, name: &str| {
        host.get_property(world, entity, type_name, name)
    };
    let yes = |b: bool| Some(PropertyValue::Bool(b));

    host.call_function(world, entity, type_name, "raise", &[])
        .unwrap_or_else(|error| panic!("{type_name}.raise: {error}"));
    assert_eq!(get(host, world, "has_scope"), yes(true), "{type_name}");
    assert_eq!(get(host, world, "raised"), yes(drawn), "{type_name}");
    assert_eq!(get(host, world, "no_radius"), yes(false), "{type_name}");
    assert_eq!(get(host, world, "switched"), yes(drawn), "{type_name}");
    let four = ScopeView {
        fov_degrees: 75.0 / 4.0,
        center: ackee_core::math::Vec2::new(0.7, 0.4),
        radius: 0.25,
        feather: 0.0,
    };
    assert_eq!(
        world.resource::<ScopeView>(),
        drawn.then_some(&four),
        "{type_name}: the last lens set, or none where nothing draws it"
    );

    host.call_function(world, entity, type_name, "lower", &[])
        .unwrap_or_else(|error| panic!("{type_name}.lower: {error}"));
    assert_eq!(get(host, world, "lowered"), yes(true), "{type_name}");
    assert!(world.resource::<ScopeView>().is_none(), "{type_name}");
}
