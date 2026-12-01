//! The inspector: every component of the selected entity. Engine components are edited
//! through the scene description; gameplay components (C++ or Rust) through reflection.

use ackee_editor_core::assets::{AssetKind, classify};
use ackee_editor_core::{ComponentView, Editor, PropertyRow};
use ackee_engine::ecs::Entity;
use std::path::{Path, PathBuf};

use ackee_engine::asset::{MeshData, load_gltf};
use ackee_engine::reflect::{FieldDesc, FieldFlags, FieldMeta, PropertyValue, Reflect, TypeDesc};
use ackee_engine::scene::format::{
    AnimatorDesc, AxisMode, Camera2dDesc, CameraDesc, CharacterControllerDesc, ColliderDesc,
    CombineRule, DEFAULT_LAYER, EntityDesc, JointAxisDesc, JointDesc, JointKind, JointMotorDesc,
    JointSolver, LightDesc, LightProbesDesc, MaterialDesc, MaterialTemplate, MeshDesc,
    ParticlesDesc, PhysicalCameraDesc, PointLightDesc, RagdollDesc, RagdollModeDesc,
    RagdollNetworkDesc, ReplicatedDesc, RigidBodyDesc, ShapeDesc, SpotLightDesc, SpriteDesc,
    StreamingSourceDesc, TerrainDesc, TransformDesc, WindZoneDesc,
};
use ackee_engine::scene::format::{
    AtmosphereDesc, DecalDesc, DiscLightDesc, FogVolumeDesc, RectLightDesc, ReflectionProbeDesc,
};
use ackee_engine::scene::format::{PortalDesc, ReverbZoneDesc, RoomDesc};
use ackee_engine::scene::volume::{RenderProfile, RenderVolumeDesc, VolumeShapeDesc};
use egui::{Color32, RichText, Ui};

use crate::app::{PendingAction, UiState};
use crate::hierarchy::RowPayload;
use crate::icons::Icon;
use crate::theme;
use crate::viewport::AssetPayload;
use crate::widgets;

pub fn show(ui: &mut Ui, editor: &mut Editor, state: &mut UiState) {
    // An asset clicked in the content browser, until the entity selection changes.
    if let Some(path) = crate::asset::selected(editor, state) {
        crate::asset::inspector(ui, editor, state, &path);
        return;
    }
    prefab_banner(ui, editor, state);
    let Some(entity) = editor.selection() else {
        widgets::empty_state(
            ui,
            Icon::Cube,
            "Nothing selected",
            "Click an entity in the viewport or the hierarchy.",
        );
        return;
    };
    prefab_overrides(ui, editor, state, entity);
    set_override_marks(ui, editor, entity);
    // The project's own inspectors for the entity's components (Phase 47e), first.
    crate::extension_ui::inspectors(ui, editor, entity);
    let Some(original) = editor.description(entity) else {
        return;
    };
    let editing = editor.is_editing();
    let template = editor.prefab_template(entity);
    let mut desc = original.clone();
    if !editing && let Some(live) = editor.transform(entity) {
        desc.transform = TransformDesc::from_transform(&live);
    }
    let shown = desc.clone();
    // The fracture tool's button asks; the request runs once the panel is drawn (Phase 62a).
    let mut fracture_request: Option<ackee_engine::scene::destruction::FractureSettings> = None;
    // The VAT tool's model, when its Bake button was pressed (Phase 63b).
    let mut vat_request: Option<String> = None;
    let layer_names: Vec<String> = editor
        .collision_layers()
        .map(|layers| layers.names().to_vec())
        .unwrap_or_else(|_| vec![DEFAULT_LAYER.to_owned()]);

    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            header(ui, editor, state, entity, &desc);
            let others = editor.selected().len().saturating_sub(1);
            if others > 0 {
                egui::Frame::new()
                    .fill(theme::ACCENT_TINT)
                    .corner_radius(theme::RADIUS)
                    .inner_margin(egui::Margin::symmetric(8, 4))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new(format!(
                                "Editing {} entities: a change here is made to every selected \
                                 entity that has the component",
                                others + 1
                            ))
                            .size(11.5)
                            .color(theme::TEXT_SECONDARY),
                        );
                    });
                ui.add_space(4.0);
            }

            section(ui, "Transform", true, |ui| {
                transform_ui(ui, &mut desc.transform, editor, entity)
            });
            ui.add_enabled_ui(editing, |ui| {
                let inherited =
                    |field: fn(&EntityDesc) -> bool| template.as_ref().is_some_and(field);
                optional(
                    ui,
                    "Mesh",
                    &mut desc.mesh,
                    !inherited(|t| t.mesh.is_some()),
                    |ui, mesh| mesh_ui(ui, mesh, editor.asset_root()),
                );
                optional(
                    ui,
                    "Material",
                    &mut desc.material,
                    !inherited(|t| t.material.is_some()),
                    |ui, material| {
                        with_baseline(ui, template.as_ref().and_then(|t| t.material.as_ref()));
                        reflected_ui(ui, "material", material, editor.asset_root());
                        face_material_ui(ui, material);
                    },
                );
                optional(
                    ui,
                    "Camera",
                    &mut desc.camera,
                    !inherited(|t| t.camera.is_some()),
                    |ui, camera| {
                        reflected_ui(ui, "camera", camera, editor.asset_root());
                        camera_lens(ui, camera, editor.asset_root());
                    },
                );
                optional(
                    ui,
                    "Directional Light",
                    &mut desc.directional_light,
                    !inherited(|t| t.directional_light.is_some()),
                    |ui, light| {
                        with_baseline(
                            ui,
                            template.as_ref().and_then(|t| t.directional_light.as_ref()),
                        );
                        reflected_ui(ui, "light", light, editor.asset_root())
                    },
                );
                optional(
                    ui,
                    "Point Light",
                    &mut desc.point_light,
                    !inherited(|t| t.point_light.is_some()),
                    |ui, light| {
                        with_baseline(ui, template.as_ref().and_then(|t| t.point_light.as_ref()));
                        reflected_ui(ui, "point light", light, editor.asset_root())
                    },
                );
                optional(
                    ui,
                    "Spot Light",
                    &mut desc.spot_light,
                    !inherited(|t| t.spot_light.is_some()),
                    |ui, light| {
                        with_baseline(ui, template.as_ref().and_then(|t| t.spot_light.as_ref()));
                        reflected_ui(ui, "spot light", light, editor.asset_root())
                    },
                );
                optional(
                    ui,
                    "Rect Light",
                    &mut desc.rect_light,
                    !inherited(|t| t.rect_light.is_some()),
                    |ui, light| {
                        with_baseline(ui, template.as_ref().and_then(|t| t.rect_light.as_ref()));
                        reflected_ui(ui, "rect light", light, editor.asset_root())
                    },
                );
                optional(
                    ui,
                    "Disc Light",
                    &mut desc.disc_light,
                    !inherited(|t| t.disc_light.is_some()),
                    |ui, light| {
                        with_baseline(ui, template.as_ref().and_then(|t| t.disc_light.as_ref()));
                        reflected_ui(ui, "disc light", light, editor.asset_root())
                    },
                );
                optional(
                    ui,
                    "Reflection Probe",
                    &mut desc.reflection_probe,
                    !inherited(|t| t.reflection_probe.is_some()),
                    |ui, probe| {
                        with_baseline(
                            ui,
                            template.as_ref().and_then(|t| t.reflection_probe.as_ref()),
                        );
                        reflected_ui(ui, "reflection probe", probe, editor.asset_root())
                    },
                );
                optional(
                    ui,
                    "Planar Reflection",
                    &mut desc.planar_reflection,
                    !inherited(|t| t.planar_reflection.is_some()),
                    |ui, mirror| {
                        with_baseline(
                            ui,
                            template.as_ref().and_then(|t| t.planar_reflection.as_ref()),
                        );
                        reflected_ui(ui, "planar reflection", mirror, editor.asset_root())
                    },
                );
                optional(
                    ui,
                    "Sky Atmosphere",
                    &mut desc.sky_atmosphere,
                    !inherited(|t| t.sky_atmosphere.is_some()),
                    |ui, sky| {
                        with_baseline(
                            ui,
                            template.as_ref().and_then(|t| t.sky_atmosphere.as_ref()),
                        );
                        reflected_ui(ui, "sky atmosphere", sky, editor.asset_root())
                    },
                );
                optional(
                    ui,
                    "Fog Volume",
                    &mut desc.fog_volume,
                    !inherited(|t| t.fog_volume.is_some()),
                    |ui, volume| {
                        grid(ui, "fog volume", |ui| {
                            volume_shape_ui(ui, "fog volume shape", &mut volume.shape);
                            if !matches!(volume.shape, VolumeShapeDesc::Global) {
                                drag(ui, "Blend", &mut volume.blend, 0.05);
                            }
                        });
                        ui.add_space(4.0);
                        reflected_ui(ui, "fog volume fog", &mut volume.fog, editor.asset_root());
                    },
                );
                optional(
                    ui,
                    "Decal",
                    &mut desc.decal,
                    !inherited(|t| t.decal.is_some()),
                    |ui, decal| {
                        ui.label(
                            RichText::new(
                                "Projects along the entity's forward; scale sets the box",
                            )
                            .size(11.0)
                            .color(theme::TEXT_TERTIARY),
                        );
                        with_baseline(ui, template.as_ref().and_then(|t| t.decal.as_ref()));
                        reflected_ui(ui, "decal", decal, editor.asset_root())
                    },
                );
                optional(
                    ui,
                    "Light Probes",
                    &mut desc.light_probes,
                    !inherited(|t| t.light_probes.is_some()),
                    |ui, probes| {
                        with_baseline(ui, template.as_ref().and_then(|t| t.light_probes.as_ref()));
                        reflected_ui(ui, "light probes", probes, editor.asset_root())
                    },
                );
                optional(
                    ui,
                    "Render Volume",
                    &mut desc.render_volume,
                    !inherited(|t| t.render_volume.is_some()),
                    |ui, volume| render_volume_ui(ui, volume, editor.asset_root()),
                );
                optional(
                    ui,
                    "Terrain",
                    &mut desc.terrain,
                    !inherited(|t| t.terrain.is_some()),
                    |ui, terrain| {
                        with_baseline(ui, template.as_ref().and_then(|t| t.terrain.as_ref()));
                        reflected_ui(ui, "terrain", terrain, editor.asset_root())
                    },
                );
                optional(
                    ui,
                    "Streaming Source",
                    &mut desc.streaming_source,
                    !inherited(|t| t.streaming_source.is_some()),
                    |ui, source| {
                        with_baseline(
                            ui,
                            template.as_ref().and_then(|t| t.streaming_source.as_ref()),
                        );
                        reflected_ui(ui, "streaming source", source, editor.asset_root())
                    },
                );
                optional(
                    ui,
                    "Rigid Body",
                    &mut desc.rigid_body,
                    !inherited(|t| t.rigid_body.is_some()),
                    |ui, body| {
                        with_baseline(ui, template.as_ref().and_then(|t| t.rigid_body.as_ref()));
                        reflected_ui(ui, "body", body, editor.asset_root())
                    },
                );
                optional(
                    ui,
                    "Collider",
                    &mut desc.collider,
                    !inherited(|t| t.collider.is_some()),
                    |ui, collider| collider_ui(ui, collider, editor.asset_root(), &layer_names),
                );
                optional(
                    ui,
                    "Joint",
                    &mut desc.joint,
                    !inherited(|t| t.joint.is_some()),
                    |ui, joint| joint_ui(ui, joint, editor),
                );
                optional(
                    ui,
                    "Character Controller",
                    &mut desc.character_controller,
                    !inherited(|t| t.character_controller.is_some()),
                    |ui, controller| {
                        with_baseline(
                            ui,
                            template
                                .as_ref()
                                .and_then(|t| t.character_controller.as_ref()),
                        );
                        reflected_ui(ui, "controller", controller, editor.asset_root())
                    },
                );
                optional(
                    ui,
                    "Replicated",
                    &mut desc.replicated,
                    !inherited(|t| t.replicated.is_some()),
                    |ui, replicated| {
                        with_baseline(ui, template.as_ref().and_then(|t| t.replicated.as_ref()));
                        reflected_ui(ui, "replicated", replicated, editor.asset_root())
                    },
                );
                optional(
                    ui,
                    "Sprite",
                    &mut desc.sprite,
                    !inherited(|t| t.sprite.is_some()),
                    |ui, sprite| {
                        with_baseline(ui, template.as_ref().and_then(|t| t.sprite.as_ref()));
                        reflected_ui(ui, "sprite", sprite, editor.asset_root())
                    },
                );
                optional(
                    ui,
                    "2D Camera",
                    &mut desc.camera_2d,
                    !inherited(|t| t.camera_2d.is_some()),
                    |ui, camera| {
                        with_baseline(ui, template.as_ref().and_then(|t| t.camera_2d.as_ref()));
                        reflected_ui(ui, "camera_2d", camera, editor.asset_root())
                    },
                );
                optional(
                    ui,
                    "Particles",
                    &mut desc.particles,
                    !inherited(|t| t.particles.is_some()),
                    |ui, particles| {
                        with_baseline(ui, template.as_ref().and_then(|t| t.particles.as_ref()));
                        reflected_ui(ui, "particles", particles, editor.asset_root())
                    },
                );
                optional(
                    ui,
                    "Trail",
                    &mut desc.trail,
                    !inherited(|t| t.trail.is_some()),
                    |ui, trail| {
                        with_baseline(ui, template.as_ref().and_then(|t| t.trail.as_ref()));
                        reflected_ui(ui, "trail", trail, editor.asset_root())
                    },
                );
                optional(
                    ui,
                    "Wind Zone",
                    &mut desc.wind_zone,
                    !inherited(|t| t.wind_zone.is_some()),
                    |ui, zone| {
                        with_baseline(ui, template.as_ref().and_then(|t| t.wind_zone.as_ref()));
                        reflected_ui(ui, "wind zone", zone, editor.asset_root())
                    },
                );
                optional(
                    ui,
                    "Reverb Zone",
                    &mut desc.reverb_zone,
                    !inherited(|t| t.reverb_zone.is_some()),
                    |ui, zone| {
                        with_baseline(ui, template.as_ref().and_then(|t| t.reverb_zone.as_ref()));
                        reflected_ui(ui, "reverb zone", zone, editor.asset_root())
                    },
                );
                optional(
                    ui,
                    "Streaming Volume",
                    &mut desc.streaming_volume,
                    !inherited(|t| t.streaming_volume.is_some()),
                    |ui, volume| {
                        with_baseline(
                            ui,
                            template.as_ref().and_then(|t| t.streaming_volume.as_ref()),
                        );
                        reflected_ui(ui, "streaming volume", volume, editor.asset_root())
                    },
                );
                optional(
                    ui,
                    "Room",
                    &mut desc.room,
                    !inherited(|t| t.room.is_some()),
                    |ui, room| {
                        with_baseline(ui, template.as_ref().and_then(|t| t.room.as_ref()));
                        reflected_ui(ui, "room", room, editor.asset_root())
                    },
                );
                optional(
                    ui,
                    "Portal",
                    &mut desc.portal,
                    !inherited(|t| t.portal.is_some()),
                    |ui, portal| {
                        with_baseline(ui, template.as_ref().and_then(|t| t.portal.as_ref()));
                        reflected_ui(ui, "portal", portal, editor.asset_root())
                    },
                );
                optional(
                    ui,
                    "Nav Link",
                    &mut desc.nav_link,
                    !inherited(|t| t.nav_link.is_some()),
                    |ui, link| {
                        with_baseline(ui, template.as_ref().and_then(|t| t.nav_link.as_ref()));
                        reflected_ui(ui, "nav link", link, editor.asset_root())
                    },
                );
                optional(
                    ui,
                    "Nav Area",
                    &mut desc.nav_area,
                    !inherited(|t| t.nav_area.is_some()),
                    |ui, area| {
                        with_baseline(ui, template.as_ref().and_then(|t| t.nav_area.as_ref()));
                        reflected_ui(ui, "nav area", area, editor.asset_root())
                    },
                );
                optional(
                    ui,
                    "Animator",
                    &mut desc.animator,
                    !inherited(|t| t.animator.is_some()),
                    |ui, animator| {
                        with_baseline(ui, template.as_ref().and_then(|t| t.animator.as_ref()));
                        reflected_ui(ui, "animator", animator, editor.asset_root())
                    },
                );
                optional(
                    ui,
                    "Ragdoll",
                    &mut desc.ragdoll,
                    !inherited(|t| t.ragdoll.is_some()),
                    |ui, ragdoll| ragdoll_ui(ui, ragdoll, editor, state, entity),
                );
                optional(
                    ui,
                    "Character",
                    &mut desc.character,
                    !inherited(|t| t.character.is_some()),
                    |ui, character| character_ui(ui, character, editor, state),
                );
                optional(
                    ui,
                    "Socket",
                    &mut desc.socket,
                    !inherited(|t| t.socket.is_some()),
                    |ui, socket| socket_ui(ui, socket, editor, entity),
                );
                optional(
                    ui,
                    "Weather Volume",
                    &mut desc.weather_volume,
                    !inherited(|t| t.weather_volume.is_some()),
                    crate::weather_map::volume_ui,
                );
                optional(
                    ui,
                    "Storm Cell",
                    &mut desc.storm_cell,
                    !inherited(|t| t.storm_cell.is_some()),
                    crate::weather_map::storm_ui,
                );
                optional(
                    ui,
                    "Wind Motor",
                    &mut desc.wind_motor,
                    !inherited(|t| t.wind_motor.is_some()),
                    crate::weather_map::motor_ui,
                );
                let root = editor.asset_root().to_owned();
                optional(
                    ui,
                    "Gameplay Tags",
                    &mut desc.tags,
                    !inherited(|t| t.tags.is_some()),
                    |ui, tags| crate::gameplay::tags_ui(ui, tags, &root),
                );
                optional(
                    ui,
                    "Attributes",
                    &mut desc.attributes,
                    !inherited(|t| t.attributes.is_some()),
                    crate::gameplay::attributes_ui,
                );
                optional(
                    ui,
                    "Smart Object",
                    &mut desc.smart_object,
                    !inherited(|t| t.smart_object.is_some()),
                    |ui, object| crate::gameplay::smart_object_ui(ui, object, &root),
                );
                // Phase 87: a state graph, abilities, a camera rig and a pawn.
                optional(
                    ui,
                    "State Machine",
                    &mut desc.state_machine,
                    !inherited(|t| t.state_machine.is_some()),
                    crate::gameplay::state_machine_ui,
                );
                optional(
                    ui,
                    "Abilities",
                    &mut desc.abilities,
                    !inherited(|t| t.abilities.is_some()),
                    crate::gameplay::abilities_ui,
                );
                optional(
                    ui,
                    "Camera Rig",
                    &mut desc.camera_rig,
                    !inherited(|t| t.camera_rig.is_some()),
                    crate::gameplay::camera_rig_ui,
                );
                optional(
                    ui,
                    "Cinematic Camera",
                    &mut desc.cine_camera,
                    !inherited(|t| t.cine_camera.is_some()),
                    crate::gameplay::cine_camera_ui,
                );
                optional(
                    ui,
                    "Pawn",
                    &mut desc.pawn,
                    !inherited(|t| t.pawn.is_some()),
                    crate::gameplay::pawn_ui,
                );
                let request = &mut fracture_request;
                optional(
                    ui,
                    "Destructible",
                    &mut desc.destructible,
                    !inherited(|t| t.destructible.is_some()),
                    |ui, section| destructible_ui(ui, section, &root, request),
                );
                optional(
                    ui,
                    "Soft Body",
                    &mut desc.soft_body,
                    !inherited(|t| t.soft_body.is_some()),
                    soft_body_ui,
                );
                optional(
                    ui,
                    "Lens Flare",
                    &mut desc.lens_flare,
                    !inherited(|t| t.lens_flare.is_some()),
                    |ui, section| lens_flare_ui(ui, section, &root),
                );
                optional(
                    ui,
                    "Impostor",
                    &mut desc.impostor,
                    !inherited(|t| t.impostor.is_some()),
                    impostor_ui,
                );
                optional(
                    ui,
                    "Blockout",
                    &mut desc.blockout,
                    !inherited(|t| t.blockout.is_some()),
                    crate::level_design::blockout_ui,
                );
                optional(
                    ui,
                    "Spline",
                    &mut desc.spline,
                    !inherited(|t| t.spline.is_some()),
                    |ui, section| crate::level_design::spline_ui(ui, section, &root),
                );
                optional(
                    ui,
                    "Vertex Paint",
                    &mut desc.vertex_paint,
                    !inherited(|t| t.vertex_paint.is_some()),
                    crate::level_design::vertex_paint_ui,
                );
                let request = &mut vat_request;
                optional(
                    ui,
                    "Crowd",
                    &mut desc.vat_crowd,
                    !inherited(|t| t.vat_crowd.is_some()),
                    |ui, section| crowd_ui(ui, section, &root, request),
                );
            });

            // Everything about what the entity draws: the import report, the skeleton, the
            // clips with a scrub bar, the shapes, the outfits and the sockets.
            if let Some(path) = crate::model::model_path_of(editor, entity) {
                section(ui, "Model", true, |ui| {
                    crate::model::model_ui(ui, editor, state, &path)
                });
            }

            // A body of water: its file, edited here (Phase 52h).
            if let Some((_, body)) = editor.water_body(entity) {
                section(ui, "Water", editing, |ui| {
                    crate::water::water_ui(ui, editor, state, entity, body)
                });
            }

            for component in editor.components(entity) {
                gameplay_component(ui, editor, state, entity, &component);
            }

            ui.add_space(6.0);
            ui.add_enabled_ui(editing, |ui| {
                add_component_menu(ui, editor, state, entity, &mut desc)
            });
        });

    if let Some(model) = vat_request.filter(|_| editing) {
        if let Some(preview) = state.report(editor.bake_vat(entity, &model, Vec::new())) {
            state.push_notice(
                format!(
                    "`{}`: {} vertices, {} frames, {}×{} texels",
                    preview.asset,
                    preview.vertices,
                    preview.frames,
                    preview.texture.0,
                    preview.texture.1
                ),
                false,
            );
        }
        return;
    }
    if let Some(settings) = fracture_request.filter(|_| editing) {
        if let Some(preview) = state.report(editor.fracture(entity, settings)) {
            state.push_notice(
                format!(
                    "`{}`: {} pieces, {} connections",
                    preview.asset, preview.pieces, preview.connections
                ),
                false,
            );
        }
        return;
    }
    if desc == shown {
        return;
    }
    if editing {
        // With several entities selected the same fields change on all of them.
        let others: Vec<Entity> = editor
            .selected()
            .into_iter()
            .filter(|&e| e != entity && editor.path_of(e).is_some())
            .collect();
        let result = if others.is_empty() {
            editor.modify(entity, "Inspector", Some("inspector".into()), |target| {
                // Gameplay components are edited through `set_property`, not this copy.
                let components = std::mem::take(&mut target.components);
                *target = desc;
                target.components = components;
            })
        } else {
            editor.modify_many(
                entity,
                &shown,
                &desc,
                &others,
                "Inspector",
                Some("inspector".into()),
            )
        };
        state.report(result);
    } else if desc.transform != shown.transform {
        let result = editor.set_transform(entity, desc.transform.to_transform(), None);
        state.report(result);
    }
}

