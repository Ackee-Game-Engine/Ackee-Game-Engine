//! Editing prefab instances: turning an edited, fully resolved entity back into the
//! instance's overrides.

use std::path::{Path, PathBuf};

use ackee_engine::ecs::Entity;
use ackee_engine::scene::format::{
    ComponentDesc, EntityDesc, SceneError, SceneFile, TransformDesc,
};

use crate::editor::Editor;
use crate::history::{self, Edit};

/// Resolves an entity's prefab chain (a copy of `entity` when it has no prefab).
pub fn resolve(entity: &EntityDesc, asset_root: &Path) -> Result<EntityDesc, SceneError> {
    let single = SceneFile {
        entities: vec![entity.clone()],
        ..Default::default()
    };
    Ok(single
        .resolve_prefabs(asset_root)?
        .entities
        .pop()
        .expect("one entity in, one out"))
}

/// The resolved template of a prefab instance: what the instance looks like with no
/// overrides (and identity placement).
pub fn template(
    instance: &EntityDesc,
    asset_root: &Path,
) -> Result<Option<EntityDesc>, SceneError> {
    let Some(prefab) = &instance.prefab else {
        return Ok(None);
    };
    let bare = EntityDesc {
        prefab: Some(prefab.clone()),
        ..Default::default()
    };
    resolve(&bare, asset_root).map(Some)
}

