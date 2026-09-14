//! The inspector: every component of the selected entity. Engine components are edited
//! through the scene description; gameplay components (C++ or Rust) through reflection.

use ackee_editor_core::assets::{AssetKind, classify};
use ackee_editor_core::{ComponentView, Editor, PropertyRow};
use ackee_engine::ecs::Entity;
use std::path::Path;

use ackee_engine::reflect::{FieldDesc, FieldFlags, FieldMeta, PropertyValue, Reflect, TypeDesc};
use ackee_engine::scene::format::{
    AnimatorDesc, AxisMode, Camera2dDesc, CameraDesc, CharacterControllerDesc, ColliderDesc,
    CombineRule, DEFAULT_LAYER, EntityDesc, JointAxisDesc, JointDesc, JointKind, JointMotorDesc,
    JointSolver, LightDesc, LightProbesDesc, MaterialDesc, MeshDesc, ParticlesDesc, PointLightDesc,
    RigidBodyDesc, ShapeDesc, SpotLightDesc, SpriteDesc, TransformDesc,
};
use egui::{Color32, RichText, Ui};

use crate::app::UiState;
use crate::hierarchy::RowPayload;
use crate::viewport::AssetPayload;

pub fn show(ui: &mut Ui, editor: &mut Editor, state: &mut UiState) {
    let Some(entity) = editor.selection() else {
        ui.add_space(8.0);
        ui.label(RichText::new("Select an entity in the viewport or hierarchy.").weak());
        return;
    };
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
    let layer_names: Vec<String> = editor
        .collision_layers()
        .map(|layers| layers.names().to_vec())
        .unwrap_or_else(|_| vec![DEFAULT_LAYER.to_owned()]);

    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            header(ui, editor, state, entity, &desc);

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
                    |ui, material| reflected_ui(ui, "material", material, editor.asset_root()),
                );
                optional(
                    ui,
                    "Camera",
                    &mut desc.camera,
                    !inherited(|t| t.camera.is_some()),
                    |ui, camera| reflected_ui(ui, "camera", camera, editor.asset_root()),
                );
                optional(
                    ui,
                    "Directional Light",
                    &mut desc.directional_light,
                    !inherited(|t| t.directional_light.is_some()),
                    |ui, light| reflected_ui(ui, "light", light, editor.asset_root()),
                );
                optional(
                    ui,
                    "Point Light",
                    &mut desc.point_light,
                    !inherited(|t| t.point_light.is_some()),
                    |ui, light| reflected_ui(ui, "point light", light, editor.asset_root()),
                );
                optional(
                    ui,
                    "Spot Light",
                    &mut desc.spot_light,
                    !inherited(|t| t.spot_light.is_some()),
                    |ui, light| reflected_ui(ui, "spot light", light, editor.asset_root()),
                );
                optional(
                    ui,
                    "Light Probes",
                    &mut desc.light_probes,
                    !inherited(|t| t.light_probes.is_some()),
                    |ui, probes| reflected_ui(ui, "light probes", probes, editor.asset_root()),
                );
                optional(
                    ui,
                    "Rigid Body",
                    &mut desc.rigid_body,
                    !inherited(|t| t.rigid_body.is_some()),
                    |ui, body| reflected_ui(ui, "body", body, editor.asset_root()),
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
                        reflected_ui(ui, "controller", controller, editor.asset_root())
                    },
                );
                optional(
                    ui,
                    "Sprite",
                    &mut desc.sprite,
                    !inherited(|t| t.sprite.is_some()),
                    |ui, sprite| reflected_ui(ui, "sprite", sprite, editor.asset_root()),
                );
                optional(
                    ui,
                    "2D Camera",
                    &mut desc.camera_2d,
                    !inherited(|t| t.camera_2d.is_some()),
                    |ui, camera| reflected_ui(ui, "camera_2d", camera, editor.asset_root()),
                );
                optional(
                    ui,
                    "Particles",
                    &mut desc.particles,
                    !inherited(|t| t.particles.is_some()),
                    |ui, particles| reflected_ui(ui, "particles", particles, editor.asset_root()),
                );
                optional(
                    ui,
                    "Animator",
                    &mut desc.animator,
                    !inherited(|t| t.animator.is_some()),
                    |ui, animator| reflected_ui(ui, "animator", animator, editor.asset_root()),
                );
            });

            for component in editor.components(entity) {
                gameplay_component(ui, editor, state, entity, &component);
            }

            ui.add_space(6.0);
            ui.add_enabled_ui(editing, |ui| {
                add_component_menu(ui, editor, state, entity, &mut desc)
            });
        });

    if desc == shown {
        return;
    }
    if editing {
        let result = editor.modify(entity, "Inspector", Some("inspector".into()), |target| {
            // Gameplay components are edited through `set_property`, not this copy.
            let components = std::mem::take(&mut target.components);
            *target = desc;
            target.components = components;
        });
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
        ui.label(RichText::new("Name").strong());
        let response = ui.add_enabled(
            editor.is_editing(),
            egui::TextEdit::singleline(&mut buffer).desired_width(f32::INFINITY),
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
        ui.label(
            RichText::new(format!("Prefab instance of {prefab}"))
                .small()
                .color(Color32::from_rgb(120, 190, 255)),
        )
        .on_hover_text("Changes are saved as overrides on this instance.");
    }
    ui.separator();
}

