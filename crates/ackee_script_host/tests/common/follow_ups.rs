//! The ABI 1.49 checks both probes run: every call the phases since 1.44 left for one, made
//! from gameplay code (`check_follow_ups`), and the components a module's components say they
//! require (`check_declared_requirements`, Phase 66a).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ackee_ecs::{Component, ComponentId, Entity, RequireFn, World};
use ackee_platform::{AxisDirection, Binding, InputMap, KeyCode, PadAxis};
use ackee_platform_services::Services;
use ackee_reflect::PropertyValue;
use ackee_scene::render_extras::ImpostorDesc;
use ackee_scene::ui::{AccessibleWidget, UiCanvas, WorldCanvas};
use ackee_scene::{AudioRequest, EngineRequests, SaveDir, SkyRequest, Transform};
use ackee_script_api::ACKEE_ROLE_SLIDER;
use ackee_script_host::{CrowdMember, ReactivityApi, RenderExtrasApi, ScriptHost};

/// A crowd-drawing bridge that answers for one crowd and writes down what it is asked.
#[derive(Debug, Clone)]
struct Extras {
    calls: Arc<Mutex<Vec<String>>>,
    crowd: Entity,
}

impl Extras {
    fn note(&self, call: String) {
        self.calls.lock().unwrap().push(call);
    }
}

impl RenderExtrasApi for Extras {
    fn member_count(&self, _: &World, _: Entity) -> u32 {
        0
    }
    fn member(&self, _: &World, _: Entity, _: u32) -> Option<CrowdMember> {
        None
    }
    fn set_member(&self, _: &mut World, _: Entity, _: u32, _: CrowdMember) -> bool {
        false
    }
    fn add_member(&self, _: &mut World, _: Entity, _: CrowdMember) -> Option<u32> {
        None
    }
    fn play(&self, _: &mut World, _: Entity, _: u32, _: &str, _: f32, _: f32) -> bool {
        false
    }
    fn post_set(&self, _: &mut World, _: &str, _: &str, _: [f32; 4]) -> bool {
        false
    }
    fn post_get(&self, _: &World, _: &str, _: &str) -> Option<[f32; 4]> {
        None
    }
    fn post_enable(&self, _: &mut World, _: &str, _: bool) -> bool {
        false
    }
    fn crowd_bands(&self, _: &World, entity: Entity) -> Option<[f32; 3]> {
        (entity == self.crowd).then_some([20.0, 50.0, 300.0])
    }
    fn set_crowd_bands(&self, _: &mut World, entity: Entity, bands: [f32; 3]) -> bool {
        self.note(format!("bands {bands:?}"));
        entity == self.crowd
    }
    fn set_impostor(&self, _: &mut World, entity: Entity, impostor: ImpostorDesc) -> bool {
        self.note(format!(
            "impostor {} {} {} {} {} {}",
            impostor.distance,
            impostor.fade,
            impostor.frames,
            impostor.resolution,
            impostor.hemisphere,
            impostor.shadows
        ));
        entity == self.crowd
    }
    fn clear_impostor(&self, _: &mut World, entity: Entity) -> bool {
        self.note("clear".to_owned());
        entity == self.crowd
    }
    fn particles(&self, _: &World, entity: Entity) -> Option<(u32, u64)> {
        (entity == self.crowd).then_some((42, 0x1234_5678_9abc_def0))
    }
}

/// What [`follow_ups_world`] set up, for [`check_follow_ups_world`] to look at.
#[derive(Debug, Clone)]
pub struct FollowUpsWorld {
    calls: Arc<Mutex<Vec<String>>>,
    saves: PathBuf,
}