/// The instance description that resolves to `edited` on top of `template` (from
/// [`template`]). Fields equal to the template are inherited rather than overridden.
///
/// A prefab instance cannot remove what its prefab defines: if `edited` lacks a mesh or a
/// component that the template has, the template's is kept.
pub fn instance_overrides(template: &EntityDesc, prefab: &str, edited: &EntityDesc) -> EntityDesc {
    fn differs<T: Clone + PartialEq>(template: &Option<T>, edited: &Option<T>) -> Option<T> {
        if template == edited {
            None
        } else {
            edited.clone()
        }
    }

    let mut transform = edited.transform;
    transform.scale = std::array::from_fn(|i| {
        let prefab_scale = template.transform.scale[i];
        if prefab_scale.abs() > f32::EPSILON {
            edited.transform.scale[i] / prefab_scale
        } else {
            edited.transform.scale[i]
        }
    });

    let components = edited
        .components
        .iter()
        .filter_map(|component| {
            let Some(inherited) = template
                .components
                .iter()
                .find(|c| c.type_name == component.type_name)
            else {
                return Some(component.clone());
            };
            let properties: std::collections::BTreeMap<_, _> = component
                .properties
                .iter()
                .filter(|(key, value)| inherited.properties.get(*key) != Some(*value))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            (!properties.is_empty()).then(|| ComponentDesc {
                type_name: component.type_name.clone(),
                properties,
            })
        })
        .collect();

    EntityDesc {
        id: edited.id,
        level: edited.level,
        name: differs(&template.name, &edited.name),
        prefab: Some(prefab.to_owned()),
        transform,
        mesh: differs(&template.mesh, &edited.mesh),
        material: differs(&template.material, &edited.material),
        camera: differs(&template.camera, &edited.camera),
        directional_light: differs(&template.directional_light, &edited.directional_light),
        point_light: differs(&template.point_light, &edited.point_light),
        spot_light: differs(&template.spot_light, &edited.spot_light),
        rect_light: differs(&template.rect_light, &edited.rect_light),
        disc_light: differs(&template.disc_light, &edited.disc_light),
        light_probes: differs(&template.light_probes, &edited.light_probes),
        reflection_probe: differs(&template.reflection_probe, &edited.reflection_probe),
        planar_reflection: differs(&template.planar_reflection, &edited.planar_reflection),
        render_volume: differs(&template.render_volume, &edited.render_volume),
        sky_atmosphere: differs(&template.sky_atmosphere, &edited.sky_atmosphere),
        fog_volume: differs(&template.fog_volume, &edited.fog_volume),
        decal: differs(&template.decal, &edited.decal),
        terrain: differs(&template.terrain, &edited.terrain),
        streaming_source: differs(&template.streaming_source, &edited.streaming_source),
        rigid_body: differs(&template.rigid_body, &edited.rigid_body),
        collider: differs(&template.collider, &edited.collider),
        joint: differs(&template.joint, &edited.joint),
        character_controller: differs(&template.character_controller, &edited.character_controller),
        sprite: differs(&template.sprite, &edited.sprite),
        camera_2d: differs(&template.camera_2d, &edited.camera_2d),
        particles: differs(&template.particles, &edited.particles),
        effect: differs(&template.effect, &edited.effect),
        trail: differs(&template.trail, &edited.trail),
        property_animation: differs(&template.property_animation, &edited.property_animation),
        animator: differs(&template.animator, &edited.animator),
        character: differs(&template.character, &edited.character),
        hair: differs(&template.hair, &edited.hair),
        cloth: differs(&template.cloth, &edited.cloth),
        socket: differs(&template.socket, &edited.socket),
        ragdoll: differs(&template.ragdoll, &edited.ragdoll),
        replicated: differs(&template.replicated, &edited.replicated),
        wind_zone: differs(&template.wind_zone, &edited.wind_zone),
        nav_link: differs(&template.nav_link, &edited.nav_link),
        nav_area: differs(&template.nav_area, &edited.nav_area),
        reverb_zone: differs(&template.reverb_zone, &edited.reverb_zone),
        streaming_volume: differs(&template.streaming_volume, &edited.streaming_volume),
        blackboard: differs(&template.blackboard, &edited.blackboard),
        behaviour: differs(&template.behaviour, &edited.behaviour),
        perception: differs(&template.perception, &edited.perception),
        perceivable: differs(&template.perceivable, &edited.perceivable),
        vehicle: differs(&template.vehicle, &edited.vehicle),
        traffic: differs(&template.traffic, &edited.traffic),
        gate: differs(&template.gate, &edited.gate),
        gate_progress: differs(&template.gate_progress, &edited.gate_progress),
        snap_points: differs(&template.snap_points, &edited.snap_points),
        road_network: differs(&template.road_network, &edited.road_network),
        driving_line: differs(&template.driving_line, &edited.driving_line),
        driver_agent: differs(&template.driver_agent, &edited.driver_agent),
        deformable: differs(&template.deformable, &edited.deformable),
        assembly: differs(&template.assembly, &edited.assembly),
        livery: differs(&template.livery, &edited.livery),
        made_from: None,
        water_body: differs(&template.water_body, &edited.water_body),
        buoyancy: differs(&template.buoyancy, &edited.buoyancy),
        swimmer: differs(&template.swimmer, &edited.swimmer),
        weather_volume: differs(&template.weather_volume, &edited.weather_volume),
        storm_cell: differs(&template.storm_cell, &edited.storm_cell),
        wind_motor: differs(&template.wind_motor, &edited.wind_motor),
        tags: differs(&template.tags, &edited.tags),
        attributes: differs(&template.attributes, &edited.attributes),
        smart_object: differs(&template.smart_object, &edited.smart_object),
        state_machine: differs(&template.state_machine, &edited.state_machine),
        abilities: differs(&template.abilities, &edited.abilities),
        camera_rig: differs(&template.camera_rig, &edited.camera_rig),
        cine_camera: differs(&template.cine_camera, &edited.cine_camera),
        pawn: differs(&template.pawn, &edited.pawn),
        room: differs(&template.room, &edited.room),
        portal: differs(&template.portal, &edited.portal),
        tilemap: differs(&template.tilemap, &edited.tilemap),
        physics_2d: differs(&template.physics_2d, &edited.physics_2d),
        light_2d: differs(&template.light_2d, &edited.light_2d),
        skeleton_2d: differs(&template.skeleton_2d, &edited.skeleton_2d),
        world_canvas: differs(&template.world_canvas, &edited.world_canvas),
        destructible: differs(&template.destructible, &edited.destructible),
        soft_body: differs(&template.soft_body, &edited.soft_body),
        lens_flare: differs(&template.lens_flare, &edited.lens_flare),
        vat_crowd: differs(&template.vat_crowd, &edited.vat_crowd),
        impostor: differs(&template.impostor, &edited.impostor),
        blockout: differs(&template.blockout, &edited.blockout),
        spline: differs(&template.spline, &edited.spline),
        vertex_paint: differs(&template.vertex_paint, &edited.vertex_paint),
        procedural: differs(&template.procedural, &edited.procedural),
        world_partition: differs(&template.world_partition, &edited.world_partition),
        grid_layer: differs(&template.grid_layer, &edited.grid_layer),
        data_layer: differs(&template.data_layer, &edited.data_layer),
        painted_foliage: differs(&template.painted_foliage, &edited.painted_foliage),
        foliage_volume: differs(&template.foliage_volume, &edited.foliage_volume),
        components,
        // The prefab's children always come first; the instance adds any after them.
        children: edited
            .children
            .strip_prefix(template.children.as_slice())
            .unwrap_or(&edited.children)
            .to_vec(),
    }
}

