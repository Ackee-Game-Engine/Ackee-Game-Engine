//! The inspector: every component of the selected entity. Engine components are edited
//! through the scene description; gameplay components (C++ or Rust) through reflection.

use ackee_editor_core::assets::{AssetKind, classify};
use ackee_editor_core::{ComponentView, Editor, PropertyRow};
use ackee_engine::ecs::Entity;
use ackee_engine::reflect::{FieldFlags, FieldMeta, PropertyValue, TypeDesc};
use ackee_engine::scene::format::{
    AnimatorDesc, BodyKind, Camera2dDesc, CameraDesc, CharacterControllerDesc, ColliderDesc,
    EntityDesc, LightDesc, MaterialDesc, MeshDesc, ParticlesDesc, RigidBodyDesc, ShapeDesc,
    SpriteAnimationDesc, SpriteDesc, TransformDesc,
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
                optional(
                    ui,
                    "Sprite",
                    &mut desc.sprite,
                    !inherited(|t| t.sprite.is_some()),
                    |ui, sprite| sprite_ui(ui, sprite, editor.asset_root()),
                );
                optional(
                    ui,
                    "2D Camera",
                    &mut desc.camera_2d,
                    !inherited(|t| t.camera_2d.is_some()),
                    camera_2d_ui,
                );
                optional(
                    ui,
                    "Particles",
                    &mut desc.particles,
                    !inherited(|t| t.particles.is_some()),
                    |ui, particles| particles_ui(ui, particles, editor.asset_root()),
                );
                optional(
                    ui,
                    "Animator",
                    &mut desc.animator,
                    !inherited(|t| t.animator.is_some()),
                    animator_ui,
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

fn sprite_ui(ui: &mut Ui, sprite: &mut SpriteDesc, asset_root: &std::path::Path) {
    grid(ui, "sprite", |ui| {
        ui.label("Texture");
        ui.horizontal(|ui| {
            let mut path = sprite.texture.clone().unwrap_or_default();
            if asset_field(ui, &mut path, asset_root, AssetKind::Texture) {
                sprite.texture = Some(path);
            }
            if sprite.texture.is_some() && ui.small_button("Clear").clicked() {
                sprite.texture = None;
            }
        });
        ui.end_row();
        ui.label("Color");
        ui.horizontal(|ui| {
            let mut color = [sprite.color[0], sprite.color[1], sprite.color[2]];
            if ui.color_edit_button_rgb(&mut color).changed() {
                sprite.color[..3].copy_from_slice(&color);
            }
            for component in &mut sprite.color {
                ui.add(
                    egui::DragValue::new(component)
                        .speed(0.01)
                        .range(0.0..=100.0)
                        .max_decimals(2),
                );
            }
        });
        ui.end_row();
        ui.label("Size");
        ui.horizontal(|ui| {
            for component in &mut sprite.size {
                ui.add(egui::DragValue::new(component).speed(0.02).max_decimals(3));
            }
        });
        ui.end_row();
        ui.label("Anchor");
        ui.horizontal(|ui| {
            for component in &mut sprite.anchor {
                ui.add(
                    egui::DragValue::new(component)
                        .speed(0.01)
                        .range(0.0..=1.0)
                        .max_decimals(2),
                );
            }
        });
        ui.end_row();
        ui.label("Layer");
        ui.add(egui::DragValue::new(&mut sprite.layer));
        ui.end_row();
        ui.label("Flip");
        ui.horizontal(|ui| {
            ui.checkbox(&mut sprite.flip_x, "X");
            ui.checkbox(&mut sprite.flip_y, "Y");
        });
        ui.end_row();
        ui.label("Sheet");
        ui.horizontal(|ui| {
            ui.add(
                egui::DragValue::new(&mut sprite.sheet[0])
                    .range(1..=64)
                    .prefix("cols "),
            );
            ui.add(
                egui::DragValue::new(&mut sprite.sheet[1])
                    .range(1..=64)
                    .prefix("rows "),
            );
        });
        ui.end_row();
        ui.label("Frame");
        ui.add(
            egui::DragValue::new(&mut sprite.frame)
                .range(0..=sprite.sheet[0] * sprite.sheet[1] - 1),
        );
        ui.end_row();
    });
    ui.label(RichText::new("Animations").strong());
    let mut remove = None;
    for (i, animation) in sprite.animations.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut animation.name).desired_width(80.0));
            ui.add(egui::DragValue::new(&mut animation.first).prefix("from "));
            ui.add(egui::DragValue::new(&mut animation.last).prefix("to "));
            ui.add(
                egui::DragValue::new(&mut animation.fps)
                    .speed(0.2)
                    .suffix(" fps"),
            );
            ui.checkbox(&mut animation.looping, "loop");
            if ui.small_button("x").clicked() {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove {
        sprite.animations.remove(i);
    }
    ui.horizontal(|ui| {
        if ui.small_button("Add animation").clicked() {
            sprite.animations.push(SpriteAnimationDesc {
                name: format!("Animation{}", sprite.animations.len() + 1),
                ..Default::default()
            });
        }
        let names: Vec<String> = sprite.animations.iter().map(|a| a.name.clone()).collect();
        egui::ComboBox::from_id_salt("sprite_play")
            .selected_text(sprite.play.clone().unwrap_or_else(|| "(none)".into()))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut sprite.play, None, "(none)");
                for name in names {
                    ui.selectable_value(&mut sprite.play, Some(name.clone()), name);
                }
            });
        ui.label("plays at start");
    });
}

