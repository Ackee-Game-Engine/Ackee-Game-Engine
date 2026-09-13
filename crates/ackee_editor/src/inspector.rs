//! The inspector: every component of the selected entity. Engine components are edited
//! through the scene description; gameplay components (C++ or Rust) through reflection.

use ackee_editor_core::assets::{AssetKind, classify};
use ackee_editor_core::{ComponentView, Editor};
use ackee_engine::ecs::Entity;
use ackee_engine::reflect::PropertyValue;
use ackee_engine::scene::format::{
    BodyKind, CameraDesc, CharacterControllerDesc, ColliderDesc, EntityDesc, LightDesc,
    MaterialDesc, MeshDesc, RigidBodyDesc, ShapeDesc, TransformDesc,
};
use egui::{Color32, RichText, Ui};

use crate::app::UiState;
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
                    |ui, material| material_ui(ui, material, editor.asset_root()),
                );
                optional(
                    ui,
                    "Camera",
                    &mut desc.camera,
                    !inherited(|t| t.camera.is_some()),
                    camera_ui,
                );
                optional(
                    ui,
                    "Directional Light",
                    &mut desc.directional_light,
                    !inherited(|t| t.directional_light.is_some()),
                    light_ui,
                );
                optional(
                    ui,
                    "Rigid Body",
                    &mut desc.rigid_body,
                    !inherited(|t| t.rigid_body.is_some()),
                    body_ui,
                );
                optional(
                    ui,
                    "Collider",
                    &mut desc.collider,
                    !inherited(|t| t.collider.is_some()),
                    collider_ui,
                );
                optional(
                    ui,
                    "Character Controller",
                    &mut desc.character_controller,
                    !inherited(|t| t.character_controller.is_some()),
                    controller_ui,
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

fn rgb(ui: &mut Ui, label: &str, value: &mut [f32; 3]) {
    ui.label(label);
    ui.horizontal(|ui| {
        ui.color_edit_button_rgb(value);
        for component in value.iter_mut() {
            ui.add(
                egui::DragValue::new(component)
                    .speed(0.01)
                    .range(0.0..=100.0)
                    .max_decimals(2),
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
                asset_field(ui, path, asset_root, AssetKind::Model);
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

/// A path field that accepts drops of `kind` from the content browser.
fn asset_field(
    ui: &mut Ui,
    path: &mut String,
    asset_root: &std::path::Path,
    kind: AssetKind,
) -> bool {
    let label = if path.is_empty() {
        "(drop here)".to_owned()
    } else {
        path.clone()
    };
    let response = ui
        .add(egui::Button::new(RichText::new(label).monospace()).min_size(egui::vec2(160.0, 0.0)))
        .on_hover_text(format!(
            "Drag a {} from the content browser",
            kind.label().to_lowercase()
        ));
    if let Some(payload) = response.dnd_release_payload::<AssetPayload>()
        && classify(&payload.0) == kind
        && let Some(relative) = ackee_project::relative_to(&payload.0, asset_root)
    {
        *path = relative;
        return true;
    }
    false
}

fn material_ui(ui: &mut Ui, material: &mut MaterialDesc, asset_root: &std::path::Path) {
    grid(ui, "material", |ui| {
        ui.label("Base color");
        ui.horizontal(|ui| {
            let mut color = [
                material.base_color[0],
                material.base_color[1],
                material.base_color[2],
            ];
            if ui.color_edit_button_rgb(&mut color).changed() {
                material.base_color[..3].copy_from_slice(&color);
            }
            ui.add(
                egui::DragValue::new(&mut material.base_color[3])
                    .speed(0.01)
                    .range(0.0..=1.0)
                    .prefix("A "),
            );
        });
        ui.end_row();
        ui.label("Texture");
        ui.horizontal(|ui| {
            let mut path = material.texture.clone().unwrap_or_default();
            if asset_field(ui, &mut path, asset_root, AssetKind::Texture) {
                material.texture = Some(path);
            }
            if material.texture.is_some() && ui.small_button("Clear").clicked() {
                material.texture = None;
            }
        });
        ui.end_row();
        slider(ui, "Metallic", &mut material.metallic, 0.0..=1.0);
        slider(ui, "Roughness", &mut material.roughness, 0.0..=1.0);
        rgb(ui, "Emissive", &mut material.emissive);
    });
}

fn camera_ui(ui: &mut Ui, camera: &mut CameraDesc) {
    grid(ui, "camera", |ui| {
        slider(ui, "Field of view", &mut camera.fov_degrees, 10.0..=120.0);
        drag(ui, "Near", &mut camera.near, 0.01);
        drag(ui, "Far", &mut camera.far, 1.0);
        let mut clear = [
            camera.clear_color[0],
            camera.clear_color[1],
            camera.clear_color[2],
        ];
        rgb(ui, "Clear color", &mut clear);
        camera.clear_color[..3].copy_from_slice(&clear);
    });
}

fn light_ui(ui: &mut Ui, light: &mut LightDesc) {
    grid(ui, "light", |ui| {
        rgb(ui, "Color", &mut light.color);
        drag(ui, "Intensity", &mut light.intensity, 0.02);
        rgb(ui, "Ambient", &mut light.ambient);
        ui.label("Shadows");
        ui.checkbox(&mut light.shadows, "");
        ui.end_row();
    });
}

fn body_ui(ui: &mut Ui, body: &mut RigidBodyDesc) {
    grid(ui, "body", |ui| {
        ui.label("Type");
        egui::ComboBox::from_id_salt("body_kind")
            .selected_text(format!("{:?}", body.kind))
            .show_ui(ui, |ui| {
                for kind in [BodyKind::Dynamic, BodyKind::Fixed, BodyKind::Kinematic] {
                    ui.selectable_value(&mut body.kind, kind, format!("{kind:?}"));
                }
            });
        ui.end_row();
        ui.label("Mass");
        ui.horizontal(|ui| {
            let mut custom = body.mass.is_some();
            if ui.checkbox(&mut custom, "Custom").changed() {
                body.mass = custom.then_some(1.0);
            }
            if let Some(mass) = &mut body.mass {
                ui.add(
                    egui::DragValue::new(mass)
                        .speed(0.05)
                        .range(0.001..=f32::MAX)
                        .suffix(" kg"),
                );
            }
        });
        ui.end_row();
        drag(ui, "Linear damping", &mut body.linear_damping, 0.01);
        drag(ui, "Angular damping", &mut body.angular_damping, 0.01);
        ui.label("Lock rotations");
        ui.checkbox(&mut body.lock_rotations, "");
        ui.end_row();
        vec3(ui, "Initial velocity", &mut body.linear_velocity, 0.05);
    });
}

fn collider_ui(ui: &mut Ui, collider: &mut ColliderDesc) {
    grid(ui, "collider", |ui| {
        let kinds = ["Box", "Ball", "Capsule"];
        let current = match collider.shape {
            ShapeDesc::Cuboid { .. } => 0,
            ShapeDesc::Ball { .. } => 1,
            ShapeDesc::Capsule { .. } => 2,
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
            collider.shape = match selected {
                0 => ShapeDesc::Cuboid {
                    half_extents: [0.5; 3],
                },
                1 => ShapeDesc::Ball { radius: 0.5 },
                _ => ShapeDesc::Capsule {
                    half_height: 0.5,
                    radius: 0.5,
                },
            };
        }
        match &mut collider.shape {
            ShapeDesc::Cuboid { half_extents } => vec3(ui, "Half extents", half_extents, 0.02),
            ShapeDesc::Ball { radius } => drag(ui, "Radius", radius, 0.01),
            ShapeDesc::Capsule {
                half_height,
                radius,
            } => {
                drag(ui, "Half height", half_height, 0.01);
                drag(ui, "Radius", radius, 0.01);
            }
        }
        slider(ui, "Friction", &mut collider.friction, 0.0..=2.0);
        slider(ui, "Restitution", &mut collider.restitution, 0.0..=1.0);
        drag(ui, "Density", &mut collider.density, 0.05);
        ui.label("Sensor");
        ui.checkbox(&mut collider.sensor, "")
            .on_hover_text("Detects overlaps without colliding");
        ui.end_row();
    });
}

fn controller_ui(ui: &mut Ui, controller: &mut CharacterControllerDesc) {
    grid(ui, "controller", |ui| {
        slider(
            ui,
            "Max slope",
            &mut controller.max_slope_degrees,
            0.0..=89.0,
        );
        drag(ui, "Step height", &mut controller.step_height, 0.01);
        drag(ui, "Snap to ground", &mut controller.snap_to_ground, 0.01);
        drag(ui, "Push strength", &mut controller.push_strength, 0.05);
    });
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
            grid(ui, &format!("props_{}", component.type_name), |ui| {
                for property in &component.properties {
                    let label = RichText::new(&property.name);
                    let label = if property.overridden { label.strong() } else { label };
                    ui.label(label).on_hover_text(if property.overridden {
                        format!("{:?}, set in the scene", property.ty)
                    } else {
                        format!("{:?}, component default", property.ty)
                    });
                    ui.horizontal(|ui| {
                        let mut value = property.value;
                        if property_widget(ui, &mut value) {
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
                            && ui.small_button("Reset").on_hover_text("Use the component's default").clicked()
                        {
                            let result = editor.reset_property(entity, &component.type_name, &property.name);
                            state.report(result);
                        }
                    });
                    ui.end_row();
                }
            });
            if editing && !component.inherited && ui.small_button("Remove").clicked() {
                let result = editor.remove_component(entity, &component.type_name);
                state.report(result);
            }
        });
}

/// Edits a reflected value in place. Returns whether it changed.
fn property_widget(ui: &mut Ui, value: &mut PropertyValue) -> bool {
    match value {
        PropertyValue::Bool(v) => ui.checkbox(v, "").changed(),
        PropertyValue::I32(v) => ui.add(egui::DragValue::new(v)).changed(),
        PropertyValue::I64(v) => ui.add(egui::DragValue::new(v)).changed(),
        PropertyValue::U32(v) => ui.add(egui::DragValue::new(v)).changed(),
        PropertyValue::U64(v) => ui.add(egui::DragValue::new(v)).changed(),
        PropertyValue::F32(v) => ui
            .add(egui::DragValue::new(v).speed(0.05).max_decimals(3))
            .changed(),
        PropertyValue::F64(v) => ui
            .add(egui::DragValue::new(v).speed(0.05).max_decimals(4))
            .changed(),
        PropertyValue::Vec3(v) => {
            let mut changed = false;
            for (component, axis) in v.iter_mut().zip(["X", "Y", "Z"]) {
                changed |= ui
                    .add(
                        egui::DragValue::new(component)
                            .speed(0.05)
                            .prefix(format!("{axis} "))
                            .max_decimals(3),
                    )
                    .changed();
            }
            changed
        }
        PropertyValue::Quat(v) => {
            let mut changed = false;
            for component in v.iter_mut() {
                changed |= ui
                    .add(egui::DragValue::new(component).speed(0.01).max_decimals(3))
                    .changed();
            }
            if changed {
                let length = v.iter().map(|x| x * x).sum::<f32>().sqrt();
                if length > 1e-6 {
                    v.iter_mut().for_each(|x| *x /= length);
                }
            }
            changed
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
        let engine: [(&str, bool, AddComponent); 7] = [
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