/// A prefab file's text: one entity, as the scene format writes one.
pub fn to_ron(prefab: &EntityDesc) -> Result<String, String> {
    let config = ron::ser::PrettyConfig::new()
        .depth_limit(6)
        .struct_names(false);
    ron::ser::to_string_pretty(prefab, config)
        .map(|text| text + "\n")
        .map_err(|e| e.to_string())
}

/// What a prefab made from `authored` (a document entity with its children) holds: the
/// entity where it stands at the origin, with no ids. Ids belong to a scene's instances,
/// never to a template -- every instance would repeat them -- so the template's entities get
/// runtime ids when spawned, as a hand-written prefab's do.
pub fn prefab_from(authored: &EntityDesc) -> EntityDesc {
    let mut prefab = authored.clone();
    prefab.visit_mut(&mut |entity| entity.id = None);
    // The placement is the instance's. Scales multiply when a prefab is placed, so a
    // template at scale 1 and an instance with the entity's own transform resolve to what
    // was there; for an entity that was itself an instance, the prefab it names keeps its
    // own scale beneath this one, as the instance's did.
    prefab.transform = TransformDesc::default();
    prefab
}

/// Every prefab `entity` and its descendants name.
fn prefabs_named(entity: &EntityDesc) -> Vec<String> {
    let mut names = Vec::new();
    entity.visit(&mut |e| names.extend(e.prefab.clone()));
    names
}

impl Editor {
    /// Where "Make Prefab" writes an entity by default: `prefabs/<name>.ron` under the asset
    /// root, numbered when that file exists.
    pub fn prefab_path_for(&self, entity: Entity) -> PathBuf {
        let name = self
            .description(entity)
            .and_then(|desc| desc.name)
            .unwrap_or_else(|| "Prefab".into());
        let stem: String = name
            .chars()
            .map(|c| match c {
                'a'..='z' | 'A'..='Z' | '0'..='9' | '-' | '_' => c.to_ascii_lowercase(),
                _ => '_',
            })
            .collect();
        let stem = stem.trim_matches('_');
        let stem = if stem.is_empty() { "prefab" } else { stem };
        let dir = self.asset_root().join("prefabs");
        std::iter::once(dir.join(format!("{stem}.ron")))
            .chain((2..).map(|n| dir.join(format!("{stem}_{n}.ron"))))
            .find(|path| !path.exists())
            .expect("some number is free")
    }