fn camera_2d_ui(ui: &mut Ui, camera: &mut Camera2dDesc) {
    grid(ui, "camera_2d", |ui| {
        drag(ui, "Visible height", &mut camera.height, 0.1);
        let mut clear = [
            camera.clear_color[0],
            camera.clear_color[1],
            camera.clear_color[2],
        ];
        rgb(ui, "Clear color", &mut clear);
        camera.clear_color[..3].copy_from_slice(&clear);
    });
}

fn range_pair(ui: &mut Ui, label: &str, value: &mut [f32; 2], speed: f32) {
    ui.label(label);
    ui.horizontal(|ui| {
        ui.add(
            egui::DragValue::new(&mut value[0])
                .speed(speed)
                .max_decimals(3),
        );
        ui.label("to");
        ui.add(
            egui::DragValue::new(&mut value[1])
                .speed(speed)
                .max_decimals(3),
        );
    });
    ui.end_row();
}

fn rgba(ui: &mut Ui, label: &str, value: &mut [f32; 4]) {
    ui.label(label);
    ui.horizontal(|ui| {
        let mut color = [value[0], value[1], value[2]];
        if ui.color_edit_button_rgb(&mut color).changed() {
            value[..3].copy_from_slice(&color);
        }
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

fn particles_ui(ui: &mut Ui, particles: &mut ParticlesDesc, asset_root: &std::path::Path) {
    grid(ui, "particles", |ui| {
        ui.label("Emitting");
        ui.checkbox(&mut particles.emitting, "");
        ui.end_row();
        drag(ui, "Rate", &mut particles.rate, 0.5);
        ui.label("Burst");
        ui.add(egui::DragValue::new(&mut particles.burst));
        ui.end_row();
        ui.label("Max particles");
        ui.add(egui::DragValue::new(&mut particles.max_particles).range(1..=100_000));
        ui.end_row();
        range_pair(ui, "Lifetime", &mut particles.lifetime, 0.02);
        range_pair(ui, "Speed", &mut particles.speed, 0.05);
        vec3(ui, "Direction", &mut particles.direction, 0.02);
        slider(ui, "Spread", &mut particles.spread_degrees, 0.0..=180.0);
        ui.label("Flat (2D)");
        ui.checkbox(&mut particles.flat, "");
        ui.end_row();
        vec3(ui, "Area", &mut particles.area, 0.05);
        vec3(ui, "Gravity", &mut particles.gravity, 0.05);
        drag(ui, "Drag", &mut particles.drag, 0.02);
        range_pair(ui, "Size", &mut particles.size, 0.01);
        rgba(ui, "Start color", &mut particles.color_start);
        rgba(ui, "End color", &mut particles.color_end);
        ui.label("Texture");
        ui.horizontal(|ui| {
            let mut path = particles.texture.clone().unwrap_or_default();
            if asset_field(ui, &mut path, asset_root, AssetKind::Texture) {
                particles.texture = Some(path);
            }
            if particles.texture.is_some() && ui.small_button("Clear").clicked() {
                particles.texture = None;
            }
        });
        ui.end_row();
        ui.label("Additive");
        ui.checkbox(&mut particles.additive, "");
        ui.end_row();
        ui.label("Duration");
        ui.horizontal(|ui| {
            let mut limited = particles.duration.is_some();
            if ui.checkbox(&mut limited, "").changed() {
                particles.duration = limited.then_some(1.0);
            }
            if let Some(duration) = &mut particles.duration {
                ui.add(
                    egui::DragValue::new(duration)
                        .speed(0.02)
                        .range(0.0..=f32::MAX)
                        .suffix(" s"),
                );
            }
        });
        ui.end_row();
        ui.label("Despawn when done");
        ui.checkbox(&mut particles.despawn_when_done, "");
        ui.end_row();
    });
}

fn animator_ui(ui: &mut Ui, animator: &mut AnimatorDesc) {
    grid(ui, "animator", |ui| {
        ui.label("Clip");
        let mut clip = animator.clip.clone().unwrap_or_default();
        if ui
            .add(egui::TextEdit::singleline(&mut clip).hint_text("first clip"))
            .changed()
        {
            animator.clip = (!clip.is_empty()).then_some(clip);
        }
        ui.end_row();
        drag(ui, "Speed", &mut animator.speed, 0.02);
        ui.label("Looping");
        ui.checkbox(&mut animator.looping, "");
        ui.end_row();
        ui.label("Playing");
        ui.checkbox(&mut animator.playing, "");
        ui.end_row();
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
                value_widget(ui, &property.ty, &property.meta, &mut value)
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
fn value_widget(ui: &mut Ui, ty: &TypeDesc, meta: &FieldMeta, value: &mut PropertyValue) -> bool {
    match (ty, value) {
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
        (_, PropertyValue::String(text) | PropertyValue::Asset(text)) => ui
            .add(egui::TextEdit::singleline(text).desired_width(160.0))
            .changed(),
        (_, PropertyValue::Entity(bits)) => {
            ui.label(if *bits == 0 {
                "none".to_owned()
            } else {
                format!("entity {}", *bits & 0xFFFF_FFFF)
            });
            false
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
                        changed |= value_widget(ui, &field.ty, &field.meta, field_value);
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
                        changed |= value_widget(ui, element, meta, item);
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
        let engine: [(&str, bool, AddComponent); 11] = [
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