fn header(
    ui: &mut Ui,
    editor: &mut Editor,
    state: &mut UiState,
    entity: Entity,
    desc: &EntityDesc,
) {
    let current = desc.name.clone().unwrap_or_default();
    let mut buffer = match state.name_buffer.take() {
        Some((renamed, name)) if renamed == entity => name,
        _ => current.clone(),
    };
    ui.horizontal(|ui| {
        let kind = editor
            .hierarchy()
            .into_iter()
            .find(|row| row.entity == entity)
            .map_or(ackee_editor_core::EntityKind::Empty, |row| row.kind);
        let (icon, tint) = crate::hierarchy::kind_icon(kind);
        let (tile, _) = ui.allocate_exact_size(egui::vec2(26.0, 26.0), egui::Sense::hover());
        ui.painter().rect_filled(tile, 6.0, theme::RAISED);
        crate::icons::paint(
            ui.painter(),
            egui::Rect::from_center_size(tile.center(), egui::Vec2::splat(15.0)),
            icon,
            tint,
        );
        let response = ui.add_enabled(
            editor.is_editing(),
            egui::TextEdit::singleline(&mut buffer)
                .font(theme::semibold(13.5))
                .margin(egui::Margin::symmetric(8, 5))
                .desired_width(f32::INFINITY),
        );
        if response.lost_focus() && buffer != current {
            let result = editor.rename(entity, &buffer);
            state.report(result);
        } else if !response.has_focus() && buffer != current {
            buffer.clone_from(&current);
        }
    });
    state.name_buffer = Some((entity, buffer));
    if let Some(prefab) = editor.instance(entity).and_then(|i| i.prefab.clone()) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            widgets::icon(ui, Icon::Link, theme::BLUE);
            ui.label(RichText::new(prefab).size(11.5).color(theme::BLUE));
            ui.label(
                RichText::new("prefab instance")
                    .size(11.5)
                    .color(theme::TEXT_TERTIARY),
            );
        })
        .response
        .on_hover_text("Changes are saved as overrides on this instance.");
    }
    if !editor.is_editing() {
        egui::Frame::new()
            .fill(theme::STOP.gamma_multiply(0.18))
            .corner_radius(theme::RADIUS)
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new("Live values: changes are discarded on Stop")
                        .size(11.5)
                        .color(theme::LIVE),
                );
            });
    }
    // With a dozen components on an entity, finding one is a matter of typing its name.
    let mut filter: String = ui.data(|data| data.get_temp(filter_id()).unwrap_or_default());
    let width = ui.available_width();
    widgets::filter_field(ui, &mut filter, "Filter components", width);
    ui.data_mut(|data| data.insert_temp(filter_id(), filter));
    ui.add_space(4.0);
}

/// The camera's lens and sensor, under the rest of it.
///
/// Its own block rather than a row in the grid above: seven photographic numbers do not fit in
/// a grid cell, and the checkbox is the difference between a camera with a field of view and a
/// camera with a lens. `CameraDesc::physical` is `#[reflect(skip)]` for that reason, and this
/// is what stands in for the row.
fn camera_lens(ui: &mut Ui, camera: &mut CameraDesc, asset_root: &Path) {
    let mut lens = camera.physical.is_some();
    if ui
        .checkbox(&mut lens, "Physical camera")
        .on_hover_text(
            "A lens and a sensor: aperture, shutter, ISO, focal length and sensor height. \
             With one, the field of view above is whatever the lens and the sensor say it is, \
             the scene's Physical exposure is metered from the three numbers that set it, and \
             depth of field has a focus plane to blur away from",
        )
        .changed()
    {
        camera.physical = lens.then(PhysicalCameraDesc::default);
    }
    let Some(physical) = &mut camera.physical else {
        return;
    };
    reflected_ui(ui, "physical camera", physical, asset_root);
    // What the numbers above come to, which is the thing a photographer actually reads: the
    // field of view the lens gives on that sensor, and the exposure value of the aperture and
    // shutter. Both are derived, so they are text rather than another row to edit.
    let vertical = 2.0
        * (physical.sensor_height / (2.0 * physical.focal_length))
            .atan()
            .to_degrees();
    let ev = (physical.aperture * physical.aperture / physical.shutter.max(1e-6)).log2();
    ui.label(
        RichText::new(format!(
            "{vertical:.0}\u{b0} vertical, EV {ev:.1} at ISO {:.0}",
            physical.iso,
        ))
        .small()
        .weak(),
    )
    .on_hover_text("What the lens and the exposure triangle above come to");
}

/// The icon a component's card wears, and its color: neutral for what an entity looks like,
/// green for physics, the accent for light.
fn component_icon(title: &str) -> (Icon, Color32) {
    let physics = Color32::from_rgb(0x8F, 0xD6, 0x94);
    match title {
        "Transform" => (Icon::Axes, theme::TEXT_SECONDARY),
        "Mesh" => (Icon::Cube, theme::TEXT_SECONDARY),
        "Material" => (Icon::Sphere, theme::TEXT_SECONDARY),
        "Camera" | "2D Camera" => (Icon::Camera, Color32::from_rgb(0x8C, 0xC3, 0xF5)),
        "Directional Light" | "Point Light" | "Spot Light" | "Rect Light" | "Disc Light" => {
            (Icon::Sun, theme::ACCENT)
        }
        "Reflection Probe" => (Icon::Sphere, theme::ACCENT),
        "Sky Atmosphere" | "Fog Volume" => (Icon::Cloud, theme::BLUE),
        "Decal" => (Icon::Image, Color32::from_rgb(0xF0, 0x96, 0x6E)),
        "Light Probes" => (Icon::Grid, theme::ACCENT),
        "Render Volume" => (Icon::Box, Color32::from_rgb(0xC8, 0xA0, 0xFF)),
        "Terrain" => (Icon::Mountain, Color32::from_rgb(0x8C, 0xBE, 0x6E)),
        "Streaming Source" => (Icon::Globe, theme::TEXT_SECONDARY),
        "Rigid Body" | "Joint" => (Icon::Physics, physics),
        "Collider" => (Icon::Capsule, physics),
        "Character Controller" | "Ragdoll" | "Animator" => (Icon::Person, physics),
        "Replicated" => (Icon::Network, theme::BLUE),
        "Sprite" => (Icon::Image, Color32::from_rgb(0xF0, 0x96, 0x6E)),
        "Particles" => (Icon::Particles, Color32::from_rgb(0xFF, 0x96, 0x3C)),
        "Wind Zone" | "Wind Motor" => (Icon::Wind, theme::BLUE),
        "Weather Volume" | "Storm Cell" => (Icon::Wind, Color32::from_rgb(0xAA, 0x8C, 0xFF)),
        "Reverb Zone" => (Icon::Sound, Color32::from_rgb(0x78, 0xC8, 0xB4)),
        "Blockout" | "Spline" | "Vertex Paint" => (Icon::Cube, theme::ACCENT),
        _ => (Icon::Box, theme::TEXT_SECONDARY),
    }
}

/// Where the inspector's component filter lives between frames.
fn filter_id() -> egui::Id {
    egui::Id::new("ackee_inspector_filter")
}

/// Whether the filter above the components hides the one titled `title`.
fn filtered_out(ui: &Ui, title: &str) -> bool {
    let filter: String = ui.data(|data| data.get_temp(filter_id()).unwrap_or_default());
    let filter = filter.trim().to_lowercase();
    !filter.is_empty() && !title.to_lowercase().contains(&filter)
}

fn section(ui: &mut Ui, title: &str, enabled: bool, add: impl FnOnce(&mut Ui)) {
    if filtered_out(ui, title) {
        return;
    }
    let (icon, tint) = component_icon(title);
    widgets::card(
        ui,
        title,
        icon,
        tint,
        title,
        None,
        |_| {},
        |ui| {
            ui.add_enabled_ui(enabled, add);
        },
    );
}

/// Copied component values: the card's title and the values as JSON. Kept in egui's memory
/// so any card of the same kind, on any entity, can paste them.
#[derive(Debug, Clone)]
struct CopiedComponent {
    title: String,
    json: String,
}

/// The sections and components the selected prefab instance overrides (Phase 47a), kept in
/// egui's memory for the frame so each card can mark itself.
fn override_marks_id() -> egui::Id {
    egui::Id::new("prefab override marks")
}

