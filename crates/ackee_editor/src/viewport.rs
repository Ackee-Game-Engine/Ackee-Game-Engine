//! The scene view: the rendered scene, camera navigation, picking, the transform gizmo,
//! overlays (grid, selection bounds, camera and light markers, light ranges and cones, light
//! probe volumes) and asset drops.

use std::path::PathBuf;

use ackee_editor_core::gizmos::GizmoShape;
use ackee_editor_core::picking::Ray;
use ackee_editor_core::{Editor, EditorCamera, EntityKind, PlayState};
use ackee_engine::core::math::{Mat4, Vec2, Vec3};
use ackee_engine::scene::Transform;
use egui::{Color32, PointerButton, Pos2, Rect, Stroke};
use transform_gizmo_egui::math::{DMat4, DQuat, DVec3};
use transform_gizmo_egui::{GizmoConfig, GizmoExt, GizmoMode, GizmoOrientation, GizmoVisuals};

use crate::app::{GizmoKind, UiState, ViewCamera};
use crate::theme;

/// Dragged from the content browser.
#[derive(Debug, Clone)]
pub struct AssetPayload(pub PathBuf);

/// What the scene view draws over the scene (the Show menu).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ShowFlags {
    pub grid: bool,
    /// Metres between grid lines; every tenth is brighter.
    pub grid_size: f32,
    /// Camera, light and particle markers.
    pub icons: bool,
    /// Boxes around the selected entities.
    pub bounds: bool,
    /// Light ranges, volumes, colliders, joints and skeletons of the selection.
    pub gizmos: bool,
    /// Frame rate, draws and counts in a corner of the view.
    pub stats: bool,
    /// Which way the world's axes point, in a corner of the view.
    pub axes: bool,
    /// The scene as the game draws it, with none of the above (G).
    pub game_view: bool,
    /// The baker's path tracer accumulating over the view, for checking lighting (Phase 48b).
    pub path_traced: bool,
    /// The scene view as a colour-vision deficiency sees it (Phase 59e): 0 as it is, 1
    /// protanopia, 2 deuteranopia, 3 tritanopia -- the game's own `accessibility.color_vision`
    /// numbers, simulated at full strength, so a designer checks that what matters still reads.
    pub color_vision: u8,
}

impl Default for ShowFlags {
    fn default() -> Self {
        Self {
            grid: true,
            grid_size: 1.0,
            icons: true,
            bounds: true,
            gizmos: true,
            stats: false,
            axes: true,
            game_view: false,
            path_traced: false,
            color_vision: 0,
        }
    }
}

impl ShowFlags {
    pub const GRID_SIZES: [f32; 7] = [0.1, 0.25, 0.5, 1.0, 2.0, 5.0, 10.0];
}

/// How the scene view is split: one view, two side by side, or four (Unreal's 4-up). The
/// first is the rendered scene view; the others are wireframe views with cameras of their own.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ViewLayout {
    #[default]
    One,
    Two,
    Four,
}

impl ViewLayout {
    pub const ALL: [Self; 3] = [Self::One, Self::Two, Self::Four];

    pub fn label(self) -> &'static str {
        match self {
            Self::One => "One View",
            Self::Two => "Two Views",
            Self::Four => "Four Views",
        }
    }

    /// The panes' rectangles, the scene view's first.
    pub fn rects(self, area: Rect) -> Vec<Rect> {
        const GAP: f32 = 2.0;
        let half_w = (area.width() - GAP) * 0.5;
        let half_h = (area.height() - GAP) * 0.5;
        match self {
            Self::One => vec![area],
            Self::Two => vec![
                Rect::from_min_size(area.min, egui::vec2(half_w, area.height())),
                Rect::from_min_size(
                    area.min + egui::vec2(half_w + GAP, 0.0),
                    egui::vec2(half_w, area.height()),
                ),
            ],
            Self::Four => [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)]
                .map(|(x, y)| {
                    Rect::from_min_size(
                        area.min + egui::vec2(x * (half_w + GAP), y * (half_h + GAP)),
                        egui::vec2(half_w, half_h),
                    )
                })
                .to_vec(),
        }
    }
}

/// An extra view of a split layout: its camera, and the tools' state while it has them.
#[derive(Default)]
pub struct Pane {
    pub camera: EditorCamera,
    pub gizmo: transform_gizmo_egui::Gizmo,
    pub navigation: Option<Navigation>,
    pub marquee: Option<Pos2>,
    pub gizmo_dragging: bool,
    /// Set up (its camera placed) since the layout was chosen.
    pub ready: bool,
    /// Where its view was drawn last, in points (below its strip).
    pub view_rect: Option<Rect>,
}

impl std::fmt::Debug for Pane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pane")
            .field("angle", &self.camera.view_angle())
            .field("ready", &self.ready)
            .finish_non_exhaustive()
    }
}

impl Pane {
    /// Where the extra views look from at first: Unreal's Top, Front and Side.
    pub const DEFAULT_ANGLES: [ackee_editor_core::ViewAngle; 3] = [
        ackee_editor_core::ViewAngle::Top,
        ackee_editor_core::ViewAngle::Front,
        ackee_editor_core::ViewAngle::Right,
    ];

    /// A pane looking along `angle` at what the scene view is looking at.
    pub fn looking(scene: &EditorCamera, angle: ackee_editor_core::ViewAngle) -> Self {
        let mut camera = *scene;
        camera.set_view_angle(angle);
        Self {
            camera,
            ready: true,
            ..Default::default()
        }
    }

    /// Exchanges the pane's camera and tool state with the scene view's.
    fn swap(&mut self, editor: &mut Editor, state: &mut UiState) {
        std::mem::swap(&mut self.camera, &mut editor.camera);
        std::mem::swap(&mut self.gizmo, &mut state.gizmo);
        std::mem::swap(&mut self.navigation, &mut state.navigation);
        std::mem::swap(&mut self.marquee, &mut state.marquee);
        std::mem::swap(&mut self.gizmo_dragging, &mut state.gizmo_dragging);
    }
}

/// The strip above an extra view: where it looks from, and framing the selection in it. Runs
/// with the pane's camera swapped in.
fn pane_header(ui: &mut egui::Ui, editor: &mut Editor, strip: Rect, slot: usize) {
    use ackee_editor_core::ViewAngle;
    ui.painter().rect_filled(strip, 0.0, theme::PANEL);
    let mut ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(strip.shrink2(egui::vec2(6.0, 0.0)))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    let angle = editor.camera.view_angle();
    egui::ComboBox::from_id_salt(("pane angle", slot))
        .width(92.0)
        .selected_text(angle.label())
        .show_ui(&mut ui, |ui| {
            for option in ViewAngle::ALL {
                if ui
                    .selectable_label(option == angle, option.label())
                    .clicked()
                {
                    editor.camera.set_view_angle(option);
                }
            }
        });
    ui.label(
        egui::RichText::new("Wireframe")
            .size(11.0)
            .color(theme::TEXT_TERTIARY),
    );
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if crate::widgets::icon_button(ui, crate::icons::Icon::Search, "Frame the selection here")
            .clicked()
        {
            if editor.selection().is_some() {
                editor.frame_selection();
            } else {
                editor.frame_all();
            }
        }
    });
}

/// The measuring tool: whether it is on, and the two ends of what it measured (the end moves
/// while the button is held).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Measure {
    pub on: bool,
    pub start: Option<Vec3>,
    pub end: Option<Vec3>,
    pub dragging: bool,
}

/// A camera navigation drag in progress.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Navigation {
    Look,
    Pan,
    Orbit,
}

/// The strip above the view: which camera it shows, how it is shaded, and what is drawn
/// over it. These belong to the view, so they live on it rather than in the toolbar.
fn header(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState, strip: Rect) {
    use crate::icons::Icon;
    use crate::widgets;
    ui.painter().rect_filled(strip, 0.0, theme::PANEL);
    ui.painter().hline(
        strip.x_range(),
        strip.bottom() - 0.5,
        Stroke::new(1.0, theme::LINE_DARK),
    );
    // Left: where the view looks from, what it shows, and the camera.
    let mut left = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(strip.shrink2(egui::vec2(8.0, 0.0)))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    view_controls(&mut left, editor, state);

    let mut ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(strip.shrink2(egui::vec2(8.0, 0.0)))
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    let ui = &mut ui;
    widgets::icon_toggle(
        ui,
        &mut state.collider_handles,
        Icon::Capsule,
        "The scale tool resizes the selection's collider shape instead of the entity",
    );
    widgets::icon_toggle(
        ui,
        &mut state.physics_debug,
        Icon::Physics,
        "Draw collider shapes, joints and contacts",
    );
    use ackee_engine::render::DebugView;
    use ackee_engine::render::GBufferView;
    let shown = match (state.wireframe, state.debug_view, state.gbuffer_view) {
        (true, ..) => "Wireframe",
        (false, _, view) if view != GBufferView::None => gbuffer_label(view),
        (false, DebugView::Albedo, _) => "Unlit",
        (false, view, _) => view.label(),
    };
    egui::ComboBox::from_id_salt("debug_view")
        .selected_text(shown)
        .show_ui(ui, |ui| {
            let mut pick = |ui: &mut egui::Ui, wireframe: bool, view: DebugView, label: &str| {
                let on = state.wireframe == wireframe
                    && state.gbuffer_view == GBufferView::None
                    && (wireframe || state.debug_view == view);
                if ui.selectable_label(on, label).clicked() {
                    state.wireframe = wireframe;
                    state.debug_view = view;
                    state.gbuffer_view = GBufferView::None;
                }
            };
            pick(ui, false, DebugView::None, "Lit");
            pick(ui, false, DebugView::Albedo, "Unlit");
            pick(ui, true, DebugView::None, "Wireframe");
            pick(ui, false, DebugView::LightingOnly, "Lighting Only");
            pick(ui, false, DebugView::DetailLighting, "Detail Lighting");
            ui.separator();
            ui.label(
                egui::RichText::new("Buffers and optimization")
                    .size(11.0)
                    .color(theme::TEXT_TERTIARY),
            );
            for view in DebugView::ALL {
                if !matches!(
                    view,
                    DebugView::None
                        | DebugView::Albedo
                        | DebugView::LightingOnly
                        | DebugView::DetailLighting
                ) {
                    pick(ui, false, view, view.label());
                }
            }
            // The deferred pipeline's own views (ADR 0069), in a view drawn deferred.
            ui.separator();
            ui.label(
                egui::RichText::new("G-buffer (deferred)")
                    .size(11.0)
                    .color(theme::TEXT_TERTIARY),
            );
            for view in GBufferView::ALL.into_iter().skip(1) {
                let on = !state.wireframe && state.gbuffer_view == view;
                if ui.selectable_label(on, gbuffer_label(view)).clicked() {
                    state.wireframe = false;
                    state.debug_view = DebugView::None;
                    state.gbuffer_view = view;
                }
            }
        })
        .response
        .on_hover_text(
            "Lit, unlit, wireframe, only the light, or a buffer: normals, how many lights \
             shade each cluster, shadow cascades, overdraw, the voxel clipmap, the dynamic \
             probes, the traced reflections, the meshlets the GPU draws, or what was culled",
        );
    // The pipeline the scene view draws with (ADR 0069): its own choice over the project's.
    use ackee_engine::render::RenderPipeline;
    let pipeline = &mut editor.camera.pipeline;
    egui::ComboBox::from_id_salt("render_pipeline")
        .selected_text(match pipeline {
            None => "Project",
            Some(RenderPipeline::Forward) => "Forward",
            Some(RenderPipeline::Deferred) => "Deferred",
        })
        .show_ui(ui, |ui| {
            ui.selectable_value(pipeline, None, "Project's pipeline");
            ui.selectable_value(pipeline, Some(RenderPipeline::Forward), "Forward");
            ui.selectable_value(pipeline, Some(RenderPipeline::Deferred), "Deferred");
        })
        .response
        .on_hover_text(
            "The pipeline the scene view draws with: forward, deferred (the Full tier's G-buffer \
             and compute lighting), or the project's `[render] pipeline`",
        );
    // Right to left: Game is laid out first so Scene reads first.
    widgets::segmented(
        ui,
        &mut state.view,
        &[(ViewCamera::Game, "Game"), (ViewCamera::Scene, "Scene")],
    );
}

