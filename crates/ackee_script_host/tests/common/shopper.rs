//! In-app purchases from gameplay code (`Shopper` in the Rust probe, `CppShopper` in the C++ one):
//! Phase 100A25.

use ackee_ecs::World;
use ackee_platform_services::purchases::Store;
use ackee_reflect::PropertyValue;
use ackee_scene::Transform;
use ackee_script_host::ScriptHost;

/// Browses, buys and restores on the null backend and on a test store, and checks what the probe
/// heard.
pub fn check_shopper(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    world.remove_resource::<Store>();
    let entity = world.spawn_bundle(Transform::default());
    host.add_script(world, entity, type_name).unwrap();
    let mut does = |world: &mut World, function: &str, product: Option<&str>, expect: &[&str]| {
        let args: Vec<_> = product
            .iter()
            .map(|p| PropertyValue::String((*p).into()))
            .collect();
        host.call_function(world, entity, type_name, function, &args)
            .unwrap_or_else(|error| panic!("{type_name}.{function}: {error}"));
        let heard = host.get_property(world, entity, type_name, "heard");
        let expected: String = expect.iter().map(|line| format!("{line}\n")).collect();
        let what = format!("{type_name}.{function} {product:?}");
        assert_eq!(heard, Some(PropertyValue::String(expected)), "{what}");
        let asked = host.get_property(world, entity, type_name, "asked");
        let given = i32::from(product != Some(""));
        assert_eq!(asked, Some(PropertyValue::I32(given)), "{what}");
    };

    // No store: nothing is for sale, nothing is owned, and every question is answered.
    does(world, "browse", None, &["products end"]);
    does(world, "buy", Some("coins"), &["unavailable coins"]);
    does(world, "buy", Some(""), &[]);
    does(world, "restore", None, &["restore end"]);

    world.insert_resource(Store::test("remove_ads, coins:consumable"));
    does(
        world,
        "browse",
        None,
        &[
            "product remove_ads 0 remove ads $0.99",
            "product coins 1 coins $0.99",
            "products end",
        ],
    );
    does(world, "buy", Some("coins"), &["purchased coins test-1"]);
    does(
        world,
        "buy",
        Some("remove_ads"),
        &["purchased remove_ads test-2"],
    );
    does(
        world,
        "buy",
        Some("remove_ads"),
        &["failed remove_ads already owned"],
    );
    does(world, "buy", Some("nothing"), &["unavailable nothing"]);
    // What is used up is not restored.
    does(
        world,
        "restore",
        None,
        &["restored remove_ads", "restore end"],
    );
    world.remove_resource::<Store>();
}