fn set_override_marks(ui: &mut Ui, editor: &Editor, entity: Entity) {
    use ackee_editor_core::prefab_edit::PrefabOverride;
    let marks: std::collections::BTreeSet<String> = editor
        .prefab_overrides(entity)
        .unwrap_or_default()
        .into_iter()
        .map(|item| match item {
            PrefabOverride::Section(name) | PrefabOverride::Component(name) => name,
        })
        .collect();
    ui.ctx()
        .data_mut(|d| d.insert_temp(override_marks_id(), std::sync::Arc::new(marks)));
}

/// The section a card's title names in a scene file (`Point Light` is `point_light`).
pub(crate) fn section_key(title: &str) -> String {
    title.to_ascii_lowercase().replace([' ', '-'], "_")
}

/// Whether the card titled `title` (an engine section, or a gameplay component's type) is one
/// the selected prefab instance overrides.
fn is_overridden(ui: &Ui, title: &str) -> bool {
    let marks: Option<std::sync::Arc<std::collections::BTreeSet<String>>> =
        ui.ctx().data(|d| d.get_temp(override_marks_id()));
    marks.is_some_and(|marks| marks.contains(&section_key(title)) || marks.contains(title))
}

/// The mark an overridden card shows in its header: the instance sets this, not its prefab.
fn override_mark(ui: &mut Ui) {
    ui.label(RichText::new("● Override").small().color(theme::ACCENT))
        .on_hover_text(
            "This instance overrides its prefab here: apply it to the prefab or revert it in the \
             card's menu or under Overrides",
        );
}

fn optional<T>(
    ui: &mut Ui,
    title: &str,
    value: &mut Option<T>,
    removable: bool,
    add: impl FnOnce(&mut Ui, &mut T),
) where
    T: serde::Serialize + serde::de::DeserializeOwned,
{
    let Some(inner) = value.as_mut() else {
        return;
    };
    if filtered_out(ui, title) {
        return;
    }
    let clipboard_id = egui::Id::new("copied component");
    let copied: Option<CopiedComponent> = ui.ctx().data(|d| d.get_temp(clipboard_id));
    let can_paste = copied.as_ref().is_some_and(|c| c.title == title);
    let mut remove = false;
    let mut copy = false;
    let mut replace: Option<T> = None;
    // What "Reset to Defaults" resets to: the value an empty entry in a scene file gives.
    let default = || serde_json::from_value::<T>(serde_json::json!({})).ok();
    let (icon, tint) = component_icon(title);
    let overridden = is_overridden(ui, title);
    widgets::card(
        ui,
        title,
        icon,
        tint,
        title,
        // A prefab's own components stay with it: they can be overridden, not removed.
        (!removable).then_some(("PREFAB", theme::BLUE)),
        |ui| {
            if overridden {
                override_mark(ui);
            }
            widgets::kebab_menu(ui, |ui| {
                if ui
                    .button("Copy Values")
                    .on_hover_text("Paste them into this kind of component on any entity")
                    .clicked()
                {
                    copy = true;
                    ui.close();
                }
                if ui
                    .add_enabled(can_paste, egui::Button::new("Paste Values"))
                    .clicked()
                {
                    replace = copied
                        .as_ref()
                        .and_then(|c| serde_json::from_str(&c.json).ok());
                    ui.close();
                }
                if ui
                    .add_enabled(default().is_some(), egui::Button::new("Reset to Defaults"))
                    .clicked()
                {
                    replace = default();
                    ui.close();
                }
                if removable {
                    ui.separator();
                    if ui.button("Remove component").clicked() {
                        remove = true;
                        ui.close();
                    }
                }
            });
        },
        |ui| add(ui, inner),
    );
    if copy && let Ok(json) = serde_json::to_string(&*inner) {
        ui.ctx().data_mut(|d| {
            d.insert_temp(
                clipboard_id,
                CopiedComponent {
                    title: title.to_owned(),
                    json,
                },
            );
        });
    }
    if let Some(replacement) = replace {
        *inner = replacement;
    }
    if remove {
        *value = None;
    }
}

/// Every field of a material, as the Material tab edits a material file (which can't name
/// another file, so the file field is left out).
pub(crate) fn material_fields(ui: &mut Ui, material: &mut MaterialDesc, asset_root: &Path) {
    reflected_ui_except(ui, "material editor", material, asset_root, &["asset"]);
    face_material_ui(ui, material);
}

/// A volume's shape (global, a box or a sphere) and its size, as grid rows.
fn volume_shape_ui(ui: &mut Ui, id: &str, shape: &mut VolumeShapeDesc) {
    ui.label("Shape");
    let mut kind = match shape {
        VolumeShapeDesc::Global => 0,
        VolumeShapeDesc::Box { .. } => 1,
        VolumeShapeDesc::Sphere { .. } => 2,
    };
    egui::ComboBox::from_id_salt(id)
        .selected_text(["Global", "Box", "Sphere"][kind])
        .show_ui(ui, |ui| {
            for (index, label) in ["Global", "Box", "Sphere"].into_iter().enumerate() {
                ui.selectable_value(&mut kind, index, label);
            }
        });
    ui.end_row();
    *shape = match (kind, *shape) {
        (1, VolumeShapeDesc::Box { size }) => VolumeShapeDesc::Box { size },
        (1, _) => VolumeShapeDesc::Box { size: [10.0; 3] },
        (2, VolumeShapeDesc::Sphere { radius }) => VolumeShapeDesc::Sphere { radius },
        (2, _) => VolumeShapeDesc::Sphere { radius: 5.0 },
        _ => VolumeShapeDesc::Global,
    };
    match shape {
        VolumeShapeDesc::Global => {}
        VolumeShapeDesc::Box { size } => vec3(ui, "Size", size, 0.1),
        VolumeShapeDesc::Sphere { radius } => drag(ui, "Radius", radius, 0.1),
    }
}

/// A render volume: where it applies, and the overrides it carries.
///
/// Each override is a checkbox and a value, as HDRP's volume inspector is: unchecked is not a
/// value at all but a silence, and the difference is the whole point of a profile.
fn render_volume_ui(ui: &mut Ui, volume: &mut RenderVolumeDesc, asset_root: &Path) {
    grid(ui, "render volume", |ui| {
        ui.label("Profile");
        let mut path = volume.profile.clone().unwrap_or_default();
        if ui.text_edit_singleline(&mut path).changed() {
            volume.profile = (!path.trim().is_empty()).then(|| path.trim().to_owned());
        }
        ui.end_row();
        let _ = asset_root;

        volume_shape_ui(ui, "volume shape", &mut volume.shape);
        if !matches!(volume.shape, VolumeShapeDesc::Global) {
            drag(ui, "Blend", &mut volume.blend, 0.05);
        }
        ui.label("Priority");
        ui.add(egui::DragValue::new(&mut volume.priority).speed(1.0));
        ui.end_row();
    });
    ui.add_space(4.0);
    ui.label(RichText::new("Overrides").strong());
    render_profile_ui(ui, &mut volume.overrides);
}

/// The overrides of a profile: a checkbox per field, and its value when it is checked.
fn render_profile_ui(ui: &mut Ui, profile: &mut RenderProfile) {
    grid(ui, "render profile", |ui| {
        override_f32(ui, "Sky intensity", &mut profile.sky_intensity, 1.0, 0.05);
        override_f32(ui, "Exposure", &mut profile.exposure, 1.0, 0.02);
        override_f32(
            ui,
            "Bloom threshold",
            &mut profile.bloom_threshold,
            1.0,
            0.05,
        );
        override_f32(
            ui,
            "Bloom intensity",
            &mut profile.bloom_intensity,
            0.35,
            0.01,
        );
        override_bool(ui, "Tonemapping", &mut profile.tonemapping, true);
        override_bool(ui, "Dynamic GI", &mut profile.dynamic_gi, false);
    });
}

/// One numeric override: a checkbox that turns it into an override, and the value.
fn override_f32(ui: &mut Ui, label: &str, value: &mut Option<f32>, default: f32, speed: f32) {
    let mut on = value.is_some();
    ui.horizontal(|ui| {
        if ui.checkbox(&mut on, "").changed() {
            *value = on.then_some(default);
        }
        ui.label(label);
    });
    match value {
        Some(value) => {
            ui.add(egui::DragValue::new(value).speed(speed).max_decimals(3));
        }
        None => {
            ui.label(RichText::new("from the scene").small().weak());
        }
    }
    ui.end_row();
}

/// One flag override.
fn override_bool(ui: &mut Ui, label: &str, value: &mut Option<bool>, default: bool) {
    let mut on = value.is_some();
    ui.horizontal(|ui| {
        if ui.checkbox(&mut on, "").changed() {
            *value = on.then_some(default);
        }
        ui.label(label);
    });
    match value {
        Some(value) => {
            ui.checkbox(value, "");
        }
        None => {
            ui.label(RichText::new("from the scene").small().weak());
        }
    }
    ui.end_row();
}

/// The least a column of a card's grid is wide. It is the label column this is for: with it,
/// the values of one card start where the values of the next do, for every label that fits.
const LABEL_COLUMN: f32 = 84.0;

/// The width left of the row that can be seen.
///
/// Not `available_width` alone: a panel that scrolls sideways when it has to (most of the
/// dock's do) offers its content as much width as the content has ever taken, so a row sized
/// to what was "available" stays as wide as the widest row once was, and the panel's edge
/// cuts it. What can be seen ends at the clip rectangle.
pub(crate) fn room(ui: &Ui) -> f32 {
    // Less the margin the clip rectangle is given past what it shows.
    let seen = ui.clip_rect().right() - ui.cursor().left() - 10.0;
    ui.available_width().min(seen).max(0.0)
}

fn grid(ui: &mut Ui, id: &str, add: impl FnOnce(&mut Ui)) {
    egui::Grid::new(id)
        .num_columns(2)
        .min_col_width(LABEL_COLUMN)
        .spacing([10.0, 5.0])
        .striped(false)
        .show(ui, add);
}

/// The gap between the fields of one vector.
const FIELD_GAP: f32 = 4.0;

/// How wide each of `count` fields that share what is left of a row is: an equal share, kept
/// between a width that still shows a number and one a number does not look lost in.
///
/// The fields of one value sit [`FIELD_GAP`] apart, closer than two controls otherwise do:
/// they are one thing.
fn field_width(ui: &mut Ui, count: usize) -> f32 {
    ui.spacing_mut().item_spacing.x = FIELD_GAP;
    let count = count.max(1) as f32;
    let gaps = FIELD_GAP * (count - 1.0);
    ((room(ui) - gaps) / count).clamp(38.0, 96.0)
}

/// A `destructible` section, and the fracture tool: a pattern and a seed, broken into a
/// `fractures/<name>.fracture.ron` for the entity's shape (Phase 62a).
fn destructible_ui(
    ui: &mut Ui,
    section: &mut ackee_engine::scene::destruction::DestructibleDesc,
    root: &Path,
    request: &mut Option<ackee_engine::scene::destruction::FractureSettings>,
) {
    use ackee_engine::scene::destruction::{FractureSettings, Pattern};
    ui.horizontal(|ui| {
        ui.label("Fracture");
        asset_field(ui, &mut section.fracture, root);
    });
    ui.checkbox(&mut section.anchored, "Anchored (its bottom stays put)");
    egui::Grid::new("destructible")
        .num_columns(2)
        .spacing([10.0, 4.0])
        .show(ui, |ui| {
            drag(
                ui,
                "Force threshold (N)",
                &mut section.force_threshold,
                10.0,
            );
            drag(
                ui,
                "Impact damage (per N)",
                &mut section.impact_damage,
                0.001,
            );
            drag(ui, "Debris lasts (s)", &mut section.debris_seconds, 0.5);
        });
    if !section.broken.is_empty() {
        ui.label(format!(
            "{} connections broken (from a save)",
            section.broken.len()
        ));
    }
    // The tool: how to break the entity's shape.
    let id = ui.id().with("fracture tool");
    let mut tool: (u32, u32, u64) = ui.data(|d| d.get_temp(id)).unwrap_or((16, 0, 1));
    ui.horizontal(|ui| {
        ui.label("Pieces");
        ui.add(egui::DragValue::new(&mut tool.0).range(2..=256));
        ui.label("Clusters");
        ui.add(egui::DragValue::new(&mut tool.1).range(0..=32));
        ui.label("Seed");
        ui.add(egui::DragValue::new(&mut tool.2));
    });
    ui.data_mut(|d| d.insert_temp(id, tool));
    if ui
        .button("Fracture")
        .on_hover_text("Write a fracture asset for this entity's shape and use it")
        .clicked()
    {
        let pattern = match tool.1 {
            0 => Pattern::Voronoi { pieces: tool.0 },
            clusters => Pattern::Clustered {
                clusters,
                pieces: (tool.0 / clusters).max(1),
            },
        };
        *request = Some(FractureSettings {
            pattern,
            seed: tool.2,
            ..Default::default()
        });
    }
}

/// A `lens_flare` section (Phase 63a): its flare asset (or the default flare) and how strong.
fn lens_flare_ui(
    ui: &mut Ui,
    section: &mut ackee_engine::scene::render_extras::LensFlareDesc,
    root: &Path,
) {
    let mut asset = section.flare.clone().unwrap_or_default();
    ui.horizontal(|ui| {
        ui.label("Flare");
        if asset_field(ui, &mut asset, root) {
            section.flare = (!asset.is_empty()).then_some(asset.clone());
        }
    });
    if section.flare.is_none() {
        ui.label("The default flare: a glow, a halo and four ghosts");
    }
    egui::Grid::new("lens flare")
        .num_columns(2)
        .spacing([10.0, 4.0])
        .show(ui, |ui| drag(ui, "Intensity", &mut section.intensity, 0.05));
}

/// An `impostor` section (Phase 51g): where the model gives way to its impostor, over how far,
/// how finely the impostor is baked, and whether it casts the shadow.
fn impostor_ui(ui: &mut Ui, section: &mut ackee_engine::scene::render_extras::ImpostorDesc) {
    egui::Grid::new("impostor")
        .num_columns(2)
        .spacing([10.0, 4.0])
        .show(ui, |ui| {
            drag(ui, "Distance (m)", &mut section.distance, 1.0);
            drag(ui, "Fade (m)", &mut section.fade, 0.25);
            ui.label("Views a side");
            ui.add(egui::DragValue::new(&mut section.frames).range(2..=32));
            ui.end_row();
            ui.label("Pixels a view");
            ui.add(egui::DragValue::new(&mut section.resolution).range(8..=512));
            ui.end_row();
            ui.label("From above only");
            ui.checkbox(&mut section.hemisphere, "");
            ui.end_row();
            ui.label("Casts shadows");
            ui.checkbox(&mut section.shadows, "");
            ui.end_row();
        });
}

/// A `vat_crowd` section (Phase 63b), and the VAT tool: a skinned model baked into a
/// `crowds/<name>.vat.ron` with every clip it has, used by the crowd.
fn crowd_ui(
    ui: &mut Ui,
    section: &mut ackee_engine::scene::render_extras::VatCrowdDesc,
    root: &Path,
    request: &mut Option<String>,
) {
    use ackee_engine::scene::render_extras::VatGridDesc;
    ui.horizontal(|ui| {
        ui.label("VAT");
        asset_field(ui, &mut section.vat, root);
    });
    ui.checkbox(&mut section.shadows, "Casts shadows");
    ui.label(format!(
        "{} members placed one by one",
        section.instances.len()
    ));
    let mut gridded = section.grid.is_some();
    if ui.checkbox(&mut gridded, "A grid of members").changed() {
        section.grid = gridded.then(VatGridDesc::default);
    }
    if let Some(grid) = &mut section.grid {
        egui::Grid::new("crowd grid")
            .num_columns(2)
            .spacing([10.0, 4.0])
            .show(ui, |ui| {
                ui.label("Columns");
                ui.add(egui::DragValue::new(&mut grid.columns).range(1..=200));
                ui.end_row();
                ui.label("Rows");
                ui.add(egui::DragValue::new(&mut grid.rows).range(1..=200));
                ui.end_row();
                drag(ui, "Spacing (m)", &mut grid.spacing, 0.05);
                ui.label("Clip");
                ui.text_edit_singleline(&mut grid.clip);
                ui.end_row();
                ui.label("Seed");
                ui.add(egui::DragValue::new(&mut grid.seed));
                ui.end_row();
            });
    }
    // The tool: which model to bake.
    let id = ui.id().with("vat tool");
    let mut model: String = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    ui.horizontal(|ui| {
        ui.label("Model");
        asset_field(ui, &mut model, root);
    });
    ui.data_mut(|d| d.insert_temp(id, model.clone()));
    if ui
        .add_enabled(!model.is_empty(), egui::Button::new("Bake"))
        .on_hover_text("Bake every clip of this skinned model into a VAT and use it")
        .clicked()
    {
        *request = Some(model);
    }
}