/// A G-buffer view's name in the menu.
fn gbuffer_label(view: ackee_engine::render::GBufferView) -> &'static str {
    use ackee_engine::render::GBufferView;
    match view {
        GBufferView::None => "Lit",
        GBufferView::BaseColor => "Base colour",
        GBufferView::ShadingNormal => "Shading normal",
        GBufferView::GeometryNormal => "Geometry normal",
        GBufferView::Roughness => "Roughness",
        GBufferView::Metallic => "Metallic",
        GBufferView::Specular => "Specular",
        GBufferView::ShadingModel => "Shading model",
        GBufferView::MaterialSlot => "Material slot",
        GBufferView::Emissive => "Emissive",
        GBufferView::Occlusion => "Material occlusion",
    }
}

/// The view angle, the Show menu and the Camera menu, on the left of the view's strip.
fn view_controls(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    use ackee_editor_core::ViewAngle;
    let layout_button = ui.menu_button(
        egui::RichText::new(match state.layout {
            ViewLayout::One => "1",
            ViewLayout::Two => "2",
            ViewLayout::Four => "4",
        }),
        |ui| {
            for layout in ViewLayout::ALL {
                if ui.radio(state.layout == layout, layout.label()).clicked() {
                    state.layout = layout;
                    for pane in &mut state.panes {
                        pane.ready = false;
                    }
                    ui.close();
                }
            }
        },
    );
    layout_button.response.on_hover_text(
        "Split the scene view: the others are wireframe views, Top, Front and Side at first",
    );
    let angle = editor.camera.view_angle();
    egui::ComboBox::from_id_salt("view_angle")
        .width(92.0)
        .selected_text(angle.label())
        .show_ui(ui, |ui| {
            for option in ViewAngle::ALL {
                if ui
                    .selectable_label(option == angle, option.label())
                    .clicked()
                {
                    editor.camera.set_view_angle(option);
                }
            }
        })
        .response
        .on_hover_text(
            "Perspective, or straight down an axis without perspective. Turning the view \
             (Alt+drag) goes back to perspective.",
        );

    ui.menu_button("Show", |ui| {
        let show = &mut state.show;
        ui.checkbox(&mut show.game_view, "Game View (G)")
            .on_hover_text("The scene as the game draws it: nothing of the editor's over it");
        ui.checkbox(&mut show.path_traced, "Path Traced Reference")
            .on_hover_text(
                "The light baker's path tracer, converging while nothing moves: ground truth \
                 to check the lighting against",
            );
        ui.menu_button("Colour Vision", |ui| {
            for (value, label) in [
                (0, "As Is"),
                (1, "Protanopia (simulated)"),
                (2, "Deuteranopia (simulated)"),
                (3, "Tritanopia (simulated)"),
            ] {
                ui.radio_value(&mut show.color_vision, value, label);
            }
        })
        .response
        .on_hover_text(
            "See the scene and its UI as a player with a colour-vision deficiency does, by the \
             same filter the game's accessibility settings use",
        );
        // The language the game plays in (Phase 70f), switched while it runs.
        let locales = editor
            .world()
            .resource::<ackee_engine::strings::Strings>()
            .map(ackee_engine::strings::Strings::locales)
            .unwrap_or_else(|| vec![ackee_engine::scene::strings::PSEUDO_LOCALE.to_owned()]);
        ui.menu_button("Language", |ui| {
            ui.radio_value(&mut state.language_preview, None, "As the Game Chooses");
            for locale in locales {
                let label = if locale == ackee_engine::scene::strings::PSEUDO_LOCALE {
                    "Pseudo (accented, 40% longer)".to_owned()
                } else {
                    locale.clone()
                };
                ui.radio_value(&mut state.language_preview, Some(locale), label);
            }
        })
        .response
        .on_hover_text(
            "Play in another of the project's languages, switched while the game runs, or in \
             the pseudo-locale: every string accented, bracketed and 40% longer, so text a \
             layout cuts short loses its closing bracket and text that never went through a \
             string table stands out",
        );
        // The device preview (Phase 100A18): play in a phone's or tablet's screen.
        ui.menu_button("Device", |ui| {
            use ackee_editor_core::device_preview::DevicePreview;
            if ui.radio(state.device_preview.is_none(), "The Whole View").clicked() {
                state.device_preview = None;
            }
            for (index, name) in DevicePreview::screen_names().enumerate() {
                let on = state.device_preview.is_some_and(|p| p.screen == index);
                if ui.radio(on, name).clicked() {
                    let mut preview = state.device_preview.unwrap_or_default();
                    preview.screen = index;
                    state.device_preview = Some(preview);
                }
            }
            ui.separator();
            if ui
                .add_enabled(state.device_preview.is_some(), egui::Button::new("Turn the Device"))
                .clicked()
                && let Some(preview) = &mut state.device_preview
            {
                preview.flip();
            }
            ui.label(
                egui::RichText::new(
                    "The mouse is a finger; hold Option (Alt) for two, mirrored about the \
                     screen's centre, to pinch and turn",
                )
                .size(11.0)
                .color(theme::TEXT_TERTIARY),
            );
        })
        .response
        .on_hover_text(
            "Play in the Game view inside a phone or tablet: its screen's size and shape, the \
             notch and the safe area, touch from the mouse, and the device turned",
        );
        ui.separator();
        ui.add_enabled_ui(!show.game_view, |ui| {
            ui.checkbox(&mut show.grid, "Grid");
            ui.horizontal(|ui| {
                ui.add_space(20.0);
                ui.label("Spacing");
                egui::ComboBox::from_id_salt("grid_size")
                    .width(64.0)
                    .selected_text(format!("{} m", show.grid_size))
                    .show_ui(ui, |ui| {
                        for size in ShowFlags::GRID_SIZES {
                            ui.selectable_value(&mut show.grid_size, size, format!("{size} m"));
                        }
                    });
            });
            ui.checkbox(&mut show.icons, "Camera and Light Icons");
            ui.checkbox(&mut show.bounds, "Selection Bounds");
            ui.checkbox(&mut show.gizmos, "Selection Gizmos")
                .on_hover_text("Light ranges, volumes, colliders, joints and skeletons");
            ui.checkbox(&mut state.physics_debug, "Physics Shapes");
            ui.checkbox(&mut state.nav_overlay, "Navigation")
                .on_hover_text(
                    "The baked navigation: polygons by area, links, and the path between two \
                     selected entities",
                );
            if state.nav_overlay {
                ui.add(
                    egui::DragValue::new(&mut state.nav_agent)
                        .range(0..=15)
                        .prefix("Agent type "),
                )
                .on_hover_text("Which agent type's navigation to draw, by its place in the list");
            }
            ui.checkbox(&mut state.weather_overlay, "Weather Map").on_hover_text(
                "The weather over the ground: what falls where and how hard, the volumes, the \
                 storm cells and where each is heading",
            );
            ui.checkbox(&mut state.rooms_overlay, "Rooms")
                .on_hover_text(
                    "Rooms and portals: rooms the last frame reached in green, culled ones in grey; portals blue when open, red when shut, cyan where the view went through",
                );
            ui.checkbox(&mut show.axes, "World Axes");
        });
        ui.separator();
        ui.checkbox(&mut state.room_culling, "Room Culling")
            .on_hover_text(
                "Leave out what is in rooms the view cannot see into, as the game does. Off draws every room",
            );
        ui.checkbox(&mut show.stats, "Stats")
            .on_hover_text("Frame rate, draws, lights and entities in the corner of the view");
    });

    ui.menu_button("Camera", |ui| {
        ui.label(egui::RichText::new("Fly speed").color(theme::TEXT_SECONDARY));
        ui.add(
            egui::Slider::new(&mut editor.camera.speed, 0.05..=16.0)
                .logarithmic(true)
                .suffix("×"),
        )
        .on_hover_text("Also the mouse wheel while flying (right button held)");
        ui.label(egui::RichText::new("Field of view").color(theme::TEXT_SECONDARY));
        ui.add(egui::Slider::new(&mut editor.camera.fov_y_degrees, 20.0..=120.0).suffix("°"));
        ui.separator();
        let bookmarks = editor.bookmarks();
        ui.menu_button("Go to Bookmark", |ui| {
            if bookmarks.is_empty() {
                let modifier = if cfg!(target_os = "macos") {
                    "Cmd"
                } else {
                    "Ctrl"
                };
                ui.label(format!("{modifier}+1 to {modifier}+9 save the view"));
            }
            for slot in &bookmarks {
                if ui
                    .add(
                        egui::Button::new(format!("Bookmark {slot}"))
                            .shortcut_text(slot.to_string()),
                    )
                    .clicked()
                {
                    editor.recall_bookmark(*slot);
                    ui.close();
                }
            }
        });
        ui.menu_button("Save Bookmark", |ui| {
            for slot in 1..=9u8 {
                let taken = bookmarks.contains(&slot);
                let label = if taken {
                    format!("Bookmark {slot} (replace)")
                } else {
                    format!("Bookmark {slot}")
                };
                if ui
                    .add(
                        egui::Button::new(label)
                            .shortcut_text(crate::keymap::label(&format!("Ctrl+{slot}"))),
                    )
                    .clicked()
                {
                    editor.set_bookmark(slot);
                    ui.close();
                }
            }
        });
        ui.add_enabled_ui(!bookmarks.is_empty(), |ui| {
            ui.menu_button("Clear Bookmark", |ui| {
                for slot in &bookmarks {
                    if ui.button(format!("Bookmark {slot}")).clicked() {
                        editor.clear_bookmark(*slot);
                        ui.close();
                    }
                }
            });
        });
        ui.separator();
        let selection = editor.selection();
        let editing = editor.is_editing();
        let piloting = state.pilot.is_some();
        if ui
            .add_enabled(
                piloting || (editing && selection.is_some()),
                egui::Button::new(if piloting {
                    "Stop Piloting"
                } else {
                    "Pilot Selection"
                })
                .shortcut_text(crate::keymap::label("Ctrl+Shift+P")),
            )
            .on_hover_text("Look through the selected entity; moving the view moves it")
            .clicked()
        {
            match state.pilot.take() {
                Some(_) => {}
                None => {
                    if let Some(entity) = selection {
                        editor.view_from_entity(entity);
                        state.pilot = Some(entity);
                    }
                }
            }
            ui.close();
        }
        if ui
            .add_enabled(
                selection.is_some(),
                egui::Button::new("Snap View to Selection"),
            )
            .on_hover_text("Look from where the selected entity is, the way it faces")
            .clicked()
        {
            if let Some(entity) = selection {
                editor.view_from_entity(entity);
            }
            ui.close();
        }
        if ui
            .add_enabled(
                editing && selection.is_some(),
                egui::Button::new("Snap Selection to View"),
            )
            .on_hover_text("Move the selected entity to the view, facing the way it looks")
            .clicked()
        {
            if let Some(entity) = selection {
                let result = editor.move_entity_to_view(entity, None);
                state.report(result);
            }
            ui.close();
        }
    });
}