/// The world every ABI 1.49 probe runs in: the engine's own bridges for host migration and the
/// lens drops, a recording one answering for `crowd` as a crowd, a save slot with a backup, a
/// store that is off and an input map with a jump.
pub fn follow_ups_world(
    host: &mut ScriptHost,
    world: &mut World,
    crowd: Entity,
    label: &str,
) -> FollowUpsWorld {
    ackee_engine::connection_api::install(host);
    ackee_engine::weather::install(host);
    let extras = Extras {
        calls: Arc::default(),
        crowd,
    };
    host.set_render_extras_api(Some(Box::new(extras.clone())));
    let saves = super::workspace_root()
        .join("target/ackee-test-scratch/follow_ups")
        .join(label.replace('.', "_"));
    let _ = std::fs::remove_dir_all(&saves);
    std::fs::create_dir_all(&saves).unwrap();
    std::fs::write(saves.join("slot1.ron"), "save").unwrap();
    std::fs::write(saves.join("slot1.ron.bak"), "backup").unwrap();
    world.insert_resource(SaveDir(saves.clone()));
    world.insert_resource(Services::null("no store for this test"));
    world.insert_resource(
        ron::from_str::<InputMap>(r#"(actions: { "Jump": [Key(Space)] })"#).unwrap(),
    );
    FollowUpsWorld {
        calls: extras.calls,
        saves,
    }
}

/// What every ABI 1.49 probe leaves in the world, from any language: the setting kept, the
/// slot gone, the sky's and the mix's requests, the lens drops off, the jump rebound, the
/// widget described, the canvas depth-tested and the crowd's calls.
pub fn check_follow_ups_world(
    host: &mut ScriptHost,
    world: &mut World,
    canvas: Entity,
    label: &str,
    set_up: &FollowUpsWorld,
) {
    assert!(
        world
            .resource::<ackee_net::NetConfig>()
            .is_some_and(|config| config.host_migration),
        "{label}: the setting is kept for the next relay session"
    );
    assert!(
        !set_up.saves.join("slot1.ron").exists() && !set_up.saves.join("slot1.ron.bak").exists(),
        "{label}: the slot and its backup are gone"
    );
    let requests = world.resource::<EngineRequests>().unwrap();
    assert_eq!(
        requests.sky,
        [
            SkyRequest::ImageWeight(0.25),
            SkyRequest::Night {
                milky_way: 2.0,
                moon_phase: true
            }
        ],
        "{label}"
    );
    assert_eq!(
        requests.audio,
        [
            AudioRequest::BusEq {
                bus: ackee_script_api::ACKEE_BUS_MUSIC as u8,
                band: 1,
                eq: [3000.0, -6.0, 1.4],
                seconds: 0.5
            },
            AudioRequest::VoiceEq {
                handle: 7,
                band: 2,
                eq: [8000.0, 3.0, 0.7],
                seconds: 0.0
            },
        ],
        "{label}"
    );
    assert!(!ackee_engine::weather_map::lens_drops_enabled(world));
    let map = world.resource::<InputMap>().unwrap();
    assert_eq!(
        map.action_bindings(None, "Jump"),
        [
            Binding::Key(KeyCode::ArrowUp),
            Binding::PadAxis {
                axis: PadAxis::LeftStickY,
                direction: AxisDirection::Negative,
                threshold: 0.25
            }
        ],
        "{label}: a refused binding changes nothing"
    );
    assert_eq!(
        world.resource::<UiCanvas>().unwrap().accessible,
        [AccessibleWidget {
            role: ACKEE_ROLE_SLIDER,
            label: "Volume: 80%".to_owned(),
            focused: true
        }]
    );
    assert!(world.get::<WorldCanvas>(canvas).unwrap().depth_test);
    assert_eq!(
        *set_up.calls.lock().unwrap(),
        [
            "bands [10.0, 40.0, 0.0]",
            "impostor 60 6 8 128 true true",
            "clear"
        ],
        "{label}: refused bands never reach the engine"
    );
    host.set_render_extras_api(None);
    world.remove_resource::<EngineRequests>();
}

/// `type_name`'s `play` makes every ABI 1.49 call; both probes must report the same and leave
/// the same world ([`check_follow_ups_world`]).
pub fn check_follow_ups(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    let crowd = world.spawn_bundle((Transform::default(),));
    let set_up = follow_ups_world(host, world, crowd, type_name);
    let canvas = world.spawn_bundle((Transform::default(),));
    world.insert(canvas, WorldCanvas::default()).unwrap();

    let entity = world.spawn_bundle((Transform::default(),));
    host.add_script(world, entity, type_name).unwrap();
    host.call_function(
        world,
        entity,
        type_name,
        "play",
        &[
            PropertyValue::Entity(crowd.to_bits()),
            PropertyValue::Entity(canvas.to_bits()),
        ],
    )
    .unwrap_or_else(|error| panic!("{type_name}.play: {error}"));
    let get = |name: &str| {
        host.get_property(world, entity, type_name, name)
            .unwrap_or_else(|| panic!("{type_name}.{name} missing"))
    };
    let expected = [
        ("migration_took", PropertyValue::Bool(false)),
        ("migration_on", PropertyValue::Bool(true)),
        (
            "reason_length",
            PropertyValue::I32("no store for this test".len() as i32),
        ),
        ("deleted", PropertyValue::Bool(true)),
        ("deleted_again", PropertyValue::Bool(false)),
        ("bus_eq", PropertyValue::Bool(true)),
        ("sound_eq", PropertyValue::Bool(true)),
        ("silent_eq", PropertyValue::Bool(false)),
        ("lens_before", PropertyValue::Bool(true)),
        ("lens_after", PropertyValue::Bool(false)),
        ("bindings_before", PropertyValue::I32(1)),
        ("first_is_space", PropertyValue::Bool(true)),
        ("bound", PropertyValue::Bool(true)),
        ("bindings_after", PropertyValue::I32(2)),
        ("axis_threshold", PropertyValue::F32(0.25)),
        ("other_key_refused", PropertyValue::Bool(true)),
        ("depth_set", PropertyValue::Bool(true)),
        ("no_canvas", PropertyValue::Bool(true)),
        ("near_band", PropertyValue::F32(20.0)),
        ("mid", PropertyValue::F32(50.0)),
        ("cull", PropertyValue::F32(300.0)),
        ("bands_set", PropertyValue::Bool(true)),
        ("bands_refused", PropertyValue::Bool(true)),
        ("impostor_set", PropertyValue::Bool(true)),
        ("impostor_cleared", PropertyValue::Bool(true)),
        ("particles", PropertyValue::I32(42)),
        ("hash_matches", PropertyValue::Bool(true)),
    ];
    for (name, value) in expected {
        assert_eq!(get(name), value, "{type_name}.{name}");
    }
    check_follow_ups_world(host, world, canvas, type_name, &set_up);
}

/// An engine component a declared requirement adds with its defaults.
#[derive(Debug, Default, PartialEq)]
pub struct Shield;
impl Component for Shield {}

/// A bridge that knows `Shield`.
#[derive(Debug, Clone, Default)]
struct Shields;

impl ReactivityApi for Shields {
    fn component(&self, world: &mut World, name: &str) -> Option<ComponentId> {
        (name == "Shield").then(|| world.register_component::<Shield>())
    }
    fn inserter(&self, name: &str) -> Option<RequireFn> {
        (name == "Shield").then(|| {
            let insert: RequireFn = Arc::new(|world: &mut World, entity: Entity| {
                let _ = world.insert(entity, Shield);
            });
            insert
        })
    }
}

/// A graph component of the module `later`, whose asset says it requires `requires`.
fn wanted(requires: &str) -> String {
    format!(
        "(\n    version: 1,\n    kind: Component,\n    variables: [(name: \"ticks\", type: \"i32\")],\n    requires: [{requires}],\n)\n"
    )
}

/// Loads `module` (built from either probe, named `prefix` with the components `patient`,
/// `medic` and `waiter`) and checks what its components declare they require: met at load
/// (another of its components, and an engine component through the bridge), pending until the
/// module `later` loads (a graph component that itself requires `Shield`), read again when
/// `later` hot-reloads with no requirements, and ended with the modules.
pub fn check_declared_requirements(
    module: &Path,
    prefix: &str,
    [patient, medic, waiter]: [&str; 3],
) {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.set_reactivity_api(Some(Box::new(Shields)));
    host.load_module(&mut world, module).unwrap();
    let (patient, medic, waiter) = (
        format!("{prefix}.{patient}"),
        format!("{prefix}.{medic}"),
        format!("{prefix}.{waiter}"),
    );
    let declared: Vec<_> = host
        .declared_requirements()
        .into_iter()
        .filter(|(component, ..)| [&patient, &waiter].contains(&component))
        .collect();
    let short_medic = medic.rsplit('.').next().unwrap().to_owned();
    assert_eq!(
        declared,
        [
            (patient.clone(), short_medic, true),
            (patient.clone(), "Shield".to_owned(), true),
            (waiter.clone(), "later.Wanted".to_owned(), false),
        ],
        "{prefix}: what the module declared, in order"
    );
    let shield = world.register_component::<Shield>();

    // A patient brings its medic and a shield, at once.
    let entity = world.spawn_bundle((Transform::default(),));
    host.add_script(&mut world, entity, &patient).unwrap();
    assert!(
        host.get_property(&world, entity, &medic, "visits")
            .is_some()
    );
    assert!(world.has::<Shield>(entity));

    // A waiter brings nothing until `later` loads.
    let alone = world.spawn_bundle((Transform::default(),));
    host.add_script(&mut world, alone, &waiter).unwrap();
    assert!(
        host.get_property(&world, alone, "later.Wanted", "ticks")
            .is_none()
    );
    let dir = super::workspace_root()
        .join("target/ackee-test-graphs")
        .join(format!("later-{prefix}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("Wanted.graph.ron"), wanted("\"Shield\"")).unwrap();
    let later = host.load_graph_module(&mut world, "later", &dir).unwrap();
    assert!(
        host.declared_requirements()
            .iter()
            .all(|(component, _, met)| *met || component == &patient),
        "{prefix}: the waiter's requirement is met once `later` loads"
    );
    let served = world.spawn_bundle((Transform::default(),));
    host.add_script(&mut world, served, &waiter).unwrap();
    assert!(
        host.get_property(&world, served, "later.Wanted", "ticks")
            .is_some()
    );
    assert!(world.has::<Shield>(served), "the graph's own requirement");

    // `later` reloads requiring nothing: its requirement ends, the waiter's stays.
    std::fs::write(dir.join("Wanted.graph.ron"), wanted("")).unwrap();
    host.reload_module(&mut world, later).unwrap();
    assert!(
        !host
            .declared_requirements()
            .iter()
            .any(|(component, ..)| component == "later.Wanted")
    );
    let bare = world.spawn_bundle((Transform::default(),));
    host.add_script(&mut world, bare, "later.Wanted").unwrap();
    assert!(!world.has::<Shield>(bare));
    let again = world.spawn_bundle((Transform::default(),));
    host.add_script(&mut world, again, &waiter).unwrap();
    assert!(
        host.get_property(&world, again, "later.Wanted", "ticks")
            .is_some()
    );

    // And everything ends with the modules.
    let patient_id = host.component_id(&patient).unwrap();
    let waiter_id = host.component_id(&waiter).unwrap();
    assert_eq!(world.requirements(patient_id).len(), 2);
    assert!(!world.entities_with(shield).is_empty());
    host.unload_all(&mut world);
    assert!(host.declared_requirements().is_empty());
    assert!(world.requirements(patient_id).is_empty());
    assert!(world.requirements(waiter_id).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}