/// A `soft_body` section.
fn soft_body_ui(ui: &mut Ui, soft: &mut ackee_engine::scene::destruction::SoftBodyDesc) {
    egui::Grid::new("soft body")
        .num_columns(2)
        .spacing([10.0, 4.0])
        .show(ui, |ui| {
            ui.label("Cells across");
            ui.add(egui::DragValue::new(&mut soft.resolution).range(1..=12));
            ui.end_row();
            drag(ui, "Mass (kg)", &mut soft.mass, 0.1);
            drag(ui, "Edge compliance", &mut soft.edge_compliance, 0.0001);
            drag(
                ui,
                "Volume compliance",
                &mut soft.volume_compliance,
                0.0000001,
            );
            drag(ui, "Damping", &mut soft.damping, 0.01);
            drag(ui, "Friction", &mut soft.friction, 0.01);
            ui.label("Substeps");
            ui.add(egui::DragValue::new(&mut soft.substeps).range(1..=32));
            ui.end_row();
        });
}

fn drag(ui: &mut Ui, label: &str, value: &mut f32, speed: f32) {
    ui.label(label);
    ui.add(egui::DragValue::new(value).speed(speed).max_decimals(3));
    ui.end_row();
}

fn slider(ui: &mut Ui, label: &str, value: &mut f32, range: std::ops::RangeInclusive<f32>) {
    ui.label(label);
    ui.add(egui::Slider::new(value, range));
    ui.end_row();
}

fn vec3(ui: &mut Ui, label: &str, value: &mut [f32; 3], speed: f32) {
    ui.label(label);
    ui.horizontal(|ui| {
        let width = field_width(ui, 3);
        for (component, axis) in value.iter_mut().zip(["X", "Y", "Z"]) {
            widgets::axis_drag(
                ui,
                axis,
                egui::DragValue::new(component).speed(speed).max_decimals(3),
                width,
            );
        }
    });
    ui.end_row();
}

fn transform_ui(ui: &mut Ui, transform: &mut TransformDesc, editor: &Editor, entity: Entity) {
    grid(ui, "transform", |ui| {
        vec3(ui, "Position", &mut transform.translation, 0.05);
        match transform.look_at {
            Some(mut target) => {
                ui.label("Look at");
                ui.horizontal(|ui| {
                    for component in &mut target {
                        ui.add(egui::DragValue::new(component).speed(0.05).max_decimals(3));
                    }
                    if ui
                        .small_button("Use rotation")
                        .on_hover_text("Replace the target with fixed angles")
                        .clicked()
                    {
                        if let Some(live) = editor.transform(entity) {
                            transform.rotation = TransformDesc::from_transform(&live).rotation;
                        }
                        transform.look_at = None;
                    }
                });
                ui.end_row();
                if transform.look_at.is_some() {
                    transform.look_at = Some(target);
                }
            }
            None => vec3(ui, "Rotation", &mut transform.rotation, 0.5),
        }
        vec3(ui, "Scale", &mut transform.scale, 0.02);
    });
}

fn mesh_ui(ui: &mut Ui, mesh: &mut MeshDesc, asset_root: &std::path::Path) {
    let kinds = [
        "Cube",
        "Sphere",
        "Plane",
        "Capsule",
        "Model",
        "Virtual model",
    ];
    let current = match mesh {
        MeshDesc::Cube => 0,
        MeshDesc::Sphere => 1,
        MeshDesc::Plane { .. } => 2,
        MeshDesc::Capsule { .. } => 3,
        MeshDesc::Gltf(_) => 4,
        MeshDesc::Virtual(_) => 5,
    };
    let mut selected = current;
    grid(ui, "mesh", |ui| {
        ui.label("Shape");
        egui::ComboBox::from_id_salt("mesh_kind")
            .selected_text(kinds[current])
            .show_ui(ui, |ui| {
                for (i, kind) in kinds.iter().enumerate() {
                    ui.selectable_value(&mut selected, i, *kind);
                }
            });
        ui.end_row();
        match mesh {
            MeshDesc::Plane { uv_repeat } => drag(ui, "Texture repeat", uv_repeat, 0.05),
            MeshDesc::Capsule {
                radius,
                half_height,
            } => {
                drag(ui, "Radius", radius, 0.01);
                drag(ui, "Half height", half_height, 0.01);
            }
            MeshDesc::Gltf(path) | MeshDesc::Virtual(path) => {
                ui.label("Model");
                asset_field_of(ui, path, asset_root, Some(AssetKind::Model));
                ui.end_row();
            }
            MeshDesc::Cube | MeshDesc::Sphere => {}
        }
        if mesh.is_virtual() {
            virtual_rows(ui, mesh, asset_root);
        } else {
            // What the GPU-driven path will cull this mesh in. A mesh with none — one whose
            // file is missing, or that turns out to be skinned — draws through the vertex path
            // instead, and saying so here is the difference between "slow" and "not on that
            // path at all".
            ui.label("Meshlets");
            match meshlet_summary(mesh, asset_root) {
                Some((meshlets, triangles)) => {
                    ui.label(format!("{meshlets} ({triangles} triangles)"));
                }
                None => {
                    ui.label(RichText::new("none (vertex path)").weak());
                }
            }
            ui.end_row();
        }
    });
    if selected != current {
        // Switching between the two model kinds keeps the file: it is the same model either
        // way, and retyping the path to try it as virtual geometry would be a chore.
        let file = mesh.model().unwrap_or_default().to_owned();
        *mesh = match selected {
            0 => MeshDesc::Cube,
            1 => MeshDesc::Sphere,
            2 => MeshDesc::Plane { uv_repeat: 1.0 },
            3 => MeshDesc::Capsule {
                radius: 0.5,
                half_height: 0.5,
            },
            5 => MeshDesc::Virtual(file),
            _ => MeshDesc::Gltf(file),
        };
    }
}

/// What a virtual model costs: the clusters its DAG holds, how deep it is, and how many pages
/// stream.
///
/// Read out of the cooked `*.ackgeo` beside the model when there is one. Before the first cook
/// there is not, and the row says so rather than showing a zero — "not cooked yet" and "cooked
/// and empty" are very different things to be looking at.
fn virtual_rows(ui: &mut Ui, mesh: &MeshDesc, asset_root: &Path) {
    let Some(model) = mesh.model().filter(|path| !path.is_empty()) else {
        return;
    };
    ui.label("Clusters");
    match virtual_summary(&asset_root.join(model)) {
        Some(header) => {
            ui.label(format!(
                "{} over {} levels",
                thousands(header.clusters.len()),
                header.levels
            ));
            ui.end_row();
            ui.label("Source triangles");
            ui.label(thousands(header.source_triangles as usize));
            ui.end_row();
            ui.label("Pages");
            ui.label(format!(
                "{} ({} load with the model)",
                header.pages.len(),
                header.root_pages
            ));
            ui.end_row();
        }
        None => {
            ui.label(RichText::new("not cooked yet").weak());
            ui.end_row();
        }
    }
}

/// A count with thousands separators, since a cluster count is usually five or six digits.
fn thousands(count: usize) -> String {
    let digits = count.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            out.push(' ');
        }
        out.push(digit);
    }
    out
}

/// The cooked DAG beside a model, kept so the inspector can redraw without reading a file.
fn virtual_summary(model: &Path) -> Option<ackee_geometry::GeometryHeader> {
    use std::cell::RefCell;
    use std::collections::HashMap;

    thread_local! {
        static CACHE: RefCell<HashMap<PathBuf, Option<ackee_geometry::GeometryHeader>>> =
            RefCell::new(HashMap::new());
    }
    CACHE.with(|cache| {
        if let Some(known) = cache.borrow().get(model) {
            return known.clone();
        }
        let asset = ackee_geometry::geometry_name(&model.to_string_lossy());
        let header = std::fs::read(&asset)
            .ok()
            .and_then(|bytes| ackee_geometry::decode(&bytes).ok());
        cache.borrow_mut().insert(model.to_owned(), header.clone());
        header
    })
}

/// The meshlets a described mesh is cut into, and its triangles, or `None` for one that has
/// none: a skinned mesh, or a model that will not load.
///
/// Cutting a mesh is fast but not free, and the inspector redraws many times a second, so the
/// answer is kept. The key is the description, which is what decides the mesh — the same key
/// the engine's own render cache uses.
fn meshlet_summary(mesh: &MeshDesc, asset_root: &Path) -> Option<(usize, usize)> {
    use std::cell::RefCell;
    use std::collections::HashMap;

    thread_local! {
        static CACHE: RefCell<HashMap<String, Option<(usize, usize)>>> =
            RefCell::new(HashMap::new());
    }
    let key = format!("{mesh:?}");
    CACHE.with(|cache| {
        if let Some(known) = cache.borrow().get(&key) {
            return *known;
        }
        let data = match mesh {
            MeshDesc::Cube => Some(MeshData::cube(1.0)),
            MeshDesc::Sphere => Some(MeshData::sphere(0.5, 32, 16)),
            MeshDesc::Plane { uv_repeat } => Some(MeshData::plane(1.0, *uv_repeat)),
            MeshDesc::Capsule {
                radius,
                half_height,
            } => Some(MeshData::capsule(*radius, *half_height, 24, 8)),
            MeshDesc::Gltf(path) | MeshDesc::Virtual(path) if !path.is_empty() => {
                load_gltf(asset_root.join(path))
                    .ok()
                    .and_then(|model| model.primitives.first().map(|p| p.mesh.clone()))
            }
            MeshDesc::Gltf(_) | MeshDesc::Virtual(_) => None,
        };
        let summary = data.and_then(|mut data| {
            data.build_meshlets();
            data.meshlets
                .as_ref()
                .map(|meshlets| (meshlets.meshlets.len(), meshlets.triangle_count()))
        });
        cache.borrow_mut().insert(key, summary);
        summary
    })
}

/// A path field that accepts drops from the content browser.
pub(crate) fn asset_field(ui: &mut Ui, path: &mut String, asset_root: &Path) -> bool {
    asset_field_of(ui, path, asset_root, None)
}

/// Like [`asset_field`], accepting only assets of `kind` when given.
fn asset_field_of(
    ui: &mut Ui,
    path: &mut String,
    asset_root: &Path,
    kind: Option<AssetKind>,
) -> bool {
    let label = if path.is_empty() {
        "(drop here)".to_owned()
    } else {
        path.clone()
    };
    // As wide as the row has room for, less a Clear button's worth; a path longer than that
    // is cut short and shown whole on hover.
    let width = (room(ui) - 48.0).clamp(72.0, 220.0);
    let response = ui
        .add_sized(
            [width, theme::CONTROL],
            egui::Button::new(RichText::new(label).monospace()).truncate(),
        )
        .on_hover_text(match kind {
            Some(kind) => format!(
                "Drag a {} from the content browser",
                kind.label().to_lowercase()
            ),
            None => "Drag a file from the content browser".to_owned(),
        });
    if let Some(payload) = response.dnd_release_payload::<AssetPayload>()
        && kind.is_none_or(|kind| classify(&payload.0) == kind)
        && let Some(relative) = ackee_project::relative_to(&payload.0, asset_root)
    {
        *path = relative;
        return true;
    }
    false
}

fn collider_ui(ui: &mut Ui, collider: &mut ColliderDesc, asset_root: &Path, layers: &[String]) {
    grid(ui, "collider", |ui| {
        let kinds = [
            "Box",
            "Ball",
            "Capsule",
            "Cylinder",
            "Cone",
            "Rounded box",
            "Convex hull",
            "Triangle mesh",
            "Height field",
        ];
        let current = match collider.shape {
            ShapeDesc::Cuboid { .. } => 0,
            ShapeDesc::Ball { .. } => 1,
            ShapeDesc::Capsule { .. } => 2,
            ShapeDesc::Cylinder { .. } => 3,
            ShapeDesc::Cone { .. } => 4,
            ShapeDesc::RoundCuboid { .. } => 5,
            ShapeDesc::ConvexHull { .. } => 6,
            ShapeDesc::TriMesh { .. } => 7,
            ShapeDesc::HeightField { .. } => 8,
        };
        let mut selected = current;
        ui.label("Shape");
        egui::ComboBox::from_id_salt("collider_shape")
            .selected_text(kinds[current])
            .show_ui(ui, |ui| {
                for (i, kind) in kinds.iter().enumerate() {
                    ui.selectable_value(&mut selected, i, *kind);
                }
            });
        ui.end_row();
        if selected != current {
            // Mesh shapes keep the mesh when switching between them.
            let mesh = collider.shape.mesh().unwrap_or_default().to_owned();
            collider.shape = match selected {
                0 => ShapeDesc::Cuboid {
                    half_extents: [0.5; 3],
                },
                1 => ShapeDesc::Ball { radius: 0.5 },
                2 => ShapeDesc::Capsule {
                    half_height: 0.5,
                    radius: 0.5,
                },
                3 => ShapeDesc::Cylinder {
                    half_height: 0.5,
                    radius: 0.5,
                },
                4 => ShapeDesc::Cone {
                    half_height: 0.5,
                    radius: 0.5,
                },
                5 => ShapeDesc::RoundCuboid {
                    half_extents: [0.4; 3],
                    border_radius: 0.1,
                },
                6 => ShapeDesc::ConvexHull { mesh },
                7 => ShapeDesc::TriMesh { mesh },
                _ => ShapeDesc::HeightField {
                    size: [10.0, 1.0, 10.0],
                    rows: 2,
                    columns: 2,
                    heights: vec![0.0; 4],
                },
            };
        }
        match &mut collider.shape {
            ShapeDesc::Cuboid { half_extents } => vec3(ui, "Half extents", half_extents, 0.02),
            ShapeDesc::Ball { radius } => drag(ui, "Radius", radius, 0.01),
            ShapeDesc::Capsule {
                half_height,
                radius,
            }
            | ShapeDesc::Cylinder {
                half_height,
                radius,
            }
            | ShapeDesc::Cone {
                half_height,
                radius,
            } => {
                drag(ui, "Half height", half_height, 0.01);
                drag(ui, "Radius", radius, 0.01);
            }
            ShapeDesc::RoundCuboid {
                half_extents,
                border_radius,
            } => {
                vec3(ui, "Half extents", half_extents, 0.02);
                drag(ui, "Border radius", border_radius, 0.005);
            }
            ShapeDesc::ConvexHull { mesh } | ShapeDesc::TriMesh { mesh } => {
                ui.label("Mesh");
                asset_field_of(ui, mesh, asset_root, Some(AssetKind::Model));
                ui.end_row();
            }
            ShapeDesc::HeightField {
                size,
                rows,
                columns,
                ..
            } => {
                vec3(ui, "Size", size, 0.1);
                ui.label("Samples");
                ui.label(format!("{rows} x {columns}"));
                ui.end_row();
            }
        }
        ui.label("Material");
        let mut file = collider.material.clone().unwrap_or_default();
        ui.horizontal(|ui| {
            let changed =
                asset_field_of(ui, &mut file, asset_root, Some(AssetKind::PhysicsMaterial));
            if changed {
                collider.material = Some(file.clone());
            }
            if collider.material.is_some()
                && ui
                    .small_button("x")
                    .on_hover_text("Stop using the file")
                    .clicked()
            {
                collider.material = None;
            }
        });
        ui.end_row();
        if collider.material.is_some() {
            ui.label("");
            ui.label("Friction, restitution, density and combine rules come from the file");
            ui.end_row();
        } else {
            slider(ui, "Friction", &mut collider.friction, 0.0..=2.0);
            slider(ui, "Restitution", &mut collider.restitution, 0.0..=1.0);
            drag(ui, "Density", &mut collider.density, 0.05);
            combine_rule_ui(
                ui,
                "Friction combine",
                "friction_combine",
                &mut collider.friction_combine,
            );
            combine_rule_ui(
                ui,
                "Restitution combine",
                "restitution_combine",
                &mut collider.restitution_combine,
            );
        }
        ui.label("Sensor");
        ui.checkbox(&mut collider.sensor, "")
            .on_hover_text("Detects overlaps without colliding");
        ui.end_row();
        ui.label("Layer");
        let known = layers.contains(&collider.layer);
        egui::ComboBox::from_id_salt("collider_layer")
            .selected_text(if known {
                collider.layer.clone()
            } else {
                format!("{} (unknown: default)", collider.layer)
            })
            .show_ui(ui, |ui| {
                for layer in layers {
                    ui.selectable_value(&mut collider.layer, layer.clone(), layer);
                }
            })
            .response
            .on_hover_text("Collision layers and what collides with what: Project Settings");
        ui.end_row();
        ui.label("Force events (N)");
        ui.horizontal(|ui| {
            let mut on = collider.force_event_threshold.is_some();
            if ui
                .checkbox(&mut on, "")
                .on_hover_text("Publish ContactForce events when pushed harder than this")
                .changed()
            {
                collider.force_event_threshold = on.then_some(100.0);
            }
            if let Some(threshold) = &mut collider.force_event_threshold {
                ui.add(
                    egui::DragValue::new(threshold)
                        .speed(1.0)
                        .range(0.0..=f32::MAX),
                );
            }
        });
        ui.end_row();
    });
}

