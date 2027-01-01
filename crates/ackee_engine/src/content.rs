//! What a package of a player's content says of the entities in it (ABI 1.64, ADR 0165).
//!
//! An entity made from one of the game's prefabs is kept as that prefab and what is different about
//! it, so a level a player built is small, is made of the game's own parts wherever it is opened,
//! and gets their later changes. Everything else is kept whole, as a save keeps it.

use std::collections::HashMap;

use ackee_ecs::{Entity, World};
use ackee_scene::format::{EntityDesc, SceneFile};
use ackee_scene::{PrefabSource, SceneEntity, hierarchy};
use ackee_script_host::ScriptHost;

use crate::game::{GameAssets, capture_entity};

/// The folder players' own packages are used from: a prefab there is no part of the game.
const USER: &str = "user/";

/// The prefab an entity was made from, when it is one of the game's.
fn prefab_of(world: &World, entity: Entity) -> Option<String> {
    (world.get::<PrefabSource>(entity).map(|source| &source.0))
        .or_else(|| world.get::<SceneEntity>(entity)?.source.made_from.as_ref())
        .filter(|prefab| !prefab.starts_with(USER))
        .cloned()
}

/// The scene's entities and what hangs from them; `None` where one is not the scene's. `host` is
/// not in the world while a module's callback runs, which is when this is asked.
pub fn capture(world: &World, host: &ScriptHost, entities: &[Entity]) -> Option<Vec<EntityDesc>> {
    let mut capture = Capture {
        world,
        host,
        templates: HashMap::new(),
    };
    (entities.iter())
        .map(|&entity| capture.entity(entity))
        .collect()
}

struct Capture<'a> {
    world: &'a World,
    host: &'a ScriptHost,
    /// The prefabs' files, read once each.
    templates: HashMap<String, Option<EntityDesc>>,
}

impl Capture<'_> {
    fn entity(&mut self, entity: Entity) -> Option<EntityDesc> {
        let saved = capture_entity(self.world, Some(self.host), entity)?;
        let prefab = prefab_of(self.world, entity)
            .and_then(|prefab| Some((self.template(&prefab)?, prefab)));
        let mut desc = match &prefab {
            Some((template, prefab)) => changes(&saved, template, prefab),
            None => saved,
        };
        desc.id = None;
        desc.gate_progress = None;
        desc.children.clear();
        for &child in hierarchy::children(self.world, entity) {
            // A prefab brings its own children; only what was hung from it since is extra.
            if prefab.is_some() && self.world.get::<PrefabSource>(child).is_none() {
                continue;
            }
            desc.children.extend(self.entity(child));
        }
        Some(desc)
    }

    fn template(&mut self, prefab: &str) -> Option<EntityDesc> {
        let world = self.world;
        (self.templates.entry(prefab.to_owned()))
            .or_insert_with(|| {
                let root = &world.resource::<GameAssets>()?.root;
                let scene = SceneFile {
                    entities: vec![EntityDesc {
                        prefab: Some(prefab.to_owned()),
                        ..Default::default()
                    }],
                    ..Default::default()
                };
                scene.resolve_prefabs(root).ok()?.entities.pop()
            })
            .clone()
    }
}

/// An entity as its prefab and what differs: its place, its name, its components' properties, and
/// a gate, snap points, parts and a livery of its own.
fn changes(saved: &EntityDesc, template: &EntityDesc, prefab: &str) -> EntityDesc {
    let mut transform = saved.transform;
    // An instance's scale is over its prefab's.
    for (scale, of) in transform.scale.iter_mut().zip(template.transform.scale) {
        if of != 0.0 {
            *scale /= of;
        }
    }
    let components = (saved.components.iter())
        .filter_map(|component| {
            let of = (template.components.iter()).find(|c| c.type_name == component.type_name);
            let mut component = component.clone();
            if let Some(of) = of {
                (component.properties).retain(|name, value| of.properties.get(name) != Some(value));
            }
            (of.is_none() || !component.properties.is_empty()).then_some(component)
        })
        .collect();
    EntityDesc {
        prefab: Some(prefab.to_owned()),
        name: saved.name.clone().filter(|_| saved.name != template.name),
        transform,
        components,
        assembly: (saved.assembly.clone()).filter(|_| saved.assembly != template.assembly),
        livery: saved
            .livery
            .clone()
            .filter(|_| saved.livery != template.livery),
        gate: saved.gate.filter(|_| saved.gate != template.gate),
        snap_points: (saved.snap_points.clone())
            .filter(|_| saved.snap_points != template.snap_points),
        ..Default::default()
    }
}