pub fn show(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    let full = ui.available_rect_before_wrap();
    ui.allocate_rect(full, egui::Sense::hover());
    let strip = Rect::from_min_size(full.min, egui::vec2(full.width(), theme::STRIP));
    header(ui, editor, state, strip);
    let area = Rect::from_min_max(egui::pos2(full.left(), strip.bottom()), full.max);
    let game = state.view == ViewCamera::Game;
    let panes = if game {
        vec![area]
    } else {
        state.layout.rects(area)
    };
    scene_pane(ui, editor, state, panes[0], None);
    for (index, &rect) in panes.iter().enumerate().skip(1) {
        let slot = index - 1;
        if !state.panes[slot].ready {
            state.panes[slot] = Pane::looking(&editor.camera, Pane::DEFAULT_ANGLES[slot]);
        }
        // The pane borrows the scene view's tools for a moment: its own camera, gizmo and
        // drags go where the scene view keeps them, and the same code serves both.
        let mut pane = std::mem::take(&mut state.panes[slot]);
        pane.view_rect = Some(Rect::from_min_max(
            rect.min + egui::vec2(0.0, 24.0),
            rect.max,
        ));
        pane.swap(editor, state);
        scene_pane(ui, editor, state, rect, Some(slot));
        pane.swap(editor, state);
        state.panes[slot] = pane;
    }
}

/// The device preview's body: a phone's dark glass and metal.
const DEVICE_BODY: Color32 = Color32::from_rgb(18, 18, 20);
/// The body's and the notch's edge, so both read against a dark panel and a dark game.
const DEVICE_EDGE: Color32 = Color32::from_rgb(78, 78, 84);

fn rect_of([left, top, width, height]: [f32; 4]) -> Rect {
    Rect::from_min_size(Pos2::new(left, top), egui::vec2(width, height))
}

/// Over the game's image: the screen's rounded corners, the notch, and the safe area dashed.
fn draw_device(painter: &egui::Painter, layout: &ackee_editor_core::device_preview::PreviewLayout) {
    let screen = rect_of(layout.screen);
    // The corners outside the screen's rounding, filled with the body as fans from the corner.
    let radius = layout
        .screen_radius
        .min(screen.width() * 0.5)
        .min(screen.height() * 0.5);
    let mut mesh = egui::epaint::Mesh::default();
    for (corner, centre, from) in [
        (
            screen.left_top(),
            screen.left_top() + egui::vec2(radius, radius),
            std::f32::consts::PI,
        ),
        (
            screen.right_top(),
            screen.right_top() + egui::vec2(-radius, radius),
            -std::f32::consts::FRAC_PI_2,
        ),
        (
            screen.right_bottom(),
            screen.right_bottom() - egui::vec2(radius, radius),
            0.0,
        ),
        (
            screen.left_bottom(),
            screen.left_bottom() + egui::vec2(radius, -radius),
            std::f32::consts::FRAC_PI_2,
        ),
    ] {
        const STEPS: u32 = 10;
        let base = mesh.vertices.len() as u32;
        mesh.colored_vertex(corner, DEVICE_BODY);
        for step in 0..=STEPS {
            let angle = from + std::f32::consts::FRAC_PI_2 * step as f32 / STEPS as f32;
            mesh.colored_vertex(
                centre + radius * egui::vec2(angle.cos(), angle.sin()),
                DEVICE_BODY,
            );
        }
        for step in 0..STEPS {
            mesh.add_triangle(base, base + 1 + step, base + 2 + step);
        }
    }
    painter.add(egui::Shape::mesh(mesh));
    if let Some(notch) = layout.notch.map(rect_of) {
        painter.rect(
            notch,
            (notch.width().min(notch.height()) * 0.5).min(255.0),
            Color32::BLACK,
            Stroke::new(1.0, DEVICE_EDGE),
            egui::StrokeKind::Outside,
        );
    }
    let safe = rect_of(layout.safe);
    if safe != screen {
        let corners = [
            safe.left_top(),
            safe.right_top(),
            safe.right_bottom(),
            safe.left_bottom(),
            safe.left_top(),
        ];
        painter.extend(egui::Shape::dashed_line(
            &corners,
            Stroke::new(1.0, theme::ACCENT.gamma_multiply(0.8)),
            6.0,
            4.0,
        ));
    }
}