    /// Writes an entity and its children to a prefab file (`path`, a `.ron` inside the asset
    /// directory) and, with `replace`, turns the entity into an instance of it, placed where
    /// the entity was. One undo step: undoing takes the instance back to the entity it was
    /// and the file back to what it held (or away, if the call made it).
    ///
    /// An existing file is written over only with `overwrite`; other instances of it in the
    /// scene then show the new contents. Entities the prefab defines get runtime ids when
    /// spawned, so a property elsewhere in the scene that pointed at one of the entity's
    /// children no longer resolves once it is replaced.
    pub fn make_prefab(
        &mut self,
        entity: Entity,
        path: &Path,
        replace: bool,
        overwrite: bool,
    ) -> Result<(), String> {
        let doc_path = self.authored_path(entity)?;
        let relative = ackee_project::relative_to(path, self.asset_root())
            .ok_or_else(|| format!("`{}` is outside the asset directory", path.display()))?;
        if path.extension().is_none_or(|ext| ext != "ron") {
            return Err(format!("`{relative}` is not a `.ron` file"));
        }
        if self.scene_path().is_some_and(|scene| scene == path) {
            return Err(format!("`{relative}` is the open scene"));
        }
        let before = std::fs::read_to_string(path).ok();
        if before.is_some() && !overwrite {
            return Err(format!(
                "`{relative}` exists; overwrite it on purpose or choose another path"
            ));
        }
        let authored = history::entity_at(self.document(), &doc_path)
            .expect("the document has the entity")
            .clone();
        if prefabs_named(&authored).contains(&relative) {
            return Err(format!(
                "`{relative}` would contain an instance of itself; choose another path"
            ));
        }
        let text = to_ron(&prefab_from(&authored))?;
        let file = Edit::File {
            path: PathBuf::from(&relative),
            before: before.clone(),
            after: Some(text),
        };
        let edit = if replace {
            let instance = EntityDesc {
                id: authored.id,
                prefab: Some(relative.clone()),
                transform: authored.transform,
                ..Default::default()
            };
            Edit::Batch(vec![
                file,
                Edit::Entity {
                    path: doc_path,
                    before: authored,
                    after: instance,
                },
            ])
        } else {
            file
        };
        self.perform(edit, "Make Prefab", None)?;
        if before.is_some() {
            // Other instances of the file were resolved from what it held.
            self.rebuild();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_engine::scene::format::{
        MaterialDesc, MeshDesc, PropertyLiteral, TransformDesc, merge_prefab,
    };

    fn crate_template() -> EntityDesc {
        EntityDesc {
            name: Some("Crate".into()),
            mesh: Some(MeshDesc::Cube),
            material: Some(MaterialDesc {
                roughness: 0.8,
                ..Default::default()
            }),
            transform: TransformDesc {
                scale: [2.0, 2.0, 2.0],
                ..Default::default()
            },
            components: vec![ComponentDesc {
                type_name: "Health".into(),
                properties: [
                    ("max".to_string(), PropertyLiteral::Number(10.0)),
                    ("regen".to_string(), PropertyLiteral::Number(1.0)),
                ]
                .into(),
            }],
            ..Default::default()
        }
    }

    #[test]
    fn overrides_resolve_back_to_the_edited_entity() {
        let template = crate_template();
        let instance = EntityDesc {
            prefab: Some("prefabs/crate.ron".into()),
            transform: TransformDesc {
                translation: [5.0, 0.0, 0.0],
                ..Default::default()
            },
            ..Default::default()
        };
        let resolved = merge_prefab(template.clone(), &instance);
        assert_eq!(resolved.transform.scale, [2.0; 3]);

        let mut edited = resolved.clone();
        edited.transform.translation = [1.0, 2.0, 3.0];
        edited.transform.scale = [3.0, 2.0, 2.0];
        edited.material.as_mut().unwrap().roughness = 0.2;
        edited.components[0]
            .properties
            .insert("max".into(), PropertyLiteral::Number(50.0));
        edited.components.push(ComponentDesc {
            type_name: "Glow".into(),
            ..Default::default()
        });

        let overrides = instance_overrides(&template, "prefabs/crate.ron", &edited);
        assert_eq!(overrides.name, None, "unchanged name is inherited");
        assert_eq!(overrides.mesh, None, "unchanged mesh is inherited");
        assert_eq!(overrides.material.as_ref().unwrap().roughness, 0.2);
        assert_eq!(overrides.transform.scale, [1.5, 1.0, 1.0]);
        assert_eq!(overrides.components.len(), 2);
        assert_eq!(
            overrides.components[0]
                .properties
                .keys()
                .collect::<Vec<_>>(),
            ["max"],
            "only changed properties are overridden"
        );
        assert_eq!(merge_prefab(template.clone(), &overrides), edited);

        // Editing back to the template's values drops the overrides again.
        let reverted = instance_overrides(&template, "prefabs/crate.ron", &resolved);
        assert!(reverted.material.is_none() && reverted.components.is_empty());
        assert_eq!(merge_prefab(template, &reverted), resolved);
    }

    #[test]
    fn resolves_prefab_files() {
        let root =
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples/demo_assets");
        let instance = EntityDesc {
            prefab: Some("prefabs/pickup.ron".into()),
            name: Some("Pickup7".into()),
            ..Default::default()
        };
        let inherited = template(&instance, &root).unwrap().unwrap();
        assert_eq!(inherited.name.as_deref(), Some("Pickup"));
        let resolved = resolve(&instance, &root).unwrap();
        assert_eq!(resolved.name.as_deref(), Some("Pickup7"));
        assert_eq!(resolved.prefab, None);
        assert!(template(&EntityDesc::default(), &root).unwrap().is_none());
        let missing = EntityDesc {
            prefab: Some("prefabs/nope.ron".into()),
            ..Default::default()
        };
        assert!(resolve(&missing, &root).is_err());
    }
}