/// The ragdoll section: the component's settings, then the skeleton with its bones, the
/// Generate and Preview buttons, and the bones of the entity's ragdoll file, edited with undo.
/// The `skin:`, `eye:` and `teeth:` blocks of a face material, under the ordinary fields.
///
/// These three are `#[reflect(skip)]` on `MaterialDesc` — a skin has two dozen numbers and
/// they have no business in the generic grid above — so the block is drawn from its own
/// serialized form instead: every number becomes a drag field and every flag a checkbox, in
/// the order the struct declares them. It is not as pretty as a hand-written panel and it
/// cannot drift from the format, which for a block this size is the better trade.
fn face_material_ui(ui: &mut Ui, material: &mut MaterialDesc) {
    let template = material.template;
    let blocks: [(&str, bool); 3] = [
        ("skin", template == MaterialTemplate::Skin),
        ("eye", template.is_eye()),
        ("teeth", template == MaterialTemplate::Teeth),
    ];
    for (name, wanted) in blocks {
        if !wanted {
            continue;
        }
        let Some(mut value) = block_value(material, name) else {
            continue;
        };
        let mut changed = false;
        egui::CollapsingHeader::new(format!("{name} parameters"))
            .id_salt(format!("material_{name}"))
            .show(ui, |ui| {
                grid(ui, &format!("material_{name}_grid"), |ui| {
                    changed = json_grid(ui, &mut value);
                });
            });
        if changed {
            set_block_value(material, name, value);
        }
    }
}

/// One of the three blocks as JSON, filled in from its default when the material has none:
/// a `Skin` material with no `skin:` block is using the defaults, and the panel should show
/// them rather than nothing.
fn block_value(material: &MaterialDesc, name: &str) -> Option<serde_json::Value> {
    let value = match name {
        "skin" => serde_json::to_value(material.skin.clone().unwrap_or_default()),
        "eye" => serde_json::to_value(material.eye.clone().unwrap_or_default()),
        _ => serde_json::to_value(material.teeth.clone().unwrap_or_default()),
    };
    value.ok().filter(serde_json::Value::is_object)
}

fn set_block_value(material: &mut MaterialDesc, name: &str, value: serde_json::Value) {
    match name {
        "skin" => {
            if let Ok(block) = serde_json::from_value(value) {
                material.skin = Some(block);
            }
        }
        "eye" => {
            if let Ok(block) = serde_json::from_value(value) {
                material.eye = Some(block);
            }
        }
        _ => {
            if let Ok(block) = serde_json::from_value(value) {
                material.teeth = Some(block);
            }
        }
    }
}

/// A row per field of a JSON object: numbers drag, booleans tick, arrays of numbers get one
/// field each, and anything else is shown as text and left alone.
fn json_grid(ui: &mut Ui, value: &mut serde_json::Value) -> bool {
    let Some(object) = value.as_object_mut() else {
        return false;
    };
    let mut changed = false;
    for (name, field) in object.iter_mut() {
        ui.label(name.replace('_', " "));
        match field {
            serde_json::Value::Bool(flag) => {
                changed |= ui.checkbox(flag, "").changed();
            }
            serde_json::Value::Number(number) => {
                let mut current = number.as_f64().unwrap_or_default();
                if ui
                    .add(egui::DragValue::new(&mut current).speed(0.01))
                    .changed()
                    && let Some(written) = serde_json::Number::from_f64(current)
                {
                    *number = written;
                    changed = true;
                }
            }
            serde_json::Value::Array(items) => {
                ui.horizontal(|ui| {
                    for item in items.iter_mut() {
                        let Some(mut current) = item.as_f64() else {
                            continue;
                        };
                        if ui
                            .add(egui::DragValue::new(&mut current).speed(0.01))
                            .changed()
                            && let Some(written) = serde_json::Number::from_f64(current)
                        {
                            *item = serde_json::Value::Number(written);
                            changed = true;
                        }
                    }
                });
            }
            other => {
                ui.label(RichText::new(other.to_string()).weak());
            }
        }
        ui.end_row();
    }
    changed
}

/// The character an entity is: its file, the outfit it wears and whether its feet follow the
/// ground.
///
/// The variant list comes from the model the character names, so the combo offers the outfits
/// the glTF actually has rather than a free-text field that fails at spawn.
fn character_ui(
    ui: &mut Ui,
    character: &mut ackee_engine::scene::format::CharacterDesc,
    editor: &mut Editor,
    state: &mut UiState,
) {
    grid(ui, "character", |ui| {
        ui.label("Asset");
        asset_field_of(
            ui,
            &mut character.asset,
            editor.asset_root(),
            Some(AssetKind::Character),
        );
        ui.end_row();

        ui.label("Outfit");
        let variants = state
            .model
            .inspect(editor, &character.asset)
            .map(|inspection| inspection.variants.clone())
            .unwrap_or_default();
        let current = character
            .variant
            .clone()
            .unwrap_or_else(|| "default".into());
        egui::ComboBox::from_id_salt("character_variant")
            .selected_text(&current)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(character.variant.is_none(), "default")
                    .clicked()
                {
                    character.variant = None;
                }
                for variant in &variants {
                    if ui
                        .selectable_label(character.variant.as_deref() == Some(variant), variant)
                        .clicked()
                    {
                        character.variant = Some(variant.clone());
                    }
                }
            });
        ui.end_row();

        ui.label("Foot placement")
            .on_hover_text("The feet follow the ground under them: a ray per foot per tick");
        ui.checkbox(&mut character.foot_placement, "");
        ui.end_row();
    });
    // A character baked in the creator remembers the recipe it came from.
    if let Some(recipe) = crate::model::recipe_of(editor, &character.asset)
        && ui
            .button("Edit in the creator")
            .on_hover_text("Open the recipe this character was baked from")
            .clicked()
    {
        state.pending = Some(PendingAction::OpenCreator(Some(recipe)));
    }
}

/// Where a child entity rides on the parent's skeleton.
///
/// The joint combo is filled from the parent's skeleton and the parent character's named
/// sockets, which is exactly what the engine will look the name up in.
fn socket_ui(
    ui: &mut Ui,
    socket: &mut ackee_engine::scene::format::SocketDesc,
    editor: &mut Editor,
    entity: Entity,
) {
    let places: Vec<String> = match editor.parent_of(entity) {
        Some(parent) => {
            let named: Vec<String> = editor
                .character_asset(parent)
                .map(|asset| {
                    asset
                        .sockets
                        .iter()
                        .map(|socket| socket.name.clone())
                        .collect()
                })
                .unwrap_or_default();
            let joints = editor
                .skeleton_view(parent)
                .into_iter()
                .map(|joint| joint.name);
            named.into_iter().chain(joints).collect()
        }
        None => Vec::new(),
    };
    grid(ui, "socket", |ui| {
        ui.label("Joint");
        if places.is_empty() {
            ui.text_edit_singleline(&mut socket.joint);
        } else {
            egui::ComboBox::from_id_salt("socket_joint")
                .selected_text(if socket.joint.is_empty() {
                    "(none)"
                } else {
                    &socket.joint
                })
                .show_ui(ui, |ui| {
                    for place in &places {
                        if ui.selectable_label(socket.joint == *place, place).clicked() {
                            socket.joint = place.clone();
                        }
                    }
                });
        }
        ui.end_row();

        ui.label("Offset");
        vec3_row(ui, &mut socket.translation);
        ui.end_row();

        ui.label("Rotation");
        let mut euler = quat_to_euler(socket.rotation);
        if vec3_row(ui, &mut euler) {
            socket.rotation = euler_to_quat(euler);
        }
        ui.end_row();
    });
    if places.is_empty() {
        ui.label(
            RichText::new("The entity above has no skeleton: a socket rides on a parent's joint.")
                .weak(),
        );
    }
}

/// Three drag fields in a row, for an offset or an angle triple.
fn vec3_row(ui: &mut Ui, values: &mut [f32; 3]) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        for value in values.iter_mut() {
            changed |= ui.add(egui::DragValue::new(value).speed(0.01)).changed();
        }
    });
    changed
}

fn quat_to_euler(rotation: [f32; 4]) -> [f32; 3] {
    let quat = ackee_engine::core::math::Quat::from_array(rotation).normalize();
    let (x, y, z) = quat.to_euler(ackee_engine::core::math::EulerRot::XYZ);
    [x.to_degrees(), y.to_degrees(), z.to_degrees()]
}

fn euler_to_quat(euler: [f32; 3]) -> [f32; 4] {
    ackee_engine::core::math::Quat::from_euler(
        ackee_engine::core::math::EulerRot::XYZ,
        euler[0].to_radians(),
        euler[1].to_radians(),
        euler[2].to_radians(),
    )
    .normalize()
    .to_array()
}