/// One view of the scene: the scene view itself (`extra` is `None`), rendered by the GPU, or
/// one of the extra views of a split layout, drawn as a wireframe.
fn scene_pane(
    ui: &mut egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    rect: Rect,
    extra: Option<usize>,
) {
    let main = extra.is_none();
    let rect = match extra {
        Some(slot) => {
            let strip = Rect::from_min_size(rect.min, egui::vec2(rect.width(), 24.0));
            pane_header(ui, editor, strip, slot);
            Rect::from_min_max(egui::pos2(rect.left(), strip.bottom()), rect.max)
        }
        None => rect,
    };
    let pixels_per_point = ui.ctx().pixels_per_point();
    if main && crate::import::files_hovering(ui.ctx()) {
        crate::import::drop_highlight(ui, rect, "Drop to import and place here");
    }
    // The device preview (Phase 100A18): the game draws in the phone's screen, not the view.
    let device = state
        .device_preview
        .filter(|_| main && state.view == ViewCamera::Game)
        .map(|preview| preview.layout([rect.left(), rect.top(), rect.width(), rect.height()]));
    let screen = device.map_or(rect, |layout| rect_of(layout.screen));
    if main {
        // A store screenshot is the screen's own pixels, not the view's.
        let device_pixels = state
            .device_preview
            .filter(|_| state.device_pixels && device.is_some())
            .map(|preview| preview.profile().pixels(preview.orientation));
        state.viewport_pixels = Some(device_pixels.unwrap_or([
            (screen.width() * pixels_per_point).round().max(1.0) as u32,
            (screen.height() * pixels_per_point).round().max(1.0) as u32,
        ]));
        state.viewport_rect = Some([
            screen.left() * pixels_per_point,
            screen.top() * pixels_per_point,
            screen.width() * pixels_per_point,
            screen.height() * pixels_per_point,
        ]);
    }
    let painter = ui.painter_at(rect);
    if let Some(layout) = &device {
        painter.rect_filled(rect, 0.0, theme::INSET);
        painter.rect(
            rect_of(layout.body),
            layout.body_radius.min(255.0),
            DEVICE_BODY,
            Stroke::new(1.5, DEVICE_EDGE),
            egui::StrokeKind::Inside,
        );
    }
    match state.viewport_texture {
        _ if !main || (state.wireframe && !(state.view == ViewCamera::Game)) => {
            painter.rect_filled(rect, 0.0, theme::WIREFRAME_BACKGROUND);
            draw_wireframe(&painter, editor, rect);
        }
        Some(texture) => {
            painter.image(
                texture,
                screen,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        None => {
            painter.rect_filled(screen, 0.0, theme::INSET);
        }
    }
    if let Some(layout) = &device {
        draw_device(&painter, layout);
    }

    // The running game wears the play color around its view.
    if !editor.is_editing() {
        painter.rect_stroke(
            rect,
            0.0,
            Stroke::new(2.0, theme::STOP),
            egui::StrokeKind::Inside,
        );
    }

    let game_view = main && state.view == ViewCamera::Game;
    let hovered = ui.rect_contains_pointer(rect);
    let aspect = rect.width() / rect.height().max(1.0);

    if game_view {
        let text = match (editor.has_game_camera(), editor.state()) {
            (true, PlayState::Editing) => "Game view (press Play to run)",
            (true, _) => "",
            (false, _) => "The scene has no active camera",
        };
        overlay_text(&painter, rect, text);
        if let Some(server) = editor.net_stats().first() {
            crate::network::draw_overlay(&painter, rect, server);
        }
        if editor.state() == PlayState::Playing
            && hovered
            && ui.input(|i| i.pointer.primary_pressed())
        {
            state.game_has_focus = true;
            editor.focus_play_client(None);
        }
        handle_drop(ui, editor, state, rect, hovered, aspect);
        return;
    }

    navigate(ui, editor, state, rect, hovered);
    if main {
        pilot(ui, editor, state, &painter, rect);
    }
    let show = state.show;
    let overlays = !show.game_view;
    if main && show.path_traced {
        draw_path_traced(ui, &painter, editor, rect);
    } else if main {
        editor.close_reference_view();
    }
    if overlays && show.grid {
        draw_grid(&painter, &editor.camera, rect, show.grid_size);
    }
    if overlays && state.weather_overlay {
        draw_weather_map(&painter, editor, rect);
    }
    if overlays {
        draw_day_arc(&painter, editor, state, rect);
        draw_extension_gizmos(&painter, editor, rect);
    }
    if overlays && show.icons {
        draw_markers(&painter, editor, rect);
    }
    if overlays {
        for entity in editor.selected() {
            if show.bounds {
                draw_selection(&painter, editor, entity, rect);
            }
            if show.gizmos {
                draw_light_gizmos(&painter, editor, entity, rect);
                draw_character_gizmos(&painter, editor, state, entity, rect);
                draw_animation_overlay(&painter, editor, state, entity, rect);
            }
        }
    }
    if overlays && show.axes {
        draw_axes(&painter, &editor.camera, rect);
    }
    if main && show.stats {
        draw_stats(&painter, editor, state, rect);
    }
    if let Some(preview) = &state.ragdoll_preview {
        let stroke = Stroke::new(1.5, theme::gizmo::PREVIEW);
        for line in &preview.lines {
            if let Some((p, q)) = project_segment(&editor.camera, rect, line.from, line.to) {
                painter.line_segment([p, q], stroke);
            }
        }
    }

    // The measuring tool and terrain brushes take the primary button.
    let measuring = state.measure.on;
    if measuring {
        measure(ui, editor, state, &painter, rect, hovered);
    }
    let brushing = measuring
        || crate::terrain::viewport(ui, editor, state, &painter, rect, hovered)
        || crate::tiles::viewport(ui, editor, state, &painter, rect, hovered)
        || (overlays && crate::level_design::viewport(ui, editor, state, &painter, rect, hovered))
        || (overlays && crate::world_panel::viewport(ui, editor, state, &painter, rect, hovered))
        || (overlays
            && show.gizmos
            && crate::water::viewport(ui, editor, state, &painter, rect, hovered));
    let over_gizmo = state.gizmo.is_focused() && editor.selection().is_some();
    let gizmo_used = !brushing && gizmo(ui, editor, state, rect);

    if hovered
        && !brushing
        && !gizmo_used
        && state.navigation.is_none()
        && ui.input(|i| i.pointer.primary_clicked() && !i.modifiers.alt)
        && let Some(pos) = ui.input(|i| i.pointer.interact_pos())
    {
        let ray = viewport_ray(&editor.camera, rect, pos);
        let picked = editor.pick(&ray);
        match picked {
            Some(entity) if ui.input(|i| i.modifiers.command) => editor.toggle_selected(entity),
            // Shift+click adds without taking away.
            Some(entity) if ui.input(|i| i.modifiers.shift) => {
                let mut selection = editor.selected();
                selection.push(entity);
                editor.set_selection(selection);
            }
            _ => editor.select(picked),
        }
        if editor.state() == PlayState::Playing {
            state.game_has_focus = false;
        }
    }
    marquee(
        ui,
        editor,
        state,
        rect,
        hovered && !brushing && !gizmo_used && !over_gizmo,
    );
    context_menu(ui, editor, state, rect, extra);

    handle_drop(ui, editor, state, rect, hovered, aspect);
    if overlays && main && rect.width() > 620.0 {
        overlay_hints(
            &painter,
            rect,
            &[
                ("RMB", "fly"),
                ("MMB", "pan"),
                ("Alt+LMB", "orbit"),
                ("Wheel", "zoom"),
                ("F", "frame"),
                ("Drag", "select"),
            ],
        );
    }
    if hovered && !main {
        painter.rect_stroke(
            rect,
            0.0,
            Stroke::new(1.0, theme::ACCENT.gamma_multiply(0.5)),
            egui::StrokeKind::Inside,
        );
    }
}

/// Piloting: the entity follows the view, one undo step per stretch of movement, and the
/// view says what it is piloting.
fn pilot(
    ui: &egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    painter: &egui::Painter,
    rect: Rect,
) {
    let Some(entity) = state.pilot else {
        return;
    };
    if !editor.is_editing() || editor.path_of(entity).is_none() {
        state.pilot = None;
        return;
    }
    if state.navigation.is_some() {
        let result = editor.move_entity_to_view(entity, Some("pilot".into()));
        state.report(result);
    } else if ui.input(|i| i.pointer.any_released()) {
        editor.end_interaction();
    }
    let name = editor
        .description(entity)
        .and_then(|d| d.name)
        .unwrap_or_else(|| "entity".into());
    let stop = crate::keymap::label("Ctrl+Shift+P");
    let text = format!("Piloting {name}    {stop} stops");
    let galley = painter.layout_no_wrap(text, egui::FontId::proportional(12.0), theme::TEXT);
    let pill = Rect::from_center_size(
        egui::pos2(rect.center().x, rect.top() + 22.0),
        galley.size() + egui::vec2(20.0, 10.0),
    );
    painter.rect_filled(pill, 5.0, theme::STOP.gamma_multiply(0.85));
    painter.galley(pill.min + egui::vec2(10.0, 5.0), galley, theme::TEXT);
}

/// Most edges the wireframe draws in a frame; past it, entities are drawn by their bounds.
const WIREFRAME_BUDGET: usize = 250_000;

/// Every entity that isn't hidden as its edges (its bounds when it has no mesh, or when the
/// frame's budget of lines is spent), the selection in the accent color.
pub(crate) fn draw_wireframe(painter: &egui::Painter, editor: &mut Editor, rect: Rect) {
    let rows: Vec<(ackee_engine::ecs::Entity, EntityKind)> = editor
        .hierarchy()
        .into_iter()
        .map(|row| (row.entity, row.kind))
        .filter(|(e, _)| !editor.is_hidden(*e))
        .collect();
    let mut drawn = 0;
    for (entity, kind) in rows {
        // Markers stand for cameras, lights and emitters; a box around them says nothing.
        if editor.mesh_geometry(entity).is_none()
            && matches!(
                kind,
                EntityKind::Camera | EntityKind::Light | EntityKind::Particles | EntityKind::Empty
            )
        {
            continue;
        }
        let color = if editor.is_selected(entity) {
            theme::ACCENT
        } else {
            match kind {
                EntityKind::Physics => theme::gizmo::COLLIDER.gamma_multiply(0.8),
                _ => theme::WIREFRAME,
            }
        };
        let stroke = Stroke::new(1.0, color);
        let edges = if drawn > WIREFRAME_BUDGET {
            Vec::new()
        } else {
            editor.wire_edges(entity)
        };
        drawn += edges.len();
        for (a, b) in edges {
            if let Some((p, q)) = project_segment(&editor.camera, rect, a, b) {
                painter.line_segment([p, q], stroke);
            }
        }
    }
}

/// The world's axes as the view sees them, in the bottom-right corner.
fn draw_axes(painter: &egui::Painter, camera: &EditorCamera, rect: Rect) {
    let centre = egui::pos2(rect.right() - 34.0, rect.bottom() - 34.0);
    let view = camera.view();
    let mut axes = [
        (Vec3::X, theme::AXIS_X, "X"),
        (Vec3::Y, theme::AXIS_Y, "Y"),
        (Vec3::Z, theme::AXIS_Z, "Z"),
    ]
    .map(|(axis, color, label)| (view.transform_vector3(axis), color, label));
    // The farthest first, so the nearest draws on top.
    axes.sort_by(|a, b| a.0.z.total_cmp(&b.0.z));
    painter.circle_filled(centre, 28.0, theme::WINDOW.gamma_multiply(0.55));
    for (direction, color, label) in axes {
        let tip = centre + egui::vec2(direction.x, -direction.y) * 20.0;
        painter.line_segment([centre, tip], Stroke::new(2.0, color));
        painter.text(
            centre + egui::vec2(direction.x, -direction.y) * 25.0,
            egui::Align2::CENTER_CENTER,
            label,
            egui::FontId::monospace(10.0),
            color,
        );
    }
}

/// Frame rate, draw counts and entity counts in the top-left corner (Show > Stats).
fn draw_stats(painter: &egui::Painter, editor: &Editor, state: &UiState, rect: Rect) {
    let seconds = state.frame_time.as_secs_f32();
    let mut lines = vec![format!(
        "{:.0} fps    {:.2} ms",
        if seconds > 0.0 { 1.0 / seconds } else { 0.0 },
        seconds * 1000.0
    )];
    if let Some(stats) = editor
        .world()
        .resource::<ackee_engine::render::Renderer>()
        .map(ackee_engine::render::Renderer::stats)
    {
        lines.push(format!(
            "{} meshes drawn, {} culled    {} draws    {} shadow draws",
            stats.visible, stats.culled, stats.forward_draws, stats.shadow_draws
        ));
        lines.push(format!(
            "{} local lights    {} particles{}",
            stats.local_lights,
            stats.particles,
            if stats.gpu_driven {
                format!("    {} meshlets", stats.meshlets)
            } else {
                String::new()
            }
        ));
    }
    let rows = editor.hierarchy().len();
    lines.push(format!(
        "{rows} entities    {} selected    {} hidden",
        editor.selected().len(),
        editor.hidden_count()
    ));
    let text = lines.join("\n");
    let galley = painter.layout_no_wrap(text, egui::FontId::monospace(11.0), theme::TEXT);
    let panel = Rect::from_min_size(
        rect.left_top() + egui::vec2(10.0, 10.0),
        galley.size() + egui::vec2(16.0, 10.0),
    );
    painter.rect_filled(panel, 5.0, theme::WINDOW.gamma_multiply(0.78));
    painter.galley(panel.min + egui::vec2(8.0, 5.0), galley, theme::TEXT);
}

/// The point of the scene under `pos`: the nearest vertex with V held, else the surface.
fn snapped_point(ui: &egui::Ui, editor: &mut Editor, rect: Rect, pos: Pos2) -> Option<Vec3> {
    let camera = editor.camera;
    let aspect = rect.width() / rect.height().max(1.0);
    if ui.input(|i| i.key_down(egui::Key::V)) {
        let uv = Vec2::new(
            (pos.x - rect.left()) / rect.width().max(1.0),
            (pos.y - rect.top()) / rect.height().max(1.0),
        );
        if let Some(vertex) = editor.nearest_vertex(&camera, aspect, uv, 0.03, &[]) {
            return Some(vertex);
        }
    }
    let ray = viewport_ray(&camera, rect, pos);
    Some(
        editor
            .raycast_surface(&ray, &[])
            .map_or_else(|| editor.point_under(&ray), |hit| hit.point),
    )
}

/// The measuring tool: press on one point, drag to another. The distance stays up until the
/// next measurement or the tool is put away.
fn measure(
    ui: &egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    painter: &egui::Painter,
    rect: Rect,
    hovered: bool,
) {
    let pointer = ui.input(|i| i.pointer.hover_pos());
    if hovered
        && ui.input(|i| i.pointer.primary_pressed() && !i.modifiers.alt)
        && let Some(pos) = pointer
    {
        let point = snapped_point(ui, editor, rect, pos);
        state.measure.start = point;
        state.measure.end = point;
        state.measure.dragging = true;
    }
    if state.measure.dragging {
        if let Some(pos) = pointer {
            state.measure.end = snapped_point(ui, editor, rect, pos).or(state.measure.end);
        }
        if !ui.input(|i| i.pointer.primary_down()) {
            state.measure.dragging = false;
        }
    }
    // Where V would snap to, under the cursor.
    if hovered
        && ui.input(|i| i.key_down(egui::Key::V))
        && let Some(pos) = pointer
        && let Some(point) = snapped_point(ui, editor, rect, pos)
        && let Some(at) = to_screen(&editor.camera, rect, point)
    {
        painter.circle_stroke(at, 5.0, Stroke::new(1.5, theme::ACCENT));
    }
    let (Some(start), Some(end)) = (state.measure.start, state.measure.end) else {
        overlay_text(
            painter,
            rect,
            "Measure: drag between two points    V snaps to vertices    Esc puts it away",
        );
        return;
    };
    let stroke = Stroke::new(2.0, theme::ACCENT);
    if let Some((p, q)) = project_segment(&editor.camera, rect, start, end) {
        painter.line_segment([p, q], stroke);
        painter.circle_filled(p, 3.5, theme::ACCENT);
        painter.circle_filled(q, 3.5, theme::ACCENT);
        let delta = end - start;
        let text = format!(
            "{:.3} m\nX {:.2}   Y {:.2}   Z {:.2}",
            delta.length(),
            delta.x,
            delta.y,
            delta.z
        );
        let galley = painter.layout_no_wrap(text, egui::FontId::monospace(11.5), theme::TEXT);
        let middle = p + (q - p) * 0.5 + egui::vec2(10.0, -10.0);
        let pill = Rect::from_min_size(middle, galley.size() + egui::vec2(12.0, 8.0));
        painter.rect_filled(pill, 4.0, theme::WINDOW.gamma_multiply(0.85));
        painter.galley(pill.min + egui::vec2(6.0, 4.0), galley, theme::TEXT);
    }
}

/// Where a point of the scene is in the view, if it is in front of the camera.
pub(crate) fn to_screen(camera: &EditorCamera, rect: Rect, point: Vec3) -> Option<Pos2> {
    let uv = camera.project(point, rect.width() / rect.height().max(1.0))?;
    Some(Pos2::new(
        rect.left() + uv.x * rect.width(),
        rect.top() + uv.y * rect.height(),
    ))
}

/// Selecting by dragging a rectangle over empty space: what is inside replaces the
/// selection, or joins it with Shift or Ctrl held.
fn marquee(ui: &egui::Ui, editor: &mut Editor, state: &mut UiState, rect: Rect, can_start: bool) {
    if can_start
        && state.marquee.is_none()
        && state.navigation.is_none()
        && ui.input(|i| i.pointer.primary_pressed() && !i.modifiers.alt)
    {
        state.marquee = ui.input(|i| i.pointer.press_origin());
    }
    let Some(start) = state.marquee else {
        return;
    };
    let current = ui
        .input(|i| i.pointer.interact_pos())
        .unwrap_or(start)
        .clamp(rect.min, rect.max);
    let dragged = (current - start).length() > 4.0;
    if ui.input(|i| i.pointer.primary_down()) {
        if dragged {
            let area = Rect::from_two_pos(start, current);
            let painter = ui.painter_at(rect);
            painter.rect_filled(area, 0.0, theme::ACCENT.gamma_multiply(0.12));
            painter.rect_stroke(
                area,
                0.0,
                Stroke::new(1.0, theme::ACCENT),
                egui::StrokeKind::Inside,
            );
        }
        return;
    }
    state.marquee = None;
    if !dragged {
        return;
    }
    let to_uv = |p: Pos2| {
        Vec2::new(
            (p.x - rect.left()) / rect.width().max(1.0),
            (p.y - rect.top()) / rect.height().max(1.0),
        )
    };
    let aspect = rect.width() / rect.height().max(1.0);
    let found = editor.entities_in_rect(aspect, to_uv(start), to_uv(current));
    let modifiers = ui.input(|i| i.modifiers);
    if modifiers.shift || modifiers.command {
        let mut selection = editor.selected();
        selection.extend(found);
        editor.set_selection(selection);
    } else {
        editor.set_selection(found);
    }
}

/// Right-clicking the scene (without turning the view) opens a menu for the selection and
/// for the point under the cursor: create or paste there, the clipboard, hiding and locking,
/// snapping to the floor.
fn context_menu(
    ui: &mut egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    rect: Rect,
    pane: Option<usize>,
) {
    let response = ui.interact(
        rect,
        ui.id().with(("scene_context", pane)),
        egui::Sense::click(),
    );
    if response.secondary_clicked()
        && let Some(pos) = response.interact_pointer_pos()
    {
        let ray = viewport_ray(&editor.camera, rect, pos);
        state.context_point = Some(editor.point_under(&ray));
        // The entity under the cursor is what the menu is about, as it is in the hierarchy.
        if let Some(entity) = editor.pick(&ray)
            && !editor.is_selected(entity)
        {
            editor.select(Some(entity));
        }
    }
    response.context_menu(|ui| {
        let editing = editor.is_editing();
        let here = state.context_point;
        ui.add_enabled_ui(editing, |ui| {
            ui.menu_button("Create Here", |ui| {
                for category in ackee_editor_core::PresetCategory::ALL {
                    ui.menu_button(category.label(), |ui| {
                        for preset in ackee_editor_core::Preset::ALL {
                            if preset.category() == category && ui.button(preset.label()).clicked()
                            {
                                let point = here.unwrap_or_else(|| editor.placement_point());
                                crate::place::create_at(editor, state, preset, point);
                                ui.close();
                            }
                        }
                    });
                }
            });
        });
        ui.separator();
        crate::level::clipboard_items(ui, editor, state, here);
        let selected = editor.selection().is_some();
        if ui
            .add_enabled(
                editing && selected,
                egui::Button::new("Duplicate").shortcut_text(crate::keymap::label("Ctrl+D")),
            )
            .clicked()
        {
            let result = editor.duplicate_selection();
            state.report(result);
            ui.close();
        }
        if ui
            .add_enabled(
                editing && selected,
                egui::Button::new("Delete").shortcut_text("Del"),
            )
            .clicked()
        {
            let result = editor.delete_selection();
            state.report(result);
            ui.close();
        }
        if let Some(here) = here
            && ui
                .add_enabled(
                    editor.selection().is_some(),
                    egui::Button::new("Set Pivot Here"),
                )
                .on_hover_text("Turn and scale the selection around this point")
                .clicked()
        {
            state.pivot_here = Some((editor.selected(), here));
            ui.close();
        }
        ui.separator();
        ui.menu_button("Select", |ui| {
            crate::level::select_menu(ui, editor, &state.prefs.keys.clone())
        });
        crate::level::entity_menu(ui, editor, state);
    });
}

/// What the mouse and keys do in the view, along its bottom edge: each key drawn as a key,
/// then what it does. A line of words run together read as a sentence; this reads as a legend.
fn overlay_hints(painter: &egui::Painter, rect: Rect, hints: &[(&str, &str)]) {
    const KEY_PADDING: f32 = 5.0;
    const GAP: f32 = 5.0;
    const BETWEEN: f32 = 12.0;
    let laid: Vec<_> = hints
        .iter()
        .map(|(key, does)| {
            (
                painter.layout_no_wrap(
                    (*key).to_owned(),
                    egui::FontId::monospace(10.0),
                    theme::TEXT,
                ),
                painter.layout_no_wrap(
                    (*does).to_owned(),
                    egui::FontId::proportional(11.5),
                    theme::TEXT_SECONDARY,
                ),
            )
        })
        .collect();
    let width: f32 = laid
        .iter()
        .map(|(key, does)| key.size().x + KEY_PADDING * 2.0 + GAP + does.size().x)
        .sum::<f32>()
        + BETWEEN * laid.len().saturating_sub(1) as f32;
    let height = 24.0;
    let pill = Rect::from_min_size(
        egui::pos2(rect.left() + 10.0, rect.bottom() - 10.0 - height),
        egui::vec2(width + 16.0, height),
    );
    painter.rect_filled(pill, 6.0, theme::WINDOW.gamma_multiply(0.82));
    let middle = pill.center().y;
    let mut x = pill.left() + 8.0;
    for (key, does) in laid {
        let cap = Rect::from_min_size(
            egui::pos2(x, middle - 8.0),
            egui::vec2(key.size().x + KEY_PADDING * 2.0, 16.0),
        );
        painter.rect_filled(cap, 3.0, theme::RAISED);
        painter.rect_stroke(
            cap,
            3.0,
            Stroke::new(1.0, theme::LINE),
            egui::StrokeKind::Inside,
        );
        painter.galley(cap.center() - key.size() * 0.5, key, theme::TEXT);
        x = cap.right() + GAP;
        let size = does.size();
        painter.galley(
            egui::pos2(x, middle - size.y * 0.5),
            does,
            theme::TEXT_SECONDARY,
        );
        x += size.x + BETWEEN;
    }
}

fn overlay_text(painter: &egui::Painter, rect: Rect, text: &str) {
    if text.is_empty() {
        return;
    }
    let galley = painter.layout_no_wrap(
        text.to_owned(),
        egui::FontId::proportional(11.5),
        theme::TEXT_SECONDARY,
    );
    let pill = Rect::from_min_size(
        egui::pos2(
            rect.left() + 10.0,
            rect.bottom() - 10.0 - galley.size().y - 10.0,
        ),
        galley.size() + egui::vec2(18.0, 10.0),
    );
    painter.rect_filled(pill, 5.0, theme::WINDOW.gamma_multiply(0.78));
    painter.galley(
        pill.min + egui::vec2(9.0, 5.0),
        galley,
        theme::TEXT_SECONDARY,
    );
}

pub(crate) fn viewport_ray(camera: &EditorCamera, rect: Rect, pos: Pos2) -> Ray {
    let uv = Vec2::new(
        (pos.x - rect.left()) / rect.width().max(1.0),
        (pos.y - rect.top()) / rect.height().max(1.0),
    );
    camera.ray(uv, rect.width() / rect.height().max(1.0))
}

fn navigate(ui: &egui::Ui, editor: &mut Editor, state: &mut UiState, rect: Rect, hovered: bool) {
    let input = ui.input(|i| i.clone());
    let pointer = &input.pointer;
    if hovered && state.navigation.is_none() {
        state.navigation = if pointer.button_pressed(PointerButton::Secondary) {
            Some(Navigation::Look)
        } else if pointer.button_pressed(PointerButton::Middle) {
            Some(Navigation::Pan)
        } else if pointer.button_pressed(PointerButton::Primary)
            && input.modifiers.alt
            // Alt-dragging a gizmo handle copies the selection instead.
            && !(state.gizmo.is_focused() && editor.selection().is_some())
        {
            Some(Navigation::Orbit)
        } else {
            None
        };
    }
    let delta = pointer.delta();
    let delta = Vec2::new(delta.x, delta.y);
    match state.navigation {
        // An axis view has nothing to turn: the right button slides it instead.
        Some(Navigation::Look) if pointer.secondary_down() && editor.camera.orthographic => {
            editor.camera.pan(delta, rect.height());
        }
        Some(Navigation::Look) if pointer.secondary_down() => {
            editor.camera.look(delta);
            let speed = editor.camera.distance.clamp(2.0, 60.0)
                * editor.camera.speed
                * if input.modifiers.shift { 3.0 } else { 1.0 }
                * input.stable_dt.min(0.1);
            let axis = |positive: egui::Key, negative: egui::Key| {
                f32::from(u8::from(input.key_down(positive)))
                    - f32::from(u8::from(input.key_down(negative)))
            };
            let fly = Vec3::new(
                axis(egui::Key::D, egui::Key::A),
                axis(egui::Key::E, egui::Key::Q),
                axis(egui::Key::W, egui::Key::S),
            );
            if fly != Vec3::ZERO {
                editor.camera.fly(fly * speed);
                ui.ctx().request_repaint();
            }
        }
        Some(Navigation::Pan) if pointer.middle_down() => editor.camera.pan(delta, rect.height()),
        Some(Navigation::Orbit) if pointer.primary_down() => editor.camera.orbit(delta),
        Some(_) => state.navigation = None,
        None => {}
    }
    if hovered {
        let scroll = input.smooth_scroll_delta.y;
        if scroll != 0.0 {
            // While flying the wheel sets the speed, as it does in Unreal.
            if state.navigation == Some(Navigation::Look) && !editor.camera.orthographic {
                editor.camera.speed =
                    (editor.camera.speed * 1.25f32.powf(scroll / 50.0)).clamp(0.05, 16.0);
            } else {
                editor.camera.zoom(scroll / 60.0);
            }
        }
    }
}

fn to_dmat4(matrix: Mat4) -> DMat4 {
    DMat4::from_cols_array(&matrix.to_cols_array().map(f64::from))
}

/// Shows the transform gizmo on the selection. Returns whether the pointer is using it.
///
/// The gizmo sits on the primary entity and moves every selected entity that isn't locked,
/// as a group around it. Alt-dragging copies the selection first and moves the copies.
fn gizmo(ui: &egui::Ui, editor: &mut Editor, state: &mut UiState, rect: Rect) -> bool {
    if !ui.input(|i| i.pointer.primary_down()) {
        state.gizmo_dragging = false;
    }
    let (Some(entity), true) = (editor.selection(), state.navigation.is_none()) else {
        return false;
    };
    if editor.is_locked(entity) {
        return false;
    }
    let Some(primary) = editor.world_transform(entity) else {
        return false;
    };
    // The gizmo sits on the pivot, turned and scaled like the primary entity.
    let transform = Transform {
        translation: crate::level::pivot_point(editor, state).unwrap_or(primary.translation),
        ..primary
    };
    let on_primary = transform.translation.abs_diff_eq(primary.translation, 1e-6);
    let camera = editor.camera;
    let aspect = rect.width() / rect.height().max(1.0);
    // The gizmo expects an OpenGL-style depth range; screen positions are the same.
    let projection = camera.projection_gl(aspect);
    let snapping = state.snapping || ui.input(|i| i.modifiers.command);
    state.gizmo.update_config(GizmoConfig {
        view_matrix: to_dmat4(camera.view()).into(),
        projection_matrix: to_dmat4(projection).into(),
        viewport: rect,
        modes: match state.gizmo_kind {
            GizmoKind::Translate => GizmoMode::all_translate(),
            GizmoKind::Rotate => GizmoMode::all_rotate(),
            GizmoKind::Scale => GizmoMode::all_scale(),
        },
        orientation: if state.gizmo_local {
            GizmoOrientation::Local
        } else {
            GizmoOrientation::Global
        },
        snapping,
        snap_distance: state.snap.translate,
        snap_angle: state.snap.rotate.to_radians(),
        snap_scale: state.snap.scale,
        visuals: GizmoVisuals {
            gizmo_size: 90.0,
            stroke_width: 3.0,
            ..Default::default()
        },
        pixels_per_point: ui.ctx().pixels_per_point(),
        ..*state.gizmo.config()
    });
    let target = transform_gizmo_egui::math::Transform::from_scale_rotation_translation(
        DVec3::from_array(transform.scale.to_array().map(f64::from)),
        DQuat::from_array(transform.rotation.to_array().map(f64::from)),
        DVec3::from_array(transform.translation.to_array().map(f64::from)),
    );
    // With collider handles on, the scale tool resizes the collider's shape instead.
    let collider_handles = state.collider_handles
        && state.gizmo_kind == GizmoKind::Scale
        && editor.is_editing()
        && editor
            .description(entity)
            .is_some_and(|d| d.collider.is_some());
    if let Some((_, updated)) = state.gizmo.interact(ui, &[target])
        && let Some(updated) = updated.first()
    {
        let starting = !state.gizmo_dragging;
        state.gizmo_dragging = true;
        if starting && !collider_handles && editor.is_editing() && ui.input(|i| i.modifiers.alt) {
            // The copies take the selection and are what the rest of the drag moves.
            if let Err(error) = editor.duplicate_selection() {
                state.error(error);
                return true;
            }
        }
        let scale = DVec3::from(updated.scale);
        if collider_handles {
            let ratio = Vec3::new(
                (scale.x / f64::from(transform.scale.x.max(1e-6))) as f32,
                (scale.y / f64::from(transform.scale.y.max(1e-6))) as f32,
                (scale.z / f64::from(transform.scale.z.max(1e-6))) as f32,
            );
            let result = editor.modify(entity, "Collider handles", Some("collider".into()), |d| {
                if let Some(collider) = &mut d.collider {
                    ackee_editor_core::gizmos::scale_shape(&mut collider.shape, ratio);
                }
            });
            state.report(result);
            return true;
        }
        let rotation = DQuat::from(updated.rotation);
        let translation = DVec3::from(updated.translation);
        let moved = Transform {
            translation: Vec3::new(
                translation.x as f32,
                translation.y as f32,
                translation.z as f32,
            ),
            rotation: ackee_engine::core::math::Quat::from_xyzw(
                rotation.x as f32,
                rotation.y as f32,
                rotation.z as f32,
                rotation.w as f32,
            ),
            scale: Vec3::new(scale.x as f32, scale.y as f32, scale.z as f32),
        };
        let mut moved = moved;
        if state.gizmo_kind == GizmoKind::Translate
            && let Some(pos) = ui.input(|i| i.pointer.interact_pos())
        {
            snap_move(ui, editor, state, rect, pos, &transform, &mut moved);
        }
        let result = if editor.movable_selection().len() > 1 || !on_primary {
            editor.transform_selection(&transform, &moved, Some("gizmo".into()))
        } else {
            let primary = editor.selection().unwrap_or(entity);
            editor.set_world_transform(primary, moved, Some("gizmo".into()))
        };
        state.report(result);
        return true;
    }
    state.gizmo.is_focused()
}

/// Moving onto what is under the cursor: with V held, the pivot goes to the nearest vertex of
/// another entity; with surface snapping on, the selection goes onto the surface there (its
/// bottom resting on it) and, with aligning on, turns to stand on it.
fn snap_move(
    ui: &egui::Ui,
    editor: &mut Editor,
    state: &UiState,
    rect: Rect,
    pos: Pos2,
    from: &Transform,
    moved: &mut Transform,
) {
    let moving = editor.movable_selection();
    let camera = editor.camera;
    let aspect = rect.width() / rect.height().max(1.0);
    if ui.input(|i| i.key_down(egui::Key::V)) {
        let uv = Vec2::new(
            (pos.x - rect.left()) / rect.width().max(1.0),
            (pos.y - rect.top()) / rect.height().max(1.0),
        );
        if let Some(vertex) = editor.nearest_vertex(&camera, aspect, uv, 0.03, &moving) {
            moved.translation = vertex;
        }
        return;
    }
    if !state.surface_snap {
        return;
    }
    let ray = viewport_ray(&camera, rect, pos);
    let Some(hit) = editor.raycast_surface(&ray, &moving) else {
        return;
    };
    // How far the pivot is above the selection's bottom, kept above the surface.
    let lift = editor
        .selection_bounds()
        .map_or(0.0, |bounds| (from.translation.y - bounds.min.y).max(0.0));
    moved.translation = hit.point + hit.normal * lift;
    if state.align_to_surface {
        let up = (from.rotation * Vec3::Y).normalize_or(Vec3::Y);
        moved.rotation =
            ackee_engine::core::math::Quat::from_rotation_arc(up, hit.normal) * from.rotation;
    }
}

/// Projects a world-space segment into the viewport, clipped against the near plane.
pub(crate) fn project_segment(
    camera: &EditorCamera,
    rect: Rect,
    a: Vec3,
    b: Vec3,
) -> Option<(Pos2, Pos2)> {
    let view = camera.view();
    let (mut a, mut b) = (view.transform_point3(a), view.transform_point3(b));
    let near = camera.clip_depth();
    if a.z > near && b.z > near {
        return None;
    }
    if a.z > near {
        a = b + (a - b) * ((near - b.z) / (a.z - b.z));
    } else if b.z > near {
        b = a + (b - a) * ((near - a.z) / (b.z - a.z));
    }
    let projection = camera.projection(rect.width() / rect.height().max(1.0));
    let to_screen = |p: Vec3| {
        let ndc = projection.project_point3(p);
        Pos2::new(
            rect.left() + (ndc.x + 1.0) * 0.5 * rect.width(),
            rect.top() + (1.0 - ndc.y) * 0.5 * rect.height(),
        )
    };
    Some((to_screen(a), to_screen(b)))
}

/// The grid on the ground (or, in the Front, Back and Side views, on the plane facing the
/// view), `size` metres between lines and every tenth brighter, around where the camera looks.
/// Seen from far enough away the lines thin out by tens.
fn draw_grid(painter: &egui::Painter, camera: &EditorCamera, rect: Rect, size: f32) {
    use ackee_editor_core::ViewAngle;
    const LINES: i64 = 50;
    let (u, v) = match camera.view_angle() {
        ViewAngle::Front | ViewAngle::Back => (Vec3::X, Vec3::Y),
        ViewAngle::Left | ViewAngle::Right => (Vec3::Z, Vec3::Y),
        _ => (Vec3::X, Vec3::Z),
    };
    let mut step = size.max(0.01);
    while camera.distance / step > 150.0 {
        step *= 10.0;
    }
    let cell = |axis: Vec3| (camera.focus.dot(axis) / step).round() as i64;
    let (cu, cv) = (cell(u), cell(v));
    let extent = LINES as f32 * step;
    let colour = |axis: Vec3| {
        if axis == Vec3::X {
            theme::AXIS_X
        } else if axis == Vec3::Y {
            theme::AXIS_Y
        } else {
            theme::AXIS_Z
        }
    };
    // Lines along `along`, spread out along `across` around cell `centre`.
    let lines = |along: Vec3, across: Vec3, centre: i64, middle: i64| {
        let mid = middle as f32 * step;
        for k in centre - LINES..=centre + LINES {
            let offset = across * (k as f32 * step);
            let a = offset + along * (mid - extent);
            let b = offset + along * (mid + extent);
            let stroke = if k == 0 {
                Stroke::new(1.5, colour(along).gamma_multiply(0.8))
            } else if k % 10 == 0 {
                Stroke::new(1.0, Color32::from_white_alpha(60))
            } else {
                Stroke::new(1.0, Color32::from_white_alpha(22))
            };
            if let Some((p, q)) = project_segment(camera, rect, a, b) {
                painter.line_segment([p, q], stroke);
            }
        }
    };
    lines(u, v, cv, cu);
    lines(v, u, cu, cv);
}

fn draw_markers(painter: &egui::Painter, editor: &Editor, rect: Rect) {
    let aspect = rect.width() / rect.height().max(1.0);
    for (entity, transform, kind) in editor.markers() {
        if editor.is_hidden(entity) {
            continue;
        }
        let Some(uv) = editor.camera.project(transform.translation, aspect) else {
            continue;
        };
        let pos = Pos2::new(
            rect.left() + uv.x * rect.width(),
            rect.top() + uv.y * rect.height(),
        );
        if !rect.contains(pos) {
            continue;
        }
        let selected = editor.is_selected(entity);
        let color = match kind {
            EntityKind::Light => theme::gizmo::LIGHT,
            EntityKind::Particles => theme::gizmo::JOINT,
            _ => theme::gizmo::CAMERA,
        };
        let color = if selected { Color32::WHITE } else { color };
        painter.circle_stroke(pos, 9.0, Stroke::new(2.0, color));
        let label = match kind {
            EntityKind::Light => "L",
            EntityKind::Particles => "*",
            _ => "C",
        };
        painter.text(
            pos,
            egui::Align2::CENTER_CENTER,
            label,
            egui::FontId::monospace(11.0),
            color,
        );
        // Where it points.
        if let Some((p, q)) = project_segment(
            &editor.camera,
            rect,
            transform.translation,
            transform.translation + transform.forward() * 1.5,
        ) {
            painter.line_segment([p, q], Stroke::new(1.5, color.gamma_multiply(0.8)));
        }
    }
}

/// The stroke for a gizmo line.
pub(crate) fn gizmo_stroke(shape: GizmoShape) -> Stroke {
    match shape {
        GizmoShape::LightRange => Stroke::new(1.2, theme::gizmo::LIGHT),
        GizmoShape::InnerCone => Stroke::new(1.0, theme::gizmo::LIGHT.gamma_multiply(0.47)),
        GizmoShape::ProbeVolume => Stroke::new(1.5, theme::gizmo::PROBE),
        GizmoShape::RenderVolume => Stroke::new(1.5, theme::gizmo::VOLUME),
        GizmoShape::RenderVolumeInner => Stroke::new(1.0, theme::gizmo::VOLUME.gamma_multiply(0.5)),
        GizmoShape::Collider => Stroke::new(1.2, theme::gizmo::COLLIDER),
        GizmoShape::JointAnchor => Stroke::new(1.8, theme::gizmo::JOINT),
        GizmoShape::JointLimit => Stroke::new(1.0, theme::gizmo::JOINT.gamma_multiply(0.67)),
        GizmoShape::RagdollBone => Stroke::new(1.2, theme::gizmo::RAGDOLL),
        GizmoShape::RagdollLimit => Stroke::new(1.0, theme::gizmo::RAGDOLL.gamma_multiply(0.59)),
        GizmoShape::TerrainBrush => Stroke::new(1.8, Color32::from_rgb(255, 255, 255)),
        GizmoShape::TerrainBrushInner => {
            Stroke::new(1.2, Color32::from_rgba_unmultiplied(255, 255, 255, 140))
        }
        GizmoShape::Bone => Stroke::new(1.2, Color32::from_rgb(150, 200, 255)),
        GizmoShape::Joint => Stroke::new(1.0, Color32::from_rgba_unmultiplied(150, 200, 255, 170)),
        GizmoShape::JointSelected => Stroke::new(2.0, Color32::from_rgb(255, 235, 120)),
        GizmoShape::SocketAxis => Stroke::new(1.5, Color32::from_rgb(120, 255, 210)),
        GizmoShape::IkChain => Stroke::new(1.6, Color32::from_rgb(255, 170, 90)),
        GizmoShape::IkPole => Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 170, 90, 150)),
        GizmoShape::IkTarget => Stroke::new(1.8, Color32::from_rgb(255, 110, 110)),
        GizmoShape::LookAtTarget => Stroke::new(1.6, Color32::from_rgb(200, 140, 255)),
        GizmoShape::FootRay => {
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(160, 220, 160, 170))
        }
        GizmoShape::HairStrand => {
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(220, 180, 140, 120))
        }
        GizmoShape::SunPath => Stroke::new(1.2, theme::gizmo::LIGHT.gamma_multiply(0.55)),
        GizmoShape::SunNow => Stroke::new(2.2, theme::gizmo::LIGHT),
        GizmoShape::MoonPath => {
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(150, 180, 230, 90))
        }
        GizmoShape::MoonNow => Stroke::new(1.8, Color32::from_rgb(180, 200, 240)),
        GizmoShape::Horizon => Stroke::new(1.0, Color32::from_white_alpha(60)),
        GizmoShape::NavLink => Stroke::new(1.8, Color32::from_rgb(255, 215, 60)),
        GizmoShape::WaterOutline => Stroke::new(1.6, Color32::from_rgb(80, 180, 255)),
        GizmoShape::WaterHandle => Stroke::new(2.0, Color32::from_rgb(200, 240, 255)),
        GizmoShape::WeatherVolume => Stroke::new(1.5, Color32::from_rgb(170, 140, 255)),
        GizmoShape::WeatherVolumeFalloff => {
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(170, 140, 255, 110))
        }
        GizmoShape::StormCell => Stroke::new(1.8, Color32::from_rgb(120, 130, 160)),
        GizmoShape::WindMotor => Stroke::new(1.5, Color32::from_rgb(140, 230, 200)),
        GizmoShape::RigBefore => {
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(170, 170, 190, 140))
        }
        GizmoShape::RigAfter => Stroke::new(1.8, Color32::from_rgb(120, 230, 255)),
        GizmoShape::RigEffector => Stroke::new(1.8, Color32::from_rgb(255, 110, 110)),
        GizmoShape::RigConstraint => Stroke::new(1.4, Color32::from_rgb(255, 200, 90)),
        GizmoShape::NavArea => Stroke::new(1.4, Color32::from_rgb(70, 150, 255)),
        GizmoShape::ReverbZone => Stroke::new(1.4, Color32::from_rgb(120, 200, 180)),
        GizmoShape::ReverbZoneInner => {
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(120, 200, 180, 110))
        }
        GizmoShape::StreamingVolume => Stroke::new(1.4, Color32::from_rgb(230, 160, 70)),
        GizmoShape::StreamingMargin => {
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(230, 160, 70, 90))
        }
        GizmoShape::Room => Stroke::new(1.4, Color32::from_rgb(110, 220, 120)),
        GizmoShape::Portal => Stroke::new(1.8, Color32::from_rgb(80, 150, 255)),
        GizmoShape::PortalShut => Stroke::new(1.8, Color32::from_rgb(240, 80, 60)),
    }
}