fn section(ui: &mut Ui, title: &str, enabled: bool, add: impl FnOnce(&mut Ui)) {
    egui::CollapsingHeader::new(RichText::new(title).strong())
        .id_salt(title)
        .default_open(true)
        .show(ui, |ui| {
            ui.add_enabled_ui(enabled, add);
        });
}

fn optional<T>(
    ui: &mut Ui,
    title: &str,
    value: &mut Option<T>,
    removable: bool,
    add: impl FnOnce(&mut Ui, &mut T),
) {
    let Some(inner) = value.as_mut() else {
        return;
    };
    let mut remove = false;
    egui::CollapsingHeader::new(RichText::new(title).strong())
        .id_salt(title)
        .default_open(true)
        .show(ui, |ui| {
            add(ui, inner);
            if removable {
                if ui.small_button("Remove").clicked() {
                    remove = true;
                }
            } else {
                ui.label(RichText::new("From the prefab").small().weak());
            }
        });
    if remove {
        *value = None;
    }
}

fn grid(ui: &mut Ui, id: &str, add: impl FnOnce(&mut Ui)) {
    egui::Grid::new(id)
        .num_columns(2)
        .spacing([10.0, 4.0])
        .striped(false)
        .show(ui, add);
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
        for (component, axis) in value.iter_mut().zip(["X", "Y", "Z"]) {
            ui.add(
                egui::DragValue::new(component)
                    .speed(speed)
                    .prefix(format!("{axis} "))
                    .max_decimals(3),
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
    let kinds = ["Cube", "Sphere", "Plane", "Capsule", "Model"];
    let current = match mesh {
        MeshDesc::Cube => 0,
        MeshDesc::Sphere => 1,
        MeshDesc::Plane { .. } => 2,
        MeshDesc::Capsule { .. } => 3,
        MeshDesc::Gltf(_) => 4,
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
            MeshDesc::Gltf(path) => {
                ui.label("Model");
                asset_field_of(ui, path, asset_root, Some(AssetKind::Model));
                ui.end_row();
            }
            MeshDesc::Cube | MeshDesc::Sphere => {}
        }
    });
    if selected != current {
        *mesh = match selected {
            0 => MeshDesc::Cube,
            1 => MeshDesc::Sphere,
            2 => MeshDesc::Plane { uv_repeat: 1.0 },
            3 => MeshDesc::Capsule {
                radius: 0.5,
                half_height: 0.5,
            },
            _ => MeshDesc::Gltf(String::new()),
        };
    }
}

