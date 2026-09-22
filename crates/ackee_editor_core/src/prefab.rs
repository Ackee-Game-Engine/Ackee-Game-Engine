//! Editing prefab instances: turning an edited, fully resolved entity back into the
//! instance's overrides.

use std::path::Path;

use ackee_engine::scene::format::{ComponentDesc, EntityDesc, SceneError, SceneFile};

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
        animator: differs(&template.animator, &edited.animator),
        character: differs(&template.character, &edited.character),
        hair: differs(&template.hair, &edited.hair),
        cloth: differs(&template.cloth, &edited.cloth),
        socket: differs(&template.socket, &edited.socket),
        ragdoll: differs(&template.ragdoll, &edited.ragdoll),
        replicated: differs(&template.replicated, &edited.replicated),
        wind_zone: differs(&template.wind_zone, &edited.wind_zone),
        components,
        // The prefab's children always come first; the instance adds any after them.
        children: edited
            .children
            .strip_prefix(template.children.as_slice())
            .unwrap_or(&edited.children)
            .to_vec(),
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