fn ragdoll_ui(
    ui: &mut Ui,
    ragdoll: &mut RagdollDesc,
    editor: &mut Editor,
    state: &mut UiState,
    entity: Entity,
) {
    use ackee_engine::ragdoll::RagdollShape;

    let editing = editor.is_editing();
    grid(ui, "ragdoll", |ui| {
        ui.label("Asset");
        let mut path = ragdoll.asset.clone().unwrap_or_default();
        if asset_field_of(ui, &mut path, editor.asset_root(), Some(AssetKind::Ragdoll)) {
            ragdoll.asset = (!path.is_empty()).then_some(path);
        }
        ui.end_row();

        ui.label("Mode");
        let modes = ["Kinematic", "Dynamic", "Powered", "Partial"];
        let current = match ragdoll.mode {
            RagdollModeDesc::Kinematic => 0,
            RagdollModeDesc::Dynamic => 1,
            RagdollModeDesc::Powered => 2,
            RagdollModeDesc::Partial { .. } => 3,
        };
        let mut selected = current;
        egui::ComboBox::from_id_salt("ragdoll_mode")
            .selected_text(modes[current])
            .show_ui(ui, |ui| {
                for (i, mode) in modes.iter().enumerate() {
                    ui.selectable_value(&mut selected, i, *mode);
                }
            });
        ui.end_row();
        if selected != current {
            ragdoll.mode = match selected {
                0 => RagdollModeDesc::Kinematic,
                1 => RagdollModeDesc::Dynamic,
                2 => RagdollModeDesc::Powered,
                _ => RagdollModeDesc::Partial {
                    root_bone: "spine".into(),
                },
            };
        }
        if let RagdollModeDesc::Partial { root_bone } = &mut ragdoll.mode {
            ui.label("Root bone");
            ui.text_edit_singleline(root_bone);
            ui.end_row();
        }
        ui.label("Strength");
        ui.add(egui::Slider::new(&mut ragdoll.strength, 0.0..=1.0));
        ui.end_row();
        ui.label("On clients").on_hover_text(
            "Cosmetic: clients simulate their own from the server's hits and mode changes. Replicated: clients show the server's pose.",
        );
        egui::ComboBox::from_id_salt("ragdoll_network")
            .selected_text(match ragdoll.network {
                RagdollNetworkDesc::Cosmetic => "Cosmetic",
                RagdollNetworkDesc::Replicated => "Replicated",
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(
                    &mut ragdoll.network,
                    RagdollNetworkDesc::Cosmetic,
                    "Cosmetic",
                );
                ui.selectable_value(
                    &mut ragdoll.network,
                    RagdollNetworkDesc::Replicated,
                    "Replicated",
                );
            });
        ui.end_row();
        ui.label("Balance");
        ui.add(egui::Slider::new(&mut ragdoll.balance, 0.0..=1.0));
        ui.end_row();
        ui.label("Total mass");
        let mut mass = ragdoll.total_mass.unwrap_or(70.0);
        if ui
            .add(
                egui::DragValue::new(&mut mass)
                    .speed(0.5)
                    .range(1.0..=1000.0)
                    .suffix(" kg"),
            )
            .changed()
        {
            ragdoll.total_mass = Some(mass);
        }
        ui.end_row();
        ui.label("Get up (face down)");
        ui.text_edit_singleline(&mut ragdoll.get_up_face_down_clip);
        ui.end_row();
        ui.label("Get up (face up)");
        ui.text_edit_singleline(&mut ragdoll.get_up_face_up_clip);
        ui.end_row();
    });

    ui.horizontal(|ui| {
        if ui
            .add_enabled(editing, egui::Button::new("Generate"))
            .on_hover_text("Build a ragdoll from the skeleton and skin weights, save it next to the model and use it here (undoable)")
            .clicked()
        {
            state.pending = Some(PendingAction::GenerateRagdoll(entity));
        }
        let previewing = state
            .ragdoll_preview
            .as_ref()
            .is_some_and(|p| p.entity == entity);
        let label = if previewing { "Stop preview" } else { "Preview" };
        if ui
            .add_enabled(editing, egui::Button::new(label))
            .on_hover_text("Simulate the ragdoll loose in a copy of the scene for three seconds and draw where its bones go")
            .clicked()
        {
            state.pending = Some(PendingAction::PreviewRagdoll(entity));
        }
    });

    // The skeleton, parents first, marking joints that have bodies.
    let joints = editor.skeleton_view(entity);
    if joints.is_empty() {
        ui.label(RichText::new("No skeleton: the mesh isn't a skinned glTF").weak());
        return;
    }
    egui::CollapsingHeader::new("Skeleton")
        .id_salt("ragdoll_skeleton")
        .show(ui, |ui| {
            for joint in &joints {
                let marker = if joint.bone.is_some() { "●" } else { "○" };
                ui.label(format!(
                    "{}{marker} {}",
                    "    ".repeat(joint.depth),
                    joint.name
                ));
            }
        });

    // The file's bones, edited in place; every change is written through the editor with
    // undo (frames of one drag merge into one step).
    let Some(path) = editor.ragdoll_asset_path(entity) else {
        ui.label(RichText::new("Generate or name a ragdoll file to edit its bones").weak());
        return;
    };
    let cached = match &state.ragdoll_panel {
        Some((e, p, asset)) if *e == entity && *p == path => Some(asset.clone()),
        _ => None,
    };
    let asset = match cached {
        Some(asset) => asset,
        None => match editor.ragdoll_asset(entity) {
            Ok(asset) => {
                state.ragdoll_panel = Some((entity, path.clone(), asset.clone()));
                asset
            }
            Err(error) => {
                ui.label(RichText::new(error).color(theme::ERROR));
                return;
            }
        },
    };
    let mut edited = asset.clone();
    egui::CollapsingHeader::new(format!("Bones ({})", edited.bones.len()))
        .id_salt("ragdoll_bones")
        .show(ui, |ui| {
            ui.add_enabled_ui(editing, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Total mass");
                    ui.add(
                        egui::DragValue::new(&mut edited.total_mass)
                            .speed(0.5)
                            .range(1.0..=1000.0)
                            .suffix(" kg"),
                    );
                });
                for (index, bone) in edited.bones.iter_mut().enumerate() {
                    egui::CollapsingHeader::new(format!("{index}: {}", bone.bone))
                        .id_salt(("ragdoll_bone", index))
                        .show(ui, |ui| {
                            grid(ui, &format!("ragdoll_bone_{index}"), |ui| {
                                ui.label("Shape");
                                let kinds = ["Capsule", "Box", "Sphere"];
                                let current = match bone.shape {
                                    RagdollShape::Capsule { .. } => 0,
                                    RagdollShape::Box { .. } => 1,
                                    RagdollShape::Sphere { .. } => 2,
                                };
                                let mut selected = current;
                                egui::ComboBox::from_id_salt(("ragdoll_shape", index))
                                    .selected_text(kinds[current])
                                    .show_ui(ui, |ui| {
                                        for (i, kind) in kinds.iter().enumerate() {
                                            ui.selectable_value(&mut selected, i, *kind);
                                        }
                                    });
                                ui.end_row();
                                if selected != current {
                                    let extent = bone.shape.extent().max(0.05);
                                    bone.shape = match selected {
                                        0 => RagdollShape::Capsule {
                                            half_height: extent * 0.5,
                                            radius: extent * 0.5,
                                        },
                                        1 => RagdollShape::Box {
                                            half_extents: [extent * 0.5; 3],
                                        },
                                        _ => RagdollShape::Sphere { radius: extent },
                                    };
                                }
                                match &mut bone.shape {
                                    RagdollShape::Capsule {
                                        half_height,
                                        radius,
                                    } => {
                                        ui.label("Half height");
                                        ui.add(
                                            egui::DragValue::new(half_height)
                                                .speed(0.005)
                                                .range(0.0..=10.0),
                                        );
                                        ui.end_row();
                                        ui.label("Radius");
                                        ui.add(
                                            egui::DragValue::new(radius)
                                                .speed(0.005)
                                                .range(0.001..=10.0),
                                        );
                                        ui.end_row();
                                    }
                                    RagdollShape::Box { half_extents } => {
                                        ui.label("Half extents");
                                        ui.horizontal(|ui| {
                                            for value in half_extents.iter_mut() {
                                                ui.add(
                                                    egui::DragValue::new(value)
                                                        .speed(0.005)
                                                        .range(0.001..=10.0),
                                                );
                                            }
                                        });
                                        ui.end_row();
                                    }
                                    RagdollShape::Sphere { radius } => {
                                        ui.label("Radius");
                                        ui.add(
                                            egui::DragValue::new(radius)
                                                .speed(0.005)
                                                .range(0.001..=10.0),
                                        );
                                        ui.end_row();
                                    }
                                }
                                ui.label("Offset");
                                ui.horizontal(|ui| {
                                    for value in bone.offset.iter_mut() {
                                        ui.add(egui::DragValue::new(value).speed(0.005));
                                    }
                                });
                                ui.end_row();
                                ui.label("Rotation");
                                ui.horizontal(|ui| {
                                    for value in bone.rotation.iter_mut() {
                                        ui.add(egui::DragValue::new(value).speed(0.5).suffix("°"));
                                    }
                                });
                                ui.end_row();
                                ui.label("Mass share");
                                ui.add(
                                    egui::DragValue::new(&mut bone.mass_share)
                                        .speed(0.005)
                                        .range(0.0001..=1.0),
                                );
                                ui.end_row();
                                ui.label("Drive");
                                ui.add(egui::Slider::new(&mut bone.drive, 0.0..=2.0));
                                ui.end_row();
                                if let Some(joint) = &mut bone.joint {
                                    ui.label("Swing 1");
                                    ui.add(
                                        egui::DragValue::new(&mut joint.swing1)
                                            .speed(0.5)
                                            .range(0.0..=180.0)
                                            .suffix("°"),
                                    );
                                    ui.end_row();
                                    ui.label("Swing 2");
                                    ui.add(
                                        egui::DragValue::new(&mut joint.swing2)
                                            .speed(0.5)
                                            .range(0.0..=180.0)
                                            .suffix("°"),
                                    );
                                    ui.end_row();
                                    ui.label("Twist");
                                    ui.horizontal(|ui| {
                                        ui.add(
                                            egui::DragValue::new(&mut joint.twist[0])
                                                .speed(0.5)
                                                .range(-180.0..=0.0)
                                                .suffix("°"),
                                        );
                                        ui.add(
                                            egui::DragValue::new(&mut joint.twist[1])
                                                .speed(0.5)
                                                .range(0.0..=180.0)
                                                .suffix("°"),
                                        );
                                    });
                                    ui.end_row();
                                } else {
                                    ui.label("Joint");
                                    ui.label(RichText::new("root bone").weak());
                                    ui.end_row();
                                }
                            });
                        });
                }
            });
        });
    if editing && edited != asset {
        state.pending = Some(PendingAction::EditRagdoll {
            entity,
            asset: edited,
            label: "Edit ragdoll".into(),
            merge_key: Some("ragdoll".into()),
        });
    }
}

fn joint_ui(ui: &mut Ui, joint: &mut JointDesc, editor: &Editor) {
    grid(ui, "joint", |ui| {
        ui.label("Connected to");
        ui.horizontal(|ui| {
            let target = joint.other.and_then(|id| editor.entity_with_scene_id(id));
            let label = match (joint.other, target) {
                (None, _) => "(the world)".to_owned(),
                (Some(_), Some(entity)) => editor
                    .description(entity)
                    .and_then(|d| d.name.clone())
                    .unwrap_or_else(|| "(unnamed)".into()),
                (Some(id), None) => format!("(missing: id {id})"),
            };
            let response = ui
                .add(egui::Button::new(label).min_size(egui::vec2(140.0, 0.0)))
                .on_hover_text(
                    "Drag an entity from the hierarchy; its body is the joint's other side",
                );
            if let Some(payload) = response.dnd_release_payload::<RowPayload>()
                && let Some(id) = editor.saved_scene_id(payload.0)
            {
                joint.other = Some(id);
            }
            if joint.other.is_some() && ui.small_button("World").clicked() {
                joint.other = None;
            }
        });
        ui.end_row();

        let kinds = [
            "Fixed",
            "Revolute",
            "Prismatic",
            "Distance",
            "Rope",
            "Spherical",
            "Generic",
        ];
        let current = match joint.kind {
            JointKind::Fixed => 0,
            JointKind::Revolute { .. } => 1,
            JointKind::Prismatic { .. } => 2,
            JointKind::Distance { .. } => 3,
            JointKind::Rope { .. } => 4,
            JointKind::Spherical { .. } => 5,
            JointKind::Generic { .. } => 6,
        };
        let mut selected = current;
        ui.label("Kind");
        egui::ComboBox::from_id_salt("joint_kind")
            .selected_text(kinds[current])
            .show_ui(ui, |ui| {
                for (i, kind) in kinds.iter().enumerate() {
                    ui.selectable_value(&mut selected, i, *kind);
                }
            });
        ui.end_row();
        if selected != current {
            joint.kind = match selected {
                0 => JointKind::Fixed,
                1 => JointKind::Revolute { limits: None },
                2 => JointKind::Prismatic { limits: None },
                3 => JointKind::Distance { min: 0.5, max: 1.0 },
                4 => JointKind::Rope { max: 1.0 },
                5 => JointKind::Spherical {
                    swing1: None,
                    swing2: None,
                    twist: None,
                },
                _ => JointKind::Generic {
                    axes: [AxisMode::Locked; 6],
                },
            };
        }
        let optional_range =
            |ui: &mut Ui, label: &str, limits: &mut Option<[f32; 2]>, speed: f32| {
                ui.label(label);
                ui.horizontal(|ui| {
                    let mut on = limits.is_some();
                    if ui.checkbox(&mut on, "").changed() {
                        *limits = on.then_some([-45.0, 45.0]);
                    }
                    if let Some([min, max]) = limits {
                        ui.add(egui::DragValue::new(min).speed(speed).prefix("min "));
                        ui.add(egui::DragValue::new(max).speed(speed).prefix("max "));
                    }
                });
                ui.end_row();
            };
        match &mut joint.kind {
            JointKind::Fixed => {}
            JointKind::Revolute { limits } => optional_range(ui, "Limits (°)", limits, 0.5),
            JointKind::Prismatic { limits } => optional_range(ui, "Limits (m)", limits, 0.01),
            JointKind::Distance { min, max } => {
                drag(ui, "Min distance", min, 0.01);
                drag(ui, "Max distance", max, 0.01);
            }
            JointKind::Rope { max } => drag(ui, "Length", max, 0.01),
            JointKind::Spherical {
                swing1,
                swing2,
                twist,
            } => {
                for (label, swing) in [("Swing Y (°)", swing1), ("Swing Z (°)", swing2)] {
                    ui.label(label);
                    ui.horizontal(|ui| {
                        let mut on = swing.is_some();
                        if ui.checkbox(&mut on, "").changed() {
                            *swing = on.then_some(45.0);
                        }
                        if let Some(value) = swing {
                            ui.add(egui::DragValue::new(value).speed(0.5).range(0.0..=180.0));
                        }
                    });
                    ui.end_row();
                }
                optional_range(ui, "Twist (°)", twist, 0.5);
            }
            JointKind::Generic { axes } => {
                for (mode, name) in axes.iter_mut().zip([
                    "Linear X",
                    "Linear Y",
                    "Linear Z",
                    "Angular X",
                    "Angular Y",
                    "Angular Z",
                ]) {
                    ui.label(name);
                    ui.horizontal(|ui| {
                        let mut index = match mode {
                            AxisMode::Locked => 0,
                            AxisMode::Free => 1,
                            AxisMode::Limited(_) => 2,
                        };
                        egui::ComboBox::from_id_salt(("joint_axis", name))
                            .selected_text(["Locked", "Free", "Limited"][index])
                            .show_ui(ui, |ui| {
                                for (i, label) in ["Locked", "Free", "Limited"].iter().enumerate() {
                                    ui.selectable_value(&mut index, i, *label);
                                }
                            });
                        *mode = match (index, *mode) {
                            (0, _) => AxisMode::Locked,
                            (1, _) => AxisMode::Free,
                            (_, AxisMode::Limited(limits)) => AxisMode::Limited(limits),
                            _ => AxisMode::Limited([-1.0, 1.0]),
                        };
                        if let AxisMode::Limited([min, max]) = mode {
                            ui.add(egui::DragValue::new(min).speed(0.01));
                            ui.add(egui::DragValue::new(max).speed(0.01));
                        }
                    });
                    ui.end_row();
                }
            }
        }
        vec3(ui, "Anchor", &mut joint.anchor, 0.01);
        vec3(ui, "Axis", &mut joint.axis, 0.01);
        ui.label("Other anchor");
        ui.horizontal(|ui| {
            let mut set = joint.other_anchor.is_some();
            if ui
                .checkbox(&mut set, "")
                .on_hover_text("Off: wherever the anchor is when the joint is made")
                .changed()
            {
                joint.other_anchor = set.then_some([0.0; 3]);
            }
            if let Some(anchor) = &mut joint.other_anchor {
                for component in anchor.iter_mut() {
                    ui.add(egui::DragValue::new(component).speed(0.01));
                }
            }
        });
        ui.end_row();
        ui.label("Break force (N)");
        ui.horizontal(|ui| {
            let mut breaks = joint.break_force.is_some();
            if ui.checkbox(&mut breaks, "").changed() {
                joint.break_force = breaks.then_some(1_000.0);
            }
            if let Some(force) = &mut joint.break_force {
                ui.add(
                    egui::DragValue::new(force)
                        .speed(10.0)
                        .range(0.0..=f32::MAX),
                );
            }
        });
        ui.end_row();
        ui.label("Solver");
        egui::ComboBox::from_id_salt("joint_solver")
            .selected_text(format!("{:?}", joint.solver))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut joint.solver, JointSolver::Impulse, "Impulse");
                ui.selectable_value(&mut joint.solver, JointSolver::Multibody, "Multibody");
            });
        ui.end_row();
        ui.label("Collide connected");
        ui.checkbox(&mut joint.collide_connected, "");
        ui.end_row();

        let mut remove = None;
        for (index, motor) in joint.motors.iter_mut().enumerate() {
            ui.label(format!("Motor {}", index + 1));
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt(("joint_motor_axis", index))
                    .selected_text(format!("{:?}", motor.axis))
                    .show_ui(ui, |ui| {
                        for axis in JointAxisDesc::ALL {
                            ui.selectable_value(&mut motor.axis, axis, format!("{axis:?}"));
                        }
                    });
                if ui.small_button("x").clicked() {
                    remove = Some(index);
                }
            });
            ui.end_row();
            drag(ui, "  Target position", &mut motor.target_position, 0.1);
            drag(ui, "  Target velocity", &mut motor.target_velocity, 0.1);
            drag(ui, "  Stiffness", &mut motor.stiffness, 0.5);
            drag(ui, "  Damping", &mut motor.damping, 0.1);
        }
        if let Some(index) = remove {
            joint.motors.remove(index);
        }
        ui.label("");
        if ui.button("Add motor").clicked() {
            joint.motors.push(JointMotorDesc::default());
        }
        ui.end_row();
    });
}

fn combine_rule_ui(ui: &mut Ui, label: &str, id: &str, rule: &mut CombineRule) {
    ui.label(label);
    egui::ComboBox::from_id_salt(id)
        .selected_text(format!("{rule:?}"))
        .show_ui(ui, |ui| {
            for option in [
                CombineRule::Average,
                CombineRule::Min,
                CombineRule::Multiply,
                CombineRule::Max,
            ] {
                ui.selectable_value(rule, option, format!("{option:?}"));
            }
        });
    ui.end_row();
}

/// Where the prefab's copy of the next reflected component waits between a card's body
/// starting and `reflected_ui` drawing it.
fn baseline_id() -> egui::Id {
    egui::Id::new("ackee_inspector_baseline")
}

/// Tells the next `reflected_ui` what the entity's prefab says for the component it is about
/// to draw, so the rows the instance overrides can be marked and reset. `None` clears it.
fn with_baseline<T: Reflect>(ui: &Ui, baseline: Option<&T>) {
    let value: Option<PropertyValue> = baseline.map(Reflect::to_value);
    ui.data_mut(|data| data.insert_temp(baseline_id(), value));
}

/// An engine component edited through its reflected description. Mesh and collider shapes
/// keep their own editors; everything else comes from the fields' types and metadata.
pub(crate) fn reflected_ui<T: Reflect>(ui: &mut Ui, id: &str, target: &mut T, asset_root: &Path) {
    reflected_ui_except(ui, id, target, asset_root, &[]);
}