/// A path field that accepts drops from the content browser.
fn asset_field(ui: &mut Ui, path: &mut String, asset_root: &Path) -> bool {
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
    let response = ui
        .add(egui::Button::new(RichText::new(label).monospace()).min_size(egui::vec2(160.0, 0.0)))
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

/// An engine component edited through its reflected description. Mesh and collider shapes
/// keep their own editors; everything else comes from the fields' types and metadata.
fn reflected_ui<T: Reflect>(ui: &mut Ui, id: &str, target: &mut T, asset_root: &Path) {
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
    let mut changed = false;
    grid(ui, id, |ui| {
        for (name, value) in fields.iter_mut() {
            let Some(field) = desc.fields.iter().find(|f| &f.name == name) else {
                continue;
            };
            if field.meta.flags.contains(FieldFlags::HIDDEN) {
                continue;
            }
            let label = ui.label(field_label(field));
            if let Some(tooltip) = &field.meta.tooltip {
                label.on_hover_text(tooltip);
            }
            let read_only = field.meta.flags.contains(FieldFlags::EDIT_READ_ONLY);
            changed |= ui
                .add_enabled_ui(!read_only, |ui| {
                    value_widget(ui, &field.ty, &field.meta, value, &env)
                })
                .inner;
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
    let mut title = egui::text::LayoutJob::default();
    title.append(
        &component.type_name,
        0.0,
        egui::TextFormat::simple(
            egui::FontId::proportional(14.0),
            ui.visuals().strong_text_color(),
        ),
    );
    if let Some(language) = &component.language {
        let color = if language.starts_with("C++") {
            Color32::from_rgb(110, 160, 255)
        } else {
            Color32::from_rgb(240, 140, 80)
        };
        title.append(
            language,
            8.0,
            egui::TextFormat::simple(egui::FontId::proportional(11.0), color),
        );
    }
    egui::CollapsingHeader::new(title)
        .id_salt(("gameplay", &component.type_name))
        .default_open(true)
        .show(ui, |ui| {
            if component.qualified.is_none() {
                ui.label(
                    RichText::new("No loaded gameplay module defines this component. Build the module to edit it.")
                        .color(Color32::from_rgb(240, 180, 90)),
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
            if editing && !component.inherited && ui.small_button("Remove").clicked() {
                let result = editor.remove_component(entity, &component.type_name);
                state.report(result);
            }
        });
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
            let result = editor.set_property(
                entity,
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
    for (i, component) in values.iter_mut().enumerate() {
        let mut widget = egui::DragValue::new(component)
            .speed(meta.step.unwrap_or(0.05))
            .max_decimals(3);
        if let Some(label) = labels.get(i) {
            widget = widget.prefix(format!("{label} "));
        }
        if let Some((min, max)) = meta.range {
            widget = widget.range(min..=max);
        }
        changed |= ui.add(widget).changed();
    }
    changed
}

/// Edits a reflected value in place. Returns whether it changed.
/// What value widgets need besides the value itself.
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
            ui.add(egui::Slider::new(v, min as f32..=max as f32))
                .changed()
        }
        (_, PropertyValue::Vec3(v)) if meta.hint.as_deref() == Some("color") => {
            let mut changed = ui.color_edit_button_rgb(v).changed();
            for component in v.iter_mut() {
                changed |= ui
                    .add(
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
                        ui.label(RichText::new(name.as_str()).small());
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
    ui.menu_button("Add Component", |ui| {
        ui.label(RichText::new("Engine").weak());
        type AddComponent = fn(&mut EntityDesc);
        let engine: [(&str, bool, AddComponent); 14] = [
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
            ("Light Probes", desc.light_probes.is_some(), |d| {
                d.light_probes = Some(LightProbesDesc::default());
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
            ("Sprite", desc.sprite.is_some(), |d| {
                d.sprite = Some(SpriteDesc::default())
            }),
            ("2D Camera", desc.camera_2d.is_some(), |d| {
                d.camera_2d = Some(Camera2dDesc::default())
            }),
            ("Particles", desc.particles.is_some(), |d| {
                d.particles = Some(ParticlesDesc::default())
            }),
            ("Animator", desc.animator.is_some(), |d| {
                d.animator = Some(AnimatorDesc::default())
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