/// The Path Traced view over the scene (Phase 48b): a sample a pixel more each frame.
fn draw_path_traced(ui: &egui::Ui, painter: &egui::Painter, editor: &mut Editor, rect: Rect) {
    let id = egui::Id::new("path traced view");
    match editor.reference_view(rect.width() as u32, rect.height() as u32) {
        Ok(image) => {
            let color = egui::ColorImage::from_rgba_unmultiplied(
                [image.width as usize, image.height as usize],
                &image.rgba8,
            );
            let mut texture: Option<egui::TextureHandle> = ui.data(|d| d.get_temp(id));
            match &mut texture {
                Some(handle) => handle.set(color, egui::TextureOptions::LINEAR),
                None => {
                    texture = Some(ui.ctx().load_texture(
                        "path traced view",
                        color,
                        egui::TextureOptions::LINEAR,
                    ));
                }
            }
            let handle = texture.expect("made above");
            painter.image(
                handle.id(),
                rect,
                Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
            ui.data_mut(|d| d.insert_temp(id, handle));
            painter.text(
                rect.left_bottom() + egui::vec2(8.0, -8.0),
                egui::Align2::LEFT_BOTTOM,
                format!(
                    "Path traced: {} samples, exposure {:.3e}",
                    image.samples, image.exposure
                ),
                egui::FontId::proportional(12.0),
                theme::TEXT,
            );
            ui.ctx().request_repaint();
        }
        Err(error) => {
            painter.text(
                rect.left_bottom() + egui::vec2(8.0, -8.0),
                egui::Align2::LEFT_BOTTOM,
                format!("Path traced view unavailable: {error}"),
                egui::FontId::proportional(12.0),
                theme::STOP,
            );
        }
    }
}

/// The lines editor extensions' gizmos draw for the selection (Phase 47e).
fn draw_extension_gizmos(painter: &egui::Painter, editor: &mut Editor, rect: Rect) {
    for line in editor.extension_gizmos() {
        let [r, g, b, a] = line.rgba.to_be_bytes();
        let stroke = Stroke::new(1.5, egui::Color32::from_rgba_unmultiplied(r, g, b, a));
        let (from, to) = (Vec3::from(line.from), Vec3::from(line.to));
        if let Some((p, q)) = project_segment(&editor.camera, rect, from, to) {
            painter.line_segment([p, q], stroke);
        }
    }
}

/// The day's arc over the scene: drawn while the Weather card is on screen, and whenever a
/// light the weather turns is selected, which are the two moments someone is asking where the
/// sun goes.
/// The weather map over the ground round the camera's focus (Phase 53h): a square of cells
/// tinted by what falls there and how hard, a faint grey where it is only cloudy; every
/// volume's outline and falloff; and each storm cell as a disc, with the track it will drift
/// along for the rest of its life and its front, the edge it leads with.
fn draw_weather_map(painter: &egui::Painter, editor: &Editor, rect: Rect) {
    use ackee_engine::scene::format::PrecipitationKindDesc as Kind;
    use ackee_engine::scene::weather_map::WeatherVolumeShapeDesc;

    let camera = &editor.camera;
    let focus = camera.focus;
    // Wide enough to see a storm coming from a few hundred metres up, never so wide a cell is
    // a dot.
    let extent = (camera.distance * 6.0).clamp(240.0, 6000.0);
    let size = 32;
    let Some(overlay) = editor.weather_overlay([focus.x, focus.z], extent, size, focus.y) else {
        return;
    };
    let ground = focus.y;
    for cell in &overlay.cells {
        let [x, z] = cell.corner;
        let corners = [
            Vec3::new(x, ground, z),
            Vec3::new(x + overlay.cell, ground, z),
            Vec3::new(x + overlay.cell, ground, z + overlay.cell),
            Vec3::new(x, ground, z + overlay.cell),
        ];
        let points: Option<Vec<Pos2>> = corners
            .iter()
            .map(|&c| to_screen(camera, rect, c))
            .collect();
        let Some(points) = points else {
            continue;
        };
        let (rgb, alpha) = if cell.precipitation > 0.01 {
            let rgb = match cell.kind {
                Kind::Snow => [235, 240, 255],
                Kind::Sleet => [150, 200, 230],
                Kind::Hail => [200, 160, 240],
                Kind::Dust => [210, 160, 90],
                Kind::Ash => [110, 105, 100],
                Kind::Rain | Kind::Auto => [60, 120, 230],
            };
            (rgb, 30.0 + 110.0 * cell.precipitation.clamp(0.0, 1.0))
        } else {
            ([150, 150, 160], 40.0 * cell.cloud_cover.clamp(0.0, 1.0))
        };
        if alpha < 2.0 {
            continue;
        }
        painter.add(egui::Shape::convex_polygon(
            points,
            Color32::from_rgba_unmultiplied(rgb[0], rgb[1], rgb[2], alpha as u8),
            Stroke::NONE,
        ));
    }
    let line = |a: Vec3, b: Vec3, stroke: Stroke| {
        if let Some((p, q)) = project_segment(camera, rect, a, b) {
            painter.line_segment([p, q], stroke);
        }
    };
    let ring = |centre: Vec3, radius: f32, stroke: Stroke| {
        const SEGMENTS: usize = 48;
        for i in 0..SEGMENTS {
            let angle = |i: usize| i as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
            let a = centre + Vec3::new(angle(i).cos(), 0.0, angle(i).sin()) * radius;
            let b = centre + Vec3::new(angle(i + 1).cos(), 0.0, angle(i + 1).sin()) * radius;
            line(a, b, stroke);
        }
    };
    let volume = Stroke::new(1.5, Color32::from_rgb(120, 220, 160));
    let falloff = Stroke::new(1.0, Color32::from_rgba_unmultiplied(120, 220, 160, 110));
    for v in &overlay.volumes {
        let centre = Vec3::new(v.center.x, ground, v.center.z);
        match v.shape {
            WeatherVolumeShapeDesc::Sphere { radius } => {
                ring(centre, radius, volume);
                if v.falloff > 0.0 {
                    ring(centre, radius + v.falloff, falloff);
                }
            }
            WeatherVolumeShapeDesc::Box { half_extents } => {
                for (grow, stroke) in [(0.0, volume), (v.falloff, falloff)] {
                    if grow < 0.0 || (grow == 0.0 && stroke == falloff) {
                        continue;
                    }
                    let (hx, hz) = (half_extents[0] + grow, half_extents[2] + grow);
                    let c = [
                        centre + Vec3::new(-hx, 0.0, -hz),
                        centre + Vec3::new(hx, 0.0, -hz),
                        centre + Vec3::new(hx, 0.0, hz),
                        centre + Vec3::new(-hx, 0.0, hz),
                    ];
                    for i in 0..4 {
                        line(c[i], c[(i + 1) % 4], stroke);
                    }
                }
            }
        }
    }
    for storm in &overlay.storms {
        let alpha = (80.0 + 175.0 * storm.strength) as u8;
        let disc = Stroke::new(2.0, Color32::from_rgba_unmultiplied(255, 200, 60, alpha));
        let centre = Vec3::new(storm.at[0], ground, storm.at[1]);
        ring(centre, storm.radius, disc);
        let track = Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 200, 60, 140));
        for pair in storm.track.windows(2) {
            line(
                Vec3::new(pair[0][0], ground, pair[0][1]),
                Vec3::new(pair[1][0], ground, pair[1][1]),
                track,
            );
        }
        // The front: the arc of its edge it leads with, a third of the way round each side.
        if let Some(next) = storm.track.get(1) {
            let heading = Vec3::new(next[0] - storm.at[0], 0.0, next[1] - storm.at[1]);
            if heading.length() > 1e-3 {
                let ahead = heading.normalize();
                let front = Stroke::new(3.0, Color32::from_rgb(255, 120, 40));
                let side = Vec3::new(-ahead.z, 0.0, ahead.x);
                const ARC: usize = 16;
                for i in 0..ARC {
                    let at = |i: usize| {
                        let t = (i as f32 / ARC as f32 - 0.5) * std::f32::consts::FRAC_PI_2 * 1.3;
                        centre + (ahead * t.cos() + side * t.sin()) * storm.radius
                    };
                    line(at(i), at(i + 1), front);
                }
            }
        }
    }
    overlay_text(
        painter,
        rect,
        "Weather map: blue rain, white snow, pale blue sleet, violet hail, tan dust, grey ash; \
         storms in amber with their tracks, fronts in orange",
    );
}