/// The same, without the named fields.
///
/// The scene settings panel uses it: a field it draws itself (an enum carrying a struct, which
/// the derive will not reflect) or gives a section of its own is named here, and everything
/// else comes from the description -- so a field added to `EnvironmentDesc` turns up in the
/// editor without anyone remembering to add a row for it.
pub(crate) fn reflected_ui_except<T: Reflect>(
    ui: &mut Ui,
    id: &str,
    target: &mut T,
    asset_root: &Path,
    except: &[&str],
) {
    reflected_ui_filtered(ui, id, target, asset_root, &|name| !except.contains(&name));
}

/// The same, with *only* the named fields, in the order the description declares them.
///
/// The settings panel's weather card uses it: the storm's three fields belong under their own
/// heading rather than in the grid with the clock, and splitting a description across two
/// grids is cheaper than hand-writing either of them.
pub(crate) fn reflected_ui_only<T: Reflect>(
    ui: &mut Ui,
    id: &str,
    target: &mut T,
    asset_root: &Path,
    only: &[&str],
) {
    reflected_ui_filtered(ui, id, target, asset_root, &|name| only.contains(&name));
}

fn reflected_ui_filtered<T: Reflect>(
    ui: &mut Ui,
    id: &str,
    target: &mut T,
    asset_root: &Path,
    keep: &dyn Fn(&str) -> bool,
) {
    let env = WidgetEnv {
        asset_root,
        entity_name: &|_| None,
    };
    let TypeDesc::Struct(desc) = T::type_desc() else {
        return;
    };
    let PropertyValue::Struct(mut fields) = target.to_value() else {
        return;
    };
    // What the prefab says, when this is an instance's copy of a prefab's component: taken,
    // so a struct drawn inside this one doesn't mistake it for its own.
    let baseline: Vec<(String, PropertyValue)> = match ui.data_mut(|data| {
        let taken: Option<PropertyValue> = data.get_temp(baseline_id()).flatten();
        data.insert_temp(baseline_id(), None::<PropertyValue>);
        taken
    }) {
        Some(PropertyValue::Struct(fields)) => fields,
        _ => Vec::new(),
    };
    let mut changed = false;
    // The labels get a share of the panel and no more: a long one is cut short (and shown
    // whole on hover) instead of pushing every row's value off the panel's edge, which is
    // what a narrow panel of long labels used to do.
    let label_width = (room(ui) * 0.36).clamp(LABEL_COLUMN, 150.0);
    grid(ui, id, |ui| {
        for (name, value) in fields.iter_mut() {
            let Some(field) = desc.fields.iter().find(|f| &f.name == name) else {
                continue;
            };
            if field.meta.flags.contains(FieldFlags::HIDDEN) || !keep(name.as_str()) {
                continue;
            }
            let prefab_value = baseline
                .iter()
                .find(|(baseline_name, _)| baseline_name == name)
                .map(|(_, value)| value);
            let overridden = prefab_value.is_some_and(|prefab| prefab != &*value);
            let text = if overridden {
                RichText::new(field_label(field)).color(theme::TEXT)
            } else {
                RichText::new(field_label(field))
            };
            // A row whose value is several rows (a struct's fields, a list) is as tall as
            // they are, and a grid centres what it is given in its row: asked for one row's
            // height, the value was put at the middle and ran down over the rows below it.
            // So a tall row is asked for at the height it had last frame, and laid out from
            // its top, with its label beside its first line.
            let row_id = ui.id().with(("reflected row", name.as_str()));
            let tall = ui
                .data(|data| data.get_temp::<f32>(row_id))
                .filter(|height| *height > theme::CONTROL + 4.0);
            let one_line = |ui: &mut Ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(label_width, theme::CONTROL),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_min_width(label_width);
                        ui.add(egui::Label::new(text).truncate())
                    },
                )
                .inner
            };
            let mut label = match tall {
                Some(height) => {
                    ui.allocate_ui_with_layout(
                        egui::vec2(label_width, height),
                        egui::Layout::top_down(egui::Align::LEFT),
                        one_line,
                    )
                    .inner
                }
                None => one_line(ui),
            };
            // The label resets an overridden row too: in a narrow inspector the button at the
            // row's end can be off the panel's edge.
            if let Some(prefab) = prefab_value.filter(|_| overridden) {
                label = label.interact(egui::Sense::click());
                let mut reset = false;
                label.context_menu(|ui| {
                    if ui
                        .button(format!("Reset to the prefab's {prefab}"))
                        .clicked()
                    {
                        reset = true;
                        ui.close();
                    }
                });
                if reset {
                    *value = prefab.clone();
                    changed = true;
                }
            }
            if overridden {
                // In the card's margin, so marked and unmarked labels stay aligned.
                ui.painter().circle_filled(
                    egui::pos2(label.rect.left() - 6.0, label.rect.center().y),
                    2.5,
                    theme::ACCENT,
                );
            }
            if let Some(tooltip) = &field.meta.tooltip {
                label.on_hover_text(tooltip);
            }
            let read_only = field.meta.flags.contains(FieldFlags::EDIT_READ_ONLY);
            let cell = ui.allocate_ui_with_layout(
                egui::vec2(room(ui), tall.unwrap_or(theme::CONTROL)),
                egui::Layout::left_to_right(match tall {
                    Some(_) => egui::Align::Min,
                    None => egui::Align::Center,
                }),
                |ui| {
                    changed |= ui
                        .add_enabled_ui(!read_only, |ui| {
                            value_widget(ui, &field.ty, &field.meta, value, &env)
                        })
                        .inner;
                    if let Some(prefab) = prefab_value.filter(|_| overridden)
                        && widgets::icon_button(
                            ui,
                            Icon::Undo,
                            &format!("Overrides the prefab's {prefab}. Click to go back to it."),
                        )
                        .clicked()
                    {
                        *value = prefab.clone();
                        changed = true;
                    }
                },
            );
            let height = cell.response.rect.height();
            ui.data_mut(|data| data.insert_temp(row_id, height));
            ui.end_row();
        }
    });
    if changed {
        // The widgets only produce values of the right types.
        let _ = target.apply(&PropertyValue::Struct(fields));
    }
}

/// `label`, or the field name with spaces: `linear_damping` becomes `Linear damping`.
fn field_label(field: &FieldDesc) -> String {
    if let Some(label) = &field.meta.label {
        return label.clone();
    }
    let text = field.name.replace('_', " ");
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => text,
    }
}

fn gameplay_component(
    ui: &mut Ui,
    editor: &mut Editor,
    state: &mut UiState,
    entity: Entity,
    component: &ComponentView,
) {
    let editing = editor.is_editing();
    // The language a component is written in is the engine's promise in one tag: Rust in the
    // mark's orange, C++ in its blue.
    let tag = component.language.as_deref().map(|language| {
        if language.starts_with("C++") {
            (language, theme::BLUE)
        } else if language.starts_with("Rust") {
            (language, Color32::from_rgb(0xF0, 0x8C, 0x50))
        } else {
            (language, theme::GRAPH)
        }
    });
    if filtered_out(ui, &component.type_name) {
        return;
    }
    let mut remove = false;
    let removable = editing && !component.inherited;
    // A prefab instance's component that sets its own properties (Phase 47a): marked, with
    // Apply and Revert for this component alone.
    let item =
        ackee_editor_core::prefab_edit::PrefabOverride::Component(component.type_name.clone());
    let overridden = editing
        && editor
            .prefab_overrides(entity)
            .is_ok_and(|items| items.contains(&item));
    let mut apply = false;
    let mut revert = false;
    widgets::card(
        ui,
        ("gameplay", &component.type_name),
        Icon::Code,
        tag.map_or(theme::TEXT_SECONDARY, |(_, color)| color),
        &component.type_name,
        tag,
        |ui| {
            if overridden {
                override_mark(ui);
            }
            if removable || overridden {
                widgets::kebab_menu(ui, |ui| {
                    if overridden {
                        if ui
                            .button("Apply to Prefab")
                            .on_hover_text("Write these properties into the prefab")
                            .clicked()
                        {
                            apply = true;
                        }
                        if ui
                            .button("Revert to Prefab")
                            .on_hover_text("Take this instance's properties off")
                            .clicked()
                        {
                            revert = true;
                        }
                    }
                    if removable && ui.button("Remove component").clicked() {
                        remove = true;
                    }
                });
            }
        },
        |ui| {
            if component.qualified.is_none() {
                ui.label(
                    RichText::new("No loaded gameplay module defines this component. Build the module to edit it.")
                        .color(theme::WARNING),
                );
            }
            // Properties grouped by category, in declaration order; hidden ones are skipped.
            let visible = |p: &&PropertyRow| !p.meta.flags.contains(FieldFlags::HIDDEN);
            let mut categories: Vec<Option<&str>> = Vec::new();
            for property in component.properties.iter().filter(visible) {
                let category = property.meta.category.as_deref();
                if !categories.contains(&category) {
                    categories.push(category);
                }
            }
            for category in categories {
                if let Some(category) = category {
                    ui.label(RichText::new(category).small().strong());
                }
                let id = format!("props_{}_{}", component.type_name, category.unwrap_or(""));
                grid(ui, &id, |ui| {
                    for property in component
                        .properties
                        .iter()
                        .filter(visible)
                        .filter(|p| p.meta.category.as_deref() == category)
                    {
                        property_row(ui, editor, state, entity, component, property, editing);
                    }
                });
            }
        },
    );
    if remove {
        let result = editor.remove_component(entity, &component.type_name);
        state.report(result);
    }
    if apply {
        state.report(editor.apply_override(entity, &item));
    }
    if revert {
        state.report(editor.revert_override(entity, &item));
    }
}

fn property_row(
    ui: &mut Ui,
    editor: &mut Editor,
    state: &mut UiState,
    entity: Entity,
    component: &ComponentView,
    property: &PropertyRow,
    editing: bool,
) {
    let label = RichText::new(&property.name);
    let label = if property.overridden {
        label.strong()
    } else {
        label
    };
    let origin = if property.overridden {
        "set in the scene"
    } else {
        "component default"
    };
    let hover = match &property.meta.tooltip {
        Some(tooltip) => format!("{tooltip}\n\n{}, {origin}", property.ty),
        None => format!("{}, {origin}", property.ty),
    };
    ui.label(label).on_hover_text(hover);
    ui.horizontal(|ui| {
        let mut value = property.value.clone();
        let read_only = property.meta.flags.contains(FieldFlags::EDIT_READ_ONLY);
        let changed = ui
            .add_enabled_ui(!read_only, |ui| {
                let env = WidgetEnv {
                    asset_root: editor.asset_root(),
                    entity_name: &|bits| {
                        let desc = editor.description(Entity::from_bits(bits))?;
                        Some(desc.name.unwrap_or_else(|| "(unnamed)".into()))
                    },
                };
                value_widget(ui, &property.ty, &property.meta, &mut value, &env)
            })
            .inner;
        if changed {
            // With several entities selected, every one with the component changes.
            let targets = if editor.is_selected(entity) {
                editor.selected()
            } else {
                vec![entity]
            };
            let result = editor.set_property_many(
                &targets,
                &component.type_name,
                &property.name,
                value,
                Some("property".into()),
            );
            state.report(result);
        }
        if editing
            && property.overridden
            && ui
                .small_button("Reset")
                .on_hover_text("Use the component's default")
                .clicked()
        {
            let result = editor.reset_property(entity, &component.type_name, &property.name);
            state.report(result);
        }
    });
    ui.end_row();
}

fn drag_value<N: egui::emath::Numeric>(
    ui: &mut Ui,
    value: &mut N,
    meta: &FieldMeta,
    speed: f64,
    decimals: usize,
) -> bool {
    let mut widget = egui::DragValue::new(value)
        .speed(meta.step.unwrap_or(speed))
        .max_decimals(decimals);
    if let Some((min, max)) = meta.range {
        widget = widget.range(min..=max);
    }
    ui.add(widget).changed()
}

fn floats(ui: &mut Ui, values: &mut [f32], labels: &[&str], meta: &FieldMeta) -> bool {
    let mut changed = false;
    let width = field_width(ui, values.len());
    for (i, component) in values.iter_mut().enumerate() {
        let mut widget = egui::DragValue::new(component)
            .speed(meta.step.unwrap_or(0.05))
            .max_decimals(3);
        if let Some((min, max)) = meta.range {
            widget = widget.range(min..=max);
        }
        changed |= match labels.get(i) {
            Some(label) => widgets::axis_drag(ui, label, widget, width),
            None => ui.add(widget),
        }
        .changed();
    }
    changed
}

/// Edits a reflected value in place. Returns whether it changed.
/// What value widgets need besides the value itself.
/// The inspector's widget for a value of `ty`, for panels that edit reflected values outside an
/// entity (the Systems panel's module resources). Entity fields show their bits.
pub(crate) fn plain_value_widget(
    ui: &mut Ui,
    asset_root: &Path,
    ty: &TypeDesc,
    meta: &FieldMeta,
    value: &mut PropertyValue,
) -> bool {
    let env = WidgetEnv {
        asset_root,
        entity_name: &|_| None,
    };
    value_widget(ui, ty, meta, value, &env)
}

struct WidgetEnv<'a> {
    /// Asset fields store paths relative to it.
    asset_root: &'a Path,
    /// The name of the entity with these bits, if it exists.
    entity_name: &'a dyn Fn(u64) -> Option<String>,
}