fn draw_day_arc(painter: &egui::Painter, editor: &Editor, state: &UiState, rect: Rect) {
    /// How long after the weather card was last drawn the arc stays up. Longer than a frame
    /// at any frame rate the editor runs at, short enough to go away when the tab does.
    const LINGER: std::time::Duration = std::time::Duration::from_millis(400);

    let light = editor
        .selected()
        .into_iter()
        .find(|&entity| editor.is_celestial_light(entity));
    let asked = state
        .weather_shown
        .is_some_and(|shown| shown.elapsed() < LINGER);
    if !asked && light.is_none() {
        return;
    }
    for line in editor.day_arc_lines(light) {
        if let Some((p, q)) = project_segment(&editor.camera, rect, line.from, line.to) {
            painter.line_segment([p, q], gizmo_stroke(line.shape));
        }
    }
}

/// A selected character's skeleton, sockets, inverse kinematics chains and hair, as the
/// Model section's checkboxes have them.
fn draw_character_gizmos(
    painter: &egui::Painter,
    editor: &mut Editor,
    state: &UiState,
    entity: ackee_engine::ecs::Entity,
    rect: Rect,
) {
    let debugging = state
        .model
        .rig_debug
        .is_some_and(|debug| debug.entity == entity);
    if !state.model.gizmos.any() && !debugging {
        return;
    }
    let joint = state.model.selected_joint;
    let mut lines = editor.character_lines(entity, joint, state.model.gizmos);
    // The rig debugger's step, over everything else (Phase 65c).
    if let Some(debug) = state.model.rig_debug.filter(|debug| debug.entity == entity) {
        lines.extend(editor.rig_debug_lines(entity, debug.step, debug.view));
    }
    for line in lines {
        if let Some((p, q)) = project_segment(&editor.camera, rect, line.from, line.to) {
            painter.line_segment([p, q], gizmo_stroke(line.shape));
        }
    }
}