fn value_widget(
    ui: &mut Ui,
    ty: &TypeDesc,
    meta: &FieldMeta,
    value: &mut PropertyValue,
    env: &WidgetEnv<'_>,
) -> bool {
    match (ty, value) {
        (TypeDesc::Array(element), PropertyValue::Array(items))
            if meta.hint.as_deref() == Some("optional") =>
        {
            let mut set = !items.is_empty();
            let mut changed = false;
            ui.horizontal(|ui| {
                if ui.checkbox(&mut set, "").changed() {
                    changed = true;
                    if set {
                        items.push(match PropertyValue::default_for(element) {
                            // Optional numbers (masses, durations) start at one.
                            PropertyValue::F32(_) => PropertyValue::F32(1.0),
                            other => other,
                        });
                    } else {
                        items.clear();
                    }
                }
                if let Some(item) = items.first_mut() {
                    let inner = FieldMeta {
                        hint: None,
                        ..meta.clone()
                    };
                    changed |= value_widget(ui, element, &inner, item, env);
                }
            });
            changed
        }
        (_, PropertyValue::F32(v)) if meta.range.is_some() => {
            let (min, max) = meta.range.expect("checked");
            // The rail takes what the row has left once its number is beside it; a row with
            // no room for a rail worth dragging keeps the number, which drags as well.
            let rail = room(ui) - 62.0;
            if rail < 30.0 {
                return ui
                    .add(
                        egui::DragValue::new(v)
                            .range(min as f32..=max as f32)
                            .speed(meta.step.unwrap_or((max - min) / 200.0))
                            .max_decimals(3),
                    )
                    .changed();
            }
            ui.spacing_mut().slider_width = rail.min(180.0);
            ui.add(egui::Slider::new(v, min as f32..=max as f32))
                .changed()
        }
        (_, PropertyValue::Vec3(v)) if meta.hint.as_deref() == Some("color") => {
            let mut changed = ui.color_edit_button_rgb(v).changed();
            // The three numbers share what the swatch left of the row, so the last of them
            // is on the panel and not past its edge.
            let gaps = ui.spacing().item_spacing.x * 2.0;
            let width = ((room(ui) - gaps) / 3.0).min(56.0);
            if width < 30.0 {
                // No room for numbers anyone could read: the swatch opens them.
                return changed;
            }
            ui.spacing_mut().button_padding.x = 3.0;
            for component in v.iter_mut() {
                changed |= ui
                    .add_sized(
                        [width, theme::CONTROL],
                        egui::DragValue::new(component)
                            .speed(0.01)
                            .range(0.0..=100.0)
                            .max_decimals(2),
                    )
                    .changed();
            }
            changed
        }
        (_, PropertyValue::Asset(path)) => {
            let mut changed = asset_field(ui, path, env.asset_root);
            if !path.is_empty() && ui.small_button("Clear").clicked() {
                path.clear();
                changed = true;
            }
            changed
        }
        (_, PropertyValue::Bool(v)) => ui.checkbox(v, "").changed(),
        (_, PropertyValue::I32(v)) => drag_value(ui, v, meta, 1.0, 0),
        (_, PropertyValue::I64(v)) => drag_value(ui, v, meta, 1.0, 0),
        (_, PropertyValue::U32(v)) => drag_value(ui, v, meta, 1.0, 0),
        (_, PropertyValue::U64(v)) => drag_value(ui, v, meta, 1.0, 0),
        (_, PropertyValue::F32(v)) => drag_value(ui, v, meta, 0.05, 3),
        (_, PropertyValue::F64(v)) => drag_value(ui, v, meta, 0.05, 4),
        (_, PropertyValue::Vec2(v)) => floats(ui, v, &["X", "Y"], meta),
        (_, PropertyValue::Vec3(v)) => floats(ui, v, &["X", "Y", "Z"], meta),
        (_, PropertyValue::Vec4(v)) => floats(ui, v, &["X", "Y", "Z", "W"], meta),
        (_, PropertyValue::Quat(v)) => {
            let fine = FieldMeta {
                step: Some(0.01),
                ..FieldMeta::default()
            };
            let changed = floats(ui, v, &[], &fine);
            if changed {
                let length = v.iter().map(|x| x * x).sum::<f32>().sqrt();
                if length > 1e-6 {
                    v.iter_mut().for_each(|x| *x /= length);
                }
            }
            changed
        }
        (_, PropertyValue::Color(v)) => ui.color_edit_button_rgba_unmultiplied(v).changed(),
        (_, PropertyValue::Mat4(v)) => {
            let mut changed = false;
            ui.vertical(|ui| {
                for row in 0..4 {
                    ui.horizontal(|ui| {
                        for column in 0..4 {
                            changed |= ui
                                .add(
                                    egui::DragValue::new(&mut v[column * 4 + row])
                                        .speed(0.01)
                                        .max_decimals(3),
                                )
                                .changed();
                        }
                    });
                }
            });
            changed
        }
        (_, PropertyValue::String(text)) => ui
            .add(egui::TextEdit::singleline(text).desired_width(160.0))
            .changed(),
        (_, PropertyValue::Entity(bits)) => {
            let label = match *bits {
                0 => "(none)".to_owned(),
                bits => (env.entity_name)(bits).unwrap_or_else(|| "(missing)".into()),
            };
            let response = ui
                .add(egui::Button::new(label).min_size(egui::vec2(160.0, 0.0)))
                .on_hover_text("Drag an entity from the hierarchy");
            let mut changed = false;
            if let Some(payload) = response.dnd_release_payload::<RowPayload>() {
                *bits = payload.0.to_bits();
                changed = true;
            }
            if *bits != 0 && ui.small_button("Clear").clicked() {
                *bits = 0;
                changed = true;
            }
            changed
        }
        (TypeDesc::Enum(desc), PropertyValue::Enum(v)) => {
            let mut changed = false;
            let current = desc.name_of(*v).unwrap_or("?").to_owned();
            egui::ComboBox::from_id_salt(ui.next_auto_id())
                .selected_text(current)
                .show_ui(ui, |ui| {
                    for (name, option) in &desc.values {
                        changed |= ui.selectable_value(v, *option, name).changed();
                    }
                });
            changed
        }
        (TypeDesc::Struct(desc), PropertyValue::Struct(fields)) => {
            let mut changed = false;
            ui.vertical(|ui| {
                for (name, field_value) in fields.iter_mut() {
                    let Some(field) = desc.fields.iter().find(|f| &f.name == name) else {
                        continue;
                    };
                    if field.meta.flags.contains(FieldFlags::HIDDEN) {
                        continue;
                    }
                    ui.horizontal(|ui| {
                        let label = ui.label(
                            RichText::new(field_label(field))
                                .small()
                                .color(theme::TEXT_TERTIARY),
                        );
                        if let Some(tooltip) = &field.meta.tooltip {
                            label.on_hover_text(tooltip);
                        }
                        changed |= value_widget(ui, &field.ty, &field.meta, field_value, env);
                    });
                }
            });
            changed
        }
        (
            TypeDesc::Array(element) | TypeDesc::FixedArray(element, _),
            PropertyValue::Array(items),
        ) => {
            let growable = matches!(ty, TypeDesc::Array(_));
            let mut changed = false;
            let mut remove = None;
            ui.vertical(|ui| {
                for (i, item) in items.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(i.to_string()).small().weak());
                        changed |= value_widget(ui, element, meta, item, env);
                        if growable && ui.small_button("x").on_hover_text("Remove").clicked() {
                            remove = Some(i);
                        }
                    });
                }
                if growable && ui.small_button("+ Add").clicked() {
                    items.push(PropertyValue::default_for(element));
                    changed = true;
                }
            });
            if let Some(i) = remove {
                items.remove(i);
                changed = true;
            }
            changed
        }
        _ => {
            ui.label(RichText::new("(unsupported)").weak());
            false
        }
    }
}

fn add_component_menu(
    ui: &mut Ui,
    editor: &mut Editor,
    state: &mut UiState,
    entity: Entity,
    desc: &mut EntityDesc,
) {
    let add = widgets::button(
        ui,
        Some(Icon::Plus),
        "Add component",
        widgets::ButtonKind::Accent,
    );
    egui::Popup::menu(&add).show(|ui| {
        ui.label(RichText::new("Engine").weak());
        type AddComponent = fn(&mut EntityDesc);
        let engine: [(&str, bool, AddComponent); 54] = [
            ("Mesh", desc.mesh.is_some(), |d| {
                d.mesh = Some(MeshDesc::Cube)
            }),
            ("Material", desc.material.is_some(), |d| {
                d.material = Some(MaterialDesc::default())
            }),
            ("Camera", desc.camera.is_some(), |d| {
                d.camera = Some(CameraDesc::default())
            }),
            ("Directional Light", desc.directional_light.is_some(), |d| {
                d.directional_light = Some(LightDesc::default());
            }),
            ("Point Light", desc.point_light.is_some(), |d| {
                d.point_light = Some(PointLightDesc::default());
            }),
            ("Spot Light", desc.spot_light.is_some(), |d| {
                d.spot_light = Some(SpotLightDesc::default());
            }),
            ("Rect Light", desc.rect_light.is_some(), |d| {
                d.rect_light = Some(RectLightDesc::default());
            }),
            ("Disc Light", desc.disc_light.is_some(), |d| {
                d.disc_light = Some(DiscLightDesc::default());
            }),
            ("Light Probes", desc.light_probes.is_some(), |d| {
                d.light_probes = Some(LightProbesDesc::default());
            }),
            ("Reflection Probe", desc.reflection_probe.is_some(), |d| {
                d.reflection_probe = Some(ReflectionProbeDesc::default());
            }),
            ("Planar Reflection", desc.planar_reflection.is_some(), |d| {
                d.planar_reflection =
                    Some(ackee_engine::scene::format::PlanarReflectionDesc::default());
            }),
            ("Sky Atmosphere", desc.sky_atmosphere.is_some(), |d| {
                d.sky_atmosphere = Some(AtmosphereDesc::default());
            }),
            ("Fog Volume", desc.fog_volume.is_some(), |d| {
                d.fog_volume = Some(FogVolumeDesc::default());
            }),
            ("Decal", desc.decal.is_some(), |d| {
                d.decal = Some(DecalDesc::default());
            }),
            ("Render Volume", desc.render_volume.is_some(), |d| {
                d.render_volume = Some(RenderVolumeDesc::default())
            }),
            ("Terrain", desc.terrain.is_some(), |d| {
                d.terrain = Some(TerrainDesc::default())
            }),
            ("Streaming Source", desc.streaming_source.is_some(), |d| {
                d.streaming_source = Some(StreamingSourceDesc::default())
            }),
            ("Rigid Body", desc.rigid_body.is_some(), |d| {
                d.rigid_body = Some(RigidBodyDesc::default())
            }),
            ("Collider", desc.collider.is_some(), |d| {
                d.collider = Some(ColliderDesc::default())
            }),
            (
                "Character Controller",
                desc.character_controller.is_some(),
                |d| {
                    d.character_controller = Some(CharacterControllerDesc::default());
                },
            ),
            ("Replicated", desc.replicated.is_some(), |d| {
                d.replicated = Some(ReplicatedDesc::default())
            }),
            ("Sprite", desc.sprite.is_some(), |d| {
                d.sprite = Some(SpriteDesc::default())
            }),
            ("2D Camera", desc.camera_2d.is_some(), |d| {
                d.camera_2d = Some(Camera2dDesc::default())
            }),
            ("Particles", desc.particles.is_some(), |d| {
                d.particles = Some(ParticlesDesc::default())
            }),
            ("Trail", desc.trail.is_some(), |d| {
                d.trail = Some(ackee_engine::scene::format::TrailDesc::default())
            }),
            ("Wind Zone", desc.wind_zone.is_some(), |d| {
                d.wind_zone = Some(WindZoneDesc::default())
            }),
            ("Wind Motor", desc.wind_motor.is_some(), |d| {
                d.wind_motor = Some(Default::default())
            }),
            ("Weather Volume", desc.weather_volume.is_some(), |d| {
                d.weather_volume = Some(Default::default())
            }),
            ("Storm Cell", desc.storm_cell.is_some(), |d| {
                d.storm_cell = Some(Default::default())
            }),
            ("Gameplay Tags", desc.tags.is_some(), |d| {
                d.tags = Some(Vec::new())
            }),
            ("Attributes", desc.attributes.is_some(), |d| {
                d.attributes = Some(Default::default())
            }),
            ("Smart Object", desc.smart_object.is_some(), |d| {
                d.smart_object = Some(Default::default())
            }),
            ("State Machine", desc.state_machine.is_some(), |d| {
                d.state_machine = Some(ackee_engine::scene::ai::StateMachineDesc {
                    running: true,
                    ..Default::default()
                })
            }),
            ("Abilities", desc.abilities.is_some(), |d| {
                d.abilities = Some(Vec::new())
            }),
            ("Camera Rig", desc.camera_rig.is_some(), |d| {
                d.camera_rig = Some(Default::default())
            }),
            ("Cinematic Camera", desc.cine_camera.is_some(), |d| {
                d.cine_camera = Some(Default::default())
            }),
            ("Pawn", desc.pawn.is_some(), |d| {
                d.pawn = Some(Default::default())
            }),
            ("Destructible", desc.destructible.is_some(), |d| {
                d.destructible = Some(Default::default())
            }),
            ("Soft Body", desc.soft_body.is_some(), |d| {
                d.soft_body = Some(Default::default())
            }),
            ("Lens Flare", desc.lens_flare.is_some(), |d| {
                d.lens_flare = Some(Default::default())
            }),
            ("Crowd", desc.vat_crowd.is_some(), |d| {
                d.vat_crowd = Some(Default::default())
            }),
            ("Blockout", desc.blockout.is_some(), |d| {
                d.blockout = Some(Default::default())
            }),
            ("Spline", desc.spline.is_some(), |d| {
                d.spline = Some(ackee_engine::scene::level_design::SplineDesc {
                    points: vec![
                        Default::default(),
                        ackee_engine::scene::level_design::SplinePointDesc {
                            position: [0.0, 0.0, -5.0],
                            ..Default::default()
                        },
                    ],
                    ..Default::default()
                })
            }),
            ("Impostor", desc.impostor.is_some(), |d| {
                d.impostor = Some(Default::default())
            }),
            ("Reverb Zone", desc.reverb_zone.is_some(), |d| {
                d.reverb_zone = Some(ReverbZoneDesc::default())
            }),
            ("Streaming Volume", desc.streaming_volume.is_some(), |d| {
                d.streaming_volume =
                    Some(ackee_engine::scene::format::StreamingVolumeDesc::default())
            }),
            ("Room", desc.room.is_some(), |d| {
                d.room = Some(RoomDesc::default())
            }),
            ("Portal", desc.portal.is_some(), |d| {
                d.portal = Some(PortalDesc::default())
            }),
            ("Nav Link", desc.nav_link.is_some(), |d| {
                d.nav_link = Some(ackee_engine::scene::navigation::NavLinkDesc::default())
            }),
            ("Nav Area", desc.nav_area.is_some(), |d| {
                d.nav_area = Some(ackee_engine::scene::navigation::NavAreaDesc::default())
            }),
            ("Animator", desc.animator.is_some(), |d| {
                d.animator = Some(AnimatorDesc::default())
            }),
            ("Ragdoll", desc.ragdoll.is_some(), |d| {
                d.ragdoll = Some(RagdollDesc::default())
            }),
            ("Character", desc.character.is_some(), |d| {
                d.character = Some(ackee_engine::scene::format::CharacterDesc {
                    asset: String::new(),
                    variant: None,
                    foot_placement: false,
                })
            }),
            ("Socket", desc.socket.is_some(), |d| {
                d.socket = Some(ackee_engine::scene::format::SocketDesc::default())
            }),
        ];
        for (label, present, add) in engine {
            if ui.add_enabled(!present, egui::Button::new(label)).clicked() {
                add(desc);
                ui.close();
            }
        }
        ui.separator();
        ui.label(RichText::new("Gameplay").weak());
        let types = editor.component_types();
        if types.is_empty() {
            ui.label("No gameplay modules loaded");
        }
        let present: Vec<String> = editor
            .components(entity)
            .into_iter()
            .map(|c| c.type_name)
            .collect();
        for (name, qualified) in types {
            let has = present.contains(&name);
            if ui
                .add_enabled(!has, egui::Button::new(&name))
                .on_hover_text(qualified)
                .clicked()
            {
                let result = editor.add_component(entity, &name);
                state.report(result);
                ui.close();
            }
        }
    });
}

/// While a prefab is open on its own (Phase 47a): which, and the way back to the scene.
fn prefab_banner(ui: &mut Ui, editor: &mut Editor, state: &mut UiState) {
    let Some(prefab) = editor.editing_prefab().map(Path::to_path_buf) else {
        return;
    };
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(format!(
                "Editing prefab {}",
                prefab.file_name().unwrap_or_default().to_string_lossy()
            ))
            .strong(),
        );
        if ui.button("Save").clicked() {
            state.report(editor.save());
        }
        if ui.button("Back to Scene").clicked() {
            state.report(editor.close_prefab());
        }
    });
    ui.separator();
}

/// A prefab instance's overrides, each applied to the prefab or reverted on its own (47a).
fn prefab_overrides(ui: &mut Ui, editor: &mut Editor, state: &mut UiState, entity: Entity) {
    use ackee_editor_core::prefab_edit::PrefabOverride;
    let Ok(overrides) = editor.prefab_overrides(entity) else {
        return;
    };
    if overrides.is_empty()
        || editor
            .description(entity)
            .is_none_or(|d| d.prefab.is_none())
    {
        return;
    }
    egui::CollapsingHeader::new(format!("Overrides ({})", overrides.len()))
        .id_salt("prefab overrides")
        .show(ui, |ui| {
            for item in overrides {
                let name = match &item {
                    PrefabOverride::Section(name) | PrefabOverride::Component(name) => name.clone(),
                };
                ui.horizontal(|ui| {
                    ui.label(name);
                    if ui
                        .small_button("Apply")
                        .on_hover_text("Write it into the prefab: every instance gets it")
                        .clicked()
                    {
                        state.report(editor.apply_override(entity, &item));
                    }
                    if ui
                        .small_button("Revert")
                        .on_hover_text("Take it off this instance: the prefab's shows through")
                        .clicked()
                    {
                        state.report(editor.revert_override(entity, &item));
                    }
                });
            }
        });
}