/// A selected light's range (and a spot light's cones), a probe volume's box and probes, a
/// collider's shape, a joint's anchor and limits, and a ragdoll's bones and limits.
fn draw_light_gizmos(
    painter: &egui::Painter,
    editor: &mut Editor,
    entity: ackee_engine::ecs::Entity,
    rect: Rect,
) {
    let mut lines = editor.gizmo_lines(entity);
    lines.extend(editor.ragdoll_lines(entity));
    for line in lines {
        if let Some((p, q)) = project_segment(&editor.camera, rect, line.from, line.to) {
            painter.line_segment([p, q], gizmo_stroke(line.shape));
        }
    }
    let aspect = rect.width() / rect.height().max(1.0);
    for point in editor.probe_points(entity) {
        let Some(uv) = editor.camera.project(point, aspect) else {
            continue;
        };
        let pos = Pos2::new(
            rect.left() + uv.x * rect.width(),
            rect.top() + uv.y * rect.height(),
        );
        if rect.contains(pos) {
            painter.circle_filled(pos, 2.0, theme::gizmo::PROBE.gamma_multiply(0.67));
        }
    }
}

fn draw_selection(
    painter: &egui::Painter,
    editor: &mut Editor,
    entity: ackee_engine::ecs::Entity,
    rect: Rect,
) {
    const EDGES: [(usize, usize); 12] = [
        (0, 1),
        (1, 2),
        (2, 3),
        (3, 0),
        (4, 5),
        (5, 6),
        (6, 7),
        (7, 4),
        (0, 4),
        (1, 5),
        (2, 6),
        (3, 7),
    ];
    let stroke = Stroke::new(1.5, theme::ACCENT);
    for (bounds, matrix) in editor.shapes(entity) {
        let corners = bounds.corners().map(|c| matrix.transform_point3(c));
        for (a, b) in EDGES {
            if let Some((p, q)) = project_segment(&editor.camera, rect, corners[a], corners[b]) {
                painter.line_segment([p, q], stroke);
            }
        }
    }
}

/// Places prefabs and models dropped from the content browser where the cursor points.
fn handle_drop(
    ui: &egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    rect: Rect,
    hovered: bool,
    _aspect: f32,
) {
    let ctx = ui.ctx();
    let preset = egui::DragAndDrop::has_payload_of_type::<crate::place::PresetPayload>(ctx);
    if !hovered || !(preset || egui::DragAndDrop::has_payload_of_type::<AssetPayload>(ctx)) {
        return;
    }
    let Some(pos) = ui.input(|i| i.pointer.hover_pos()) else {
        return;
    };
    // On whatever is under the cursor: an entity, a terrain, or the ground plane.
    let ray = viewport_ray(&editor.camera, rect, pos);
    let point = editor.point_under(&ray);
    if let Some(uv) = editor
        .camera
        .project(point, rect.width() / rect.height().max(1.0))
    {
        let at = Pos2::new(
            rect.left() + uv.x * rect.width(),
            rect.top() + uv.y * rect.height(),
        );
        ui.painter_at(rect)
            .circle_stroke(at, 12.0, Stroke::new(2.0, theme::gizmo::DROP));
    }
    if ui.input(|i| i.pointer.any_released()) {
        if let Some(payload) = egui::DragAndDrop::take_payload::<crate::place::PresetPayload>(ctx) {
            crate::place::create_at(editor, state, payload.0, point);
        } else if let Some(payload) = egui::DragAndDrop::take_payload::<AssetPayload>(ctx) {
            let result = editor.instantiate(&payload.0, point);
            state.report(result);
        }
    }
}

/// The Animation panel's lines over a selected character (Phase 80): a motion-matching node's
/// candidates and a take's onion skins.
fn draw_animation_overlay(
    painter: &egui::Painter,
    editor: &Editor,
    state: &UiState,
    entity: ackee_engine::ecs::Entity,
    rect: Rect,
) {
    for line in crate::animation::overlay_lines(editor, state, entity) {
        if let Some((p, q)) = project_segment(&editor.camera, rect, line.from, line.to) {
            painter.line_segment([p, q], gizmo_stroke(line.shape));
        }
    }
}
