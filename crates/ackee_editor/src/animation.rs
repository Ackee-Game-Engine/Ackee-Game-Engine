//! The Animation tab (Phase 80, the Animator's Desk): five views over a character's clips.
//!
//! - **Clips (80a):** a clip's notify windows, events, sync markers and float curves on a
//!   timeline, and a montage's sections; drag a window, a marker or a section to move it,
//!   add at the playhead, remove what is picked. Every change is an undo step of the file.
//! - **Retarget (80b):** a chain map between two models -- proposed from their shapes, its
//!   chains edited -- with the source clip and the retargeted pose side by side.
//! - **Matching (80c):** a motion-matching database's clips, tags, mirroring and channel
//!   weights, a chooser table's rows, and the viewport's overlay of the candidates' costs.
//! - **Pose (80d):** a take keyed on the character's joints and effectors with tangents, onion
//!   skins in the viewport, and baking to a clip. Lean on purpose: Blender stays the tool.
//! - **Debugger (80e):** each character's graph state, blend weights, notifies and
//!   motion-matching choices, live or scrubbed back over a run or a replay's trace.

use std::path::{Path, PathBuf};

use ackee_editor_core::Editor;
use ackee_editor_core::animators::{ClipTimeline, load_rig};
use ackee_editor_core::gizmos::GizmoLine;
use ackee_engine::anim::chains::{ChainMap, ChainPair, ChainRetargeter, RootMode};
use ackee_engine::anim::ik::ModelPose;
use ackee_engine::anim::motion_assets::{
    ChooserRow, ChooserTable, ChooserValue, Compare, Condition, DatabaseEntry, MotionDatabaseAsset,
};
use ackee_engine::anim::motion_matching::CHANNELS;
use ackee_engine::anim::{Control, Take, TangentMode};
use ackee_engine::animators::{AnimFrame, AnimationDebugger};
use ackee_engine::asset::animation::{AnimationClip, Skeleton};
use ackee_engine::core::math::Vec3;
use ackee_engine::scene::character::{
    ClipCurveDesc, ClipEvent, CurveKeyDesc, CurveTangent, NotifyStateDesc,
};
use egui::{Color32, Pos2, Rect, RichText, Sense, Stroke, vec2};

use crate::app::UiState;

/// Which view the tab shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum View {
    #[default]
    Clips,
    Retarget,
    Matching,
    Pose,
    Debugger,
}

/// A change to a character file, waiting to be made as an undo step.
type CharacterChange = Box<dyn FnOnce(&mut ackee_engine::scene::character::CharacterAsset)>;

/// What the tab keeps between frames.
#[derive(Debug, Default)]
pub struct AnimationPanel {
    pub view: View,
    // Clips.
    pub character: String,
    pub clip: String,
    pub montage: String,
    pub time: f32,
    pub new_name: String,
    pub curve_value: f32,
    /// Clip names and lengths of the character's model, read when the character changes.
    clips: Vec<(String, f32)>,
    clips_of: String,
    dragging: Option<Drag>,
    // Retarget.
    pub source_model: String,
    pub target_model: String,
    pub chain_map_path: String,
    pub map: ChainMap,
    pub retarget_clip: String,
    pub retarget_time: f32,
    rigs: Option<Rigs>,
    // Matching.
    pub database_path: String,
    pub database: MotionDatabaseAsset,
    pub chooser_path: String,
    pub chooser: ChooserTable,
    /// Whether the viewport draws the selected character's candidates.
    pub show_candidates: bool,
    // Pose.
    pub take_path: String,
    pub take: Take,
    pub take_model: String,
    pub control: String,
    pub value: [f32; 3],
    pub take_time: f32,
    pub onion: usize,
    pub show_onion: bool,
    pub bake_clip: String,
    pub bake_out: String,
    // Debugger.
    pub trace_path: String,
    trace: Option<AnimationDebugger>,
    /// The tick looked at; `None` follows the latest.
    pub tick: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Drag {
    Window(usize, f32),
    Marker(usize, f32),
    Section(usize, f32),
}

#[derive(Debug)]
struct Rigs {
    of: (String, String),
    source: Skeleton,
    target: Skeleton,
    clips: Vec<AnimationClip>,
}

pub fn show(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    let mut panel = std::mem::take(&mut state.animation);
    ui.horizontal(|ui| {
        for (view, name) in [
            (View::Clips, "Clips"),
            (View::Retarget, "Retarget"),
            (View::Matching, "Matching"),
            (View::Pose, "Pose"),
            (View::Debugger, "Debugger"),
        ] {
            ui.selectable_value(&mut panel.view, view, name);
        }
    });
    ui.separator();
    // The dock scrolls the tab.
    match panel.view {
        View::Clips => clips(ui, editor, state, &mut panel),
        View::Retarget => retarget(ui, editor, state, &mut panel),
        View::Matching => matching(ui, editor, state, &mut panel),
        View::Pose => pose(ui, editor, state, &mut panel),
        View::Debugger => debugger(ui, editor, state, &mut panel),
    }
    state.animation = panel;
}

/// The lines the tab adds over the viewport for a selected entity: the candidates' fan and the
/// take's onion skins.
pub fn overlay_lines(
    editor: &Editor,
    state: &UiState,
    entity: ackee_engine::ecs::Entity,
) -> Vec<GizmoLine> {
    let panel = &state.animation;
    let mut lines = Vec::new();
    if panel.show_candidates {
        let frame = match &panel.trace {
            Some(trace) => panel
                .tick
                .and_then(|t| trace.frame(t))
                .or_else(|| trace.latest())
                .cloned(),
            None => editor.animation_frame(panel.tick),
        };
        if let Some(frame) = frame {
            lines.extend(editor.match_candidate_lines(entity, &frame));
        }
    }
    if panel.show_onion && !panel.take.tracks.is_empty() {
        lines.extend(editor.onion_skin_lines(entity, &panel.take, panel.take_time, panel.onion));
    }
    lines
}

fn path_field(ui: &mut egui::Ui, label: &str, value: &mut String) -> bool {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.add(egui::TextEdit::singleline(value).desired_width(260.0))
            .lost_focus()
    })
    .inner
}

fn absolute(editor: &Editor, relative: &str) -> PathBuf {
    editor.asset_root().join(relative)
}

// ----- Clips (80a) -------------------------------------------------------------------

fn clips(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState, panel: &mut AnimationPanel) {
    ui.horizontal(|ui| {
        path_field(ui, "Character", &mut panel.character);
        if ui.button("Use selection").clicked()
            && let Some(entity) = editor.selected().first().copied()
            && let Some(character) = editor.description(entity).and_then(|d| d.character)
        {
            panel.character = character.asset;
        }
    });
    if panel.character.is_empty() {
        ui.label("Name a .character.ron, or select a character and use the selection.");
        return;
    }
    let path = absolute(editor, &panel.character);
    let asset = match ackee_engine::scene::character::CharacterAsset::load(&path) {
        Ok(asset) => asset,
        Err(error) => {
            ui.colored_label(Color32::LIGHT_RED, error.to_string());
            return;
        }
    };
    if panel.clips_of != panel.character {
        panel.clips_of = panel.character.clone();
        panel.clips.clear();
        for model in asset.models() {
            if let Ok((_, list)) = load_rig(&absolute(editor, model)) {
                panel
                    .clips
                    .extend(list.iter().map(|c| (c.name.clone(), c.duration)));
            }
        }
    }
    ui.horizontal(|ui| {
        ui.label("Clip");
        egui::ComboBox::from_id_salt("anim_clip")
            .selected_text(panel.clip.clone())
            .show_ui(ui, |ui| {
                for (name, _) in &panel.clips {
                    ui.selectable_value(&mut panel.clip, name.clone(), name);
                }
            });
        path_field(ui, "Montage", &mut panel.montage);
    });
    let Some(duration) = panel
        .clips
        .iter()
        .find(|(n, _)| *n == panel.clip)
        .map(|(_, d)| d.max(0.01))
    else {
        ui.label("Pick a clip.");
        return;
    };
    let timeline = ClipTimeline::of(&asset, &panel.clip, duration);
    let montage = (!panel.montage.is_empty())
        .then(|| std::fs::read_to_string(absolute(editor, &panel.montage)).ok())
        .flatten()
        .and_then(|text| ackee_engine::anim::Montage::parse(&text, Path::new(&panel.montage)).ok());
    ui.add(egui::Slider::new(&mut panel.time, 0.0..=duration).text("playhead (s)"));
    draw_timeline(ui, editor, state, panel, &path, &timeline, montage.as_ref());

    ui.horizontal(|ui| {
        ui.label("Name");
        ui.text_edit_singleline(&mut panel.new_name);
    });
    let (clip, time, name) = (panel.clip.clone(), panel.time, panel.new_name.clone());
    ui.horizontal_wrapped(|ui| {
        let mut change: Option<(&str, CharacterChange)> = None;
        if ui.button("Add window here").clicked() && !name.is_empty() {
            let (clip, name) = (clip.clone(), name.clone());
            change = Some((
                "Add Notify State",
                Box::new(move |a| {
                    a.notify_states
                        .entry(clip)
                        .or_default()
                        .push(NotifyStateDesc {
                            name,
                            begin: time,
                            end: (time + 0.2).min(duration),
                        });
                }),
            ));
        }
        if ui.button("Add event here").clicked() && !name.is_empty() {
            let (clip, name) = (clip.clone(), name.clone());
            change = Some((
                "Add Event",
                Box::new(move |a| {
                    a.events
                        .entry(clip)
                        .or_default()
                        .push(ClipEvent { time, name })
                }),
            ));
        }
        if ui.button("Add sync marker here").clicked() && !name.is_empty() {
            let (clip, name) = (clip.clone(), name.clone());
            change = Some((
                "Add Sync Marker",
                Box::new(move |a| {
                    a.sync_markers
                        .entry(clip)
                        .or_default()
                        .push(ClipEvent { time, name });
                }),
            ));
        }
        ui.add(egui::DragValue::new(&mut panel.curve_value).speed(0.01));
        let value = panel.curve_value;
        if ui.button("Key curve here").clicked() && !name.is_empty() {
            let (clip, name) = (clip.clone(), name.clone());
            change = Some((
                "Key Curve",
                Box::new(move |a| {
                    let curves = a.curves.entry(clip).or_default();
                    let index = match curves.iter().position(|c| c.name == name) {
                        Some(index) => index,
                        None => {
                            curves.push(ClipCurveDesc {
                                name,
                                keys: Vec::new(),
                            });
                            curves.len() - 1
                        }
                    };
                    let keys = &mut curves[index].keys;
                    keys.retain(|k| (k.time - time).abs() > 1e-4);
                    keys.push(CurveKeyDesc {
                        time,
                        value,
                        mode: CurveTangent::Auto,
                        in_tangent: 0.0,
                        out_tangent: 0.0,
                    });
                    keys.sort_by(|x, y| x.time.total_cmp(&y.time));
                }),
            ));
        }
        if ui.button("Remove named").clicked() && !name.is_empty() {
            let (clip, name) = (clip.clone(), name.clone());
            change = Some((
                "Remove",
                Box::new(move |a| {
                    for list in [a.events.get_mut(&clip), a.sync_markers.get_mut(&clip)]
                        .into_iter()
                        .flatten()
                    {
                        list.retain(|e| e.name != name);
                    }
                    if let Some(list) = a.notify_states.get_mut(&clip) {
                        list.retain(|s| s.name != name);
                    }
                    if let Some(list) = a.curves.get_mut(&clip) {
                        list.retain(|c| c.name != name);
                    }
                }),
            ));
        }
        if let Some((label, change)) = change {
            state.report(editor.edit_character_file(&path, label, None, |a| {
                change(a);
                Ok(())
            }));
        }
    });
    if !panel.montage.is_empty() {
        ui.horizontal(|ui| {
            if ui.button("Add section here").clicked() && !name.is_empty() {
                let montage_path = absolute(editor, &panel.montage);
                let (name, clip) = (name.clone(), clip.clone());
                state.report(
                    editor.edit_montage_file(&montage_path, "Add Section", None, |m| {
                        if m.clip.is_empty() {
                            m.clip = clip;
                        }
                        m.sections.retain(|s| s.name != name);
                        m.sections
                            .push(ackee_engine::anim::MontageSection { name, time });
                        Ok(())
                    }),
                );
            }
            if ui.button("Remove section").clicked() {
                let montage_path = absolute(editor, &panel.montage);
                let name = name.clone();
                state.report(editor.edit_montage_file(
                    &montage_path,
                    "Remove Section",
                    None,
                    |m| {
                        m.sections.retain(|s| s.name != name);
                        Ok(())
                    },
                ));
            }
        });
    }
}

const ROW: f32 = 20.0;

#[allow(clippy::too_many_arguments)]
fn draw_timeline(
    ui: &mut egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    panel: &mut AnimationPanel,
    path: &Path,
    timeline: &ClipTimeline,
    montage: Option<&ackee_engine::anim::Montage>,
) {
    let rows = 4 + timeline.windows.len().max(1);
    let width = ui.available_width().max(200.0);
    let (rect, response) = ui.allocate_exact_size(
        vec2(width, ROW * rows as f32 + 60.0),
        Sense::click_and_drag(),
    );
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 2.0, Color32::from_gray(28));
    let x_of = |t: f32| rect.left() + 90.0 + (rect.width() - 100.0) * (t / timeline.duration);
    let t_of = |x: f32| {
        ((x - rect.left() - 90.0) / (rect.width() - 100.0) * timeline.duration)
            .clamp(0.0, timeline.duration)
    };
    let row_y = |row: usize| rect.top() + 4.0 + ROW * row as f32;
    let label = |row: usize, text: &str| {
        painter.text(
            Pos2::new(rect.left() + 4.0, row_y(row) + ROW / 2.0),
            egui::Align2::LEFT_CENTER,
            text,
            egui::FontId::proportional(11.0),
            Color32::GRAY,
        );
    };
    label(0, "events");
    for (t, name) in &timeline.events {
        let p = Pos2::new(x_of(*t), row_y(0) + ROW / 2.0);
        painter.circle_filled(p, 4.0, Color32::from_rgb(255, 200, 90));
        painter.text(
            p + vec2(6.0, 0.0),
            egui::Align2::LEFT_CENTER,
            name,
            egui::FontId::proportional(10.0),
            Color32::WHITE,
        );
    }
    label(1, "markers");
    let mut hits: Vec<(Rect, Drag)> = Vec::new();
    for (index, (t, name)) in timeline.markers.iter().enumerate() {
        let p = Pos2::new(x_of(*t), row_y(1) + ROW / 2.0);
        painter.add(egui::Shape::convex_polygon(
            vec![p + vec2(0.0, -6.0), p + vec2(5.0, 5.0), p + vec2(-5.0, 5.0)],
            Color32::from_rgb(120, 220, 160),
            Stroke::NONE,
        ));
        painter.text(
            p + vec2(7.0, 0.0),
            egui::Align2::LEFT_CENTER,
            name,
            egui::FontId::proportional(10.0),
            Color32::WHITE,
        );
        hits.push((
            Rect::from_center_size(p, vec2(12.0, ROW)),
            Drag::Marker(index, *t),
        ));
    }
    label(2, "sections");
    if let Some(montage) = montage {
        for (index, section) in montage.sections.iter().enumerate() {
            let x = x_of(section.time);
            painter.line_segment(
                [Pos2::new(x, row_y(2)), Pos2::new(x, row_y(2) + ROW)],
                Stroke::new(2.0, Color32::from_rgb(200, 140, 255)),
            );
            painter.text(
                Pos2::new(x + 3.0, row_y(2) + ROW / 2.0),
                egui::Align2::LEFT_CENTER,
                &section.name,
                egui::FontId::proportional(10.0),
                Color32::WHITE,
            );
            hits.push((
                Rect::from_center_size(Pos2::new(x, row_y(2) + ROW / 2.0), vec2(10.0, ROW)),
                Drag::Section(index, section.time),
            ));
        }
    }
    label(3, "windows");
    for (index, (begin, end, name)) in timeline.windows.iter().enumerate() {
        let row = 3 + index;
        let bar = Rect::from_min_max(
            Pos2::new(x_of(*begin), row_y(row) + 3.0),
            Pos2::new(x_of(*end), row_y(row) + ROW - 3.0),
        );
        painter.rect_filled(bar, 3.0, Color32::from_rgb(90, 140, 230));
        painter.text(
            bar.left_center() + vec2(4.0, 0.0),
            egui::Align2::LEFT_CENTER,
            name,
            egui::FontId::proportional(10.0),
            Color32::WHITE,
        );
        hits.push((bar, Drag::Window(index, *begin)));
    }
    // The curves, each normalized into the strip below the rows.
    let strip = Rect::from_min_max(
        Pos2::new(rect.left() + 90.0, row_y(rows) + 4.0),
        Pos2::new(rect.right() - 10.0, rect.bottom() - 4.0),
    );
    for (index, (name, keys)) in timeline.curves.iter().enumerate() {
        let (low, high) = keys
            .iter()
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(l, h), k| {
                (l.min(k.1), h.max(k.1))
            });
        let span = (high - low).max(1e-3);
        let points: Vec<Pos2> = keys
            .iter()
            .map(|(t, v)| Pos2::new(x_of(*t), strip.bottom() - (v - low) / span * strip.height()))
            .collect();
        let colour = Color32::from_rgb(230, 120 + (index as u8 % 4) * 30, 120);
        painter.add(egui::Shape::line(points.clone(), Stroke::new(1.5, colour)));
        for p in points {
            painter.circle_filled(p, 2.5, colour);
        }
        painter.text(
            Pos2::new(rect.left() + 4.0, strip.top() + 10.0 * index as f32),
            egui::Align2::LEFT_TOP,
            name,
            egui::FontId::proportional(10.0),
            colour,
        );
    }
    // The playhead.
    let x = x_of(panel.time);
    painter.line_segment(
        [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
        Stroke::new(1.5, Color32::from_rgb(255, 90, 90)),
    );

    // Dragging what is under the pointer, one undo step a drag.
    if response.drag_started()
        && let Some(pointer) = response.interact_pointer_pos()
    {
        panel.dragging = hits
            .iter()
            .find(|(r, _)| r.contains(pointer))
            .map(|(_, d)| *d);
        if panel.dragging.is_none() {
            panel.time = t_of(pointer.x);
        }
    }
    if response.clicked()
        && let Some(pointer) = response.interact_pointer_pos()
    {
        panel.time = t_of(pointer.x);
    }
    if let (Some(drag), Some(pointer)) = (panel.dragging, response.interact_pointer_pos())
        && response.dragged()
    {
        let to = t_of(pointer.x);
        let clip = panel.clip.clone();
        let key = Some(format!("anim-drag-{drag:?}"));
        match drag {
            Drag::Window(index, _) => {
                state.report(
                    editor.edit_character_file(path, "Move Notify State", key, |a| {
                        if let Some(s) = a
                            .notify_states
                            .get_mut(&clip)
                            .and_then(|l| l.get_mut(index))
                        {
                            let length = s.end - s.begin;
                            s.begin = to.min(timeline.duration - length).max(0.0);
                            s.end = s.begin + length;
                        }
                        Ok(())
                    }),
                );
            }
            Drag::Marker(index, _) => {
                state.report(
                    editor.edit_character_file(path, "Move Sync Marker", key, |a| {
                        if let Some(m) =
                            a.sync_markers.get_mut(&clip).and_then(|l| l.get_mut(index))
                        {
                            m.time = to;
                        }
                        Ok(())
                    }),
                );
            }
            Drag::Section(index, _) => {
                let montage_path = absolute(editor, &panel.montage);
                state.report(
                    editor.edit_montage_file(&montage_path, "Move Section", key, |m| {
                        if let Some(s) = m.sections.get_mut(index) {
                            s.time = to;
                        }
                        Ok(())
                    }),
                );
            }
        }
    }
    if response.drag_stopped() {
        panel.dragging = None;
    }
}

// ----- Retarget (80b) ----------------------------------------------------------------

fn retarget(
    ui: &mut egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    panel: &mut AnimationPanel,
) {
    path_field(ui, "Source model", &mut panel.source_model);
    path_field(ui, "Target model", &mut panel.target_model);
    let loaded = path_field(ui, "Chain map", &mut panel.chain_map_path);
    let key = (panel.source_model.clone(), panel.target_model.clone());
    if panel.rigs.as_ref().is_none_or(|r| r.of != key) && !key.0.is_empty() && !key.1.is_empty() {
        panel.rigs = match (
            load_rig(&absolute(editor, &key.0)),
            load_rig(&absolute(editor, &key.1)),
        ) {
            (Ok((source, clips)), Ok((target, _))) => Some(Rigs {
                of: key,
                source,
                target,
                clips,
            }),
            (Err(e), _) | (_, Err(e)) => {
                ui.colored_label(Color32::LIGHT_RED, e);
                None
            }
        };
    }
    if loaded
        && let Ok(text) = std::fs::read_to_string(absolute(editor, &panel.chain_map_path))
        && let Some(map) = state.report(ChainMap::parse(&text, Path::new(&panel.chain_map_path)))
    {
        panel.map = map;
    }
    let Some(rigs) = &panel.rigs else {
        ui.label("Name two models with skeletons (.glb or .gltf) under the asset directory.");
        return;
    };
    ui.horizontal(|ui| {
        if ui.button("Propose from their shapes").clicked() {
            panel.map = ChainMap::detect(&rigs.source, &rigs.target);
        }
        if ui.button("Add chain").clicked() {
            panel.map.chains.push(ChainPair {
                name: format!("chain {}", panel.map.chains.len() + 1),
                source: (String::new(), String::new()),
                target: (String::new(), String::new()),
                ik: false,
            });
        }
        if ui.button("Save").clicked() && !panel.chain_map_path.is_empty() {
            let path = absolute(editor, &panel.chain_map_path);
            let text = panel.map.to_ron();
            state.report(editor.write_text_asset(&path, text, "Save Chain Map", None));
        }
        egui::ComboBox::from_id_salt("root_mode")
            .selected_text(format!("root: {:?}", panel.map.root))
            .show_ui(ui, |ui| {
                for mode in [RootMode::Scaled, RootMode::Absolute, RootMode::Locked] {
                    ui.selectable_value(&mut panel.map.root, mode, format!("{mode:?}"));
                }
            });
    });
    let names = |s: &Skeleton| s.joints.iter().map(|j| j.name.clone()).collect::<Vec<_>>();
    let (source_names, target_names) = (names(&rigs.source), names(&rigs.target));
    let joint_combo = |ui: &mut egui::Ui, id: String, value: &mut String, names: &[String]| {
        egui::ComboBox::from_id_salt(id)
            .width(110.0)
            .selected_text(value.clone())
            .show_ui(ui, |ui| {
                for name in names {
                    ui.selectable_value(value, name.clone(), name);
                }
            });
    };
    ui.horizontal(|ui| {
        ui.label("Roots");
        joint_combo(
            ui,
            "root_s".into(),
            &mut panel.map.source_root,
            &source_names,
        );
        joint_combo(
            ui,
            "root_t".into(),
            &mut panel.map.target_root,
            &target_names,
        );
    });
    let mut remove = None;
    egui::Grid::new("chains").striped(true).show(ui, |ui| {
        for head in [
            "Chain",
            "Source start",
            "Source end",
            "Target start",
            "Target end",
            "IK",
            "",
        ] {
            ui.label(RichText::new(head).strong());
        }
        ui.end_row();
        for (index, chain) in panel.map.chains.iter_mut().enumerate() {
            ui.add(egui::TextEdit::singleline(&mut chain.name).desired_width(80.0));
            joint_combo(ui, format!("s0{index}"), &mut chain.source.0, &source_names);
            joint_combo(ui, format!("s1{index}"), &mut chain.source.1, &source_names);
            joint_combo(ui, format!("t0{index}"), &mut chain.target.0, &target_names);
            joint_combo(ui, format!("t1{index}"), &mut chain.target.1, &target_names);
            ui.checkbox(&mut chain.ik, "");
            if ui.small_button("x").clicked() {
                remove = Some(index);
            }
            ui.end_row();
        }
    });
    if let Some(index) = remove {
        panel.map.chains.remove(index);
    }
    for problem in panel.map.problems(&rigs.source, &rigs.target) {
        ui.colored_label(Color32::YELLOW, problem);
    }
    ui.horizontal(|ui| {
        egui::ComboBox::from_id_salt("retarget_clip")
            .selected_text(panel.retarget_clip.clone())
            .show_ui(ui, |ui| {
                for clip in &rigs.clips {
                    ui.selectable_value(&mut panel.retarget_clip, clip.name.clone(), &clip.name);
                }
            });
        let length = rigs
            .clips
            .iter()
            .find(|c| c.name == panel.retarget_clip)
            .map_or(1.0, |c| c.duration.max(0.01));
        ui.add(egui::Slider::new(&mut panel.retarget_time, 0.0..=length).text("s"));
    });
    // Source and target side by side, seen from the side.
    let mut source_pose = rigs.source.rest_pose();
    if let Some(clip) = rigs.clips.iter().find(|c| c.name == panel.retarget_clip) {
        clip.sample(panel.retarget_time, &mut source_pose);
    }
    let target_pose = ChainRetargeter::new(&rigs.source, &rigs.target, &panel.map)
        .map(|r| r.retarget_pose(&source_pose))
        .unwrap_or_else(|_| rigs.target.rest_pose());
    let width = ui.available_width().max(200.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, 260.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 2.0, Color32::from_gray(24));
    let halves = [
        Rect::from_min_max(rect.min, Pos2::new(rect.center().x, rect.bottom())),
        Rect::from_min_max(Pos2::new(rect.center().x, rect.top()), rect.max),
    ];
    for (half, (skeleton, pose, title)) in halves.into_iter().zip([
        (&rigs.source, &source_pose, "source"),
        (&rigs.target, &target_pose, "target"),
    ]) {
        draw_side_view(
            &painter,
            half,
            skeleton,
            &ModelPose::new(skeleton, pose).positions,
            title,
        );
    }
}

/// A skeleton seen from its side (z across, y up), fitted to `rect`.
fn draw_side_view(
    painter: &egui::Painter,
    rect: Rect,
    skeleton: &Skeleton,
    positions: &[Vec3],
    title: &str,
) {
    let (mut low, mut high) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
    for p in positions {
        low = low.min(*p);
        high = high.max(*p);
    }
    let size = (high - low).max(Vec3::splat(0.1));
    let scale = ((rect.width() - 20.0) / size.z).min((rect.height() - 30.0) / size.y);
    let to_screen = |p: Vec3| {
        Pos2::new(
            rect.center().x + (p.z - (low.z + high.z) / 2.0) * scale,
            rect.bottom() - 10.0 - (p.y - low.y) * scale,
        )
    };
    for (joint, j) in skeleton.joints.iter().enumerate() {
        if let Some(parent) = j.parent {
            painter.line_segment(
                [to_screen(positions[parent]), to_screen(positions[joint])],
                Stroke::new(1.5, Color32::from_rgb(150, 200, 255)),
            );
        }
    }
    painter.text(
        rect.left_top() + vec2(6.0, 4.0),
        egui::Align2::LEFT_TOP,
        title,
        egui::FontId::proportional(11.0),
        Color32::GRAY,
    );
}

// ----- Matching (80c) ----------------------------------------------------------------

fn matching(
    ui: &mut egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    panel: &mut AnimationPanel,
) {
    ui.checkbox(
        &mut panel.show_candidates,
        "Show the selected character's candidates in the viewport",
    );
    if path_field(ui, "Database", &mut panel.database_path)
        && let Ok(text) = std::fs::read_to_string(absolute(editor, &panel.database_path))
        && let Some(db) = state.report(MotionDatabaseAsset::parse(
            &text,
            Path::new(&panel.database_path),
        ))
    {
        panel.database = db;
    }
    let mut remove = None;
    egui::Grid::new("db_clips").striped(true).show(ui, |ui| {
        for head in ["Clip", "Loops", "Tags", "Mirror", ""] {
            ui.label(RichText::new(head).strong());
        }
        ui.end_row();
        for (index, entry) in panel.database.clips.iter_mut().enumerate() {
            ui.add(egui::TextEdit::singleline(&mut entry.clip).desired_width(120.0));
            ui.checkbox(&mut entry.looping, "");
            let mut tags = entry.tags.join(", ");
            if ui
                .add(egui::TextEdit::singleline(&mut tags).desired_width(140.0))
                .changed()
            {
                entry.tags = tags
                    .split(',')
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .map(str::to_owned)
                    .collect();
            }
            ui.checkbox(&mut entry.mirror, "");
            if ui.small_button("x").clicked() {
                remove = Some(index);
            }
            ui.end_row();
        }
    });
    if let Some(index) = remove {
        panel.database.clips.remove(index);
    }
    ui.horizontal(|ui| {
        if ui.button("Add clip").clicked() {
            panel.database.clips.push(DatabaseEntry::new(""));
        }
        ui.add(
            egui::DragValue::new(&mut panel.database.rate)
                .range(1.0..=120.0)
                .suffix(" fps"),
        );
    });
    ui.label(RichText::new("Channel weights").strong());
    for (name, weight) in CHANNELS.iter().zip(panel.database.weights.as_mut_array()) {
        ui.add(egui::Slider::new(weight, 0.0..=4.0).text(name.replace('_', " ")));
    }
    for problem in panel.database.problems() {
        ui.colored_label(Color32::YELLOW, problem);
    }
    if ui.button("Save database").clicked() && !panel.database_path.is_empty() {
        let path = absolute(editor, &panel.database_path);
        let text = panel.database.to_ron();
        state.report(editor.write_text_asset(&path, text, "Save Motion Database", None));
    }
    ui.separator();
    if path_field(ui, "Chooser", &mut panel.chooser_path)
        && let Ok(text) = std::fs::read_to_string(absolute(editor, &panel.chooser_path))
        && let Some(table) =
            state.report(ChooserTable::parse(&text, Path::new(&panel.chooser_path)))
    {
        panel.chooser = table;
    }
    let mut remove = None;
    for (index, row) in panel.chooser.rows.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            ui.label(format!("{}.", index + 1));
            let mut when = conditions_text(&row.when);
            if ui
                .add(
                    egui::TextEdit::singleline(&mut when)
                        .hint_text("speed > 3.5, armed == true")
                        .desired_width(220.0),
                )
                .changed()
                && let Some(parsed) = parse_conditions(&when)
            {
                row.when = parsed;
            }
            ui.label("then");
            ui.add(egui::TextEdit::singleline(&mut row.database).desired_width(150.0));
            let mut tags = row.tags.join(", ");
            if ui
                .add(
                    egui::TextEdit::singleline(&mut tags)
                        .hint_text("tags")
                        .desired_width(90.0),
                )
                .changed()
            {
                row.tags = tags
                    .split(',')
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .map(str::to_owned)
                    .collect();
            }
            if ui.small_button("x").clicked() {
                remove = Some(index);
            }
        });
    }
    if let Some(index) = remove {
        panel.chooser.rows.remove(index);
    }
    ui.horizontal(|ui| {
        if ui.button("Add row").clicked() {
            panel.chooser.rows.push(ChooserRow {
                when: Vec::new(),
                database: String::new(),
                tags: Vec::new(),
            });
        }
        let mut fallback = panel.chooser.fallback.clone().unwrap_or_default();
        ui.label("otherwise");
        if ui.text_edit_singleline(&mut fallback).changed() {
            panel.chooser.fallback = (!fallback.is_empty()).then_some(fallback);
        }
        if ui.button("Save chooser").clicked() && !panel.chooser_path.is_empty() {
            let path = absolute(editor, &panel.chooser_path);
            let text = panel.chooser.to_ron();
            state.report(editor.write_text_asset(&path, text, "Save Chooser Table", None));
        }
    });
}

/// A chooser row's conditions as the panel writes them: `speed > 3.5, armed == true`.
pub fn conditions_text(conditions: &[Condition]) -> String {
    conditions
        .iter()
        .map(|c| {
            let value = match &c.value {
                ChooserValue::Bool(v) => v.to_string(),
                ChooserValue::Number(v) => v.to_string(),
                ChooserValue::Text(v) => format!("\"{v}\""),
            };
            format!("{} {} {value}", c.parameter, c.compare.symbol())
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// [`conditions_text`] read back; `None` while what is typed is not conditions yet.
pub fn parse_conditions(text: &str) -> Option<Vec<Condition>> {
    let mut out = Vec::new();
    for part in text.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let (compare, at, len) = ["<=", ">=", "==", "!=", "<", ">"]
            .iter()
            .find_map(|op| part.find(op).map(|at| (*op, at, op.len())))?;
        let compare = Compare::ALL.into_iter().find(|c| c.symbol() == compare)?;
        let parameter = part[..at].trim().to_owned();
        let value = part[at + len..].trim();
        let value = match value {
            "true" => ChooserValue::Bool(true),
            "false" => ChooserValue::Bool(false),
            v if v.starts_with('"') && v.ends_with('"') && v.len() >= 2 => {
                ChooserValue::Text(v[1..v.len() - 1].to_owned())
            }
            v => ChooserValue::Number(v.parse().ok()?),
        };
        if parameter.is_empty() {
            return None;
        }
        out.push(Condition {
            parameter,
            compare,
            value,
        });
    }
    Some(out)
}

// ----- Pose (80d) --------------------------------------------------------------------

fn pose(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState, panel: &mut AnimationPanel) {
    if path_field(ui, "Take", &mut panel.take_path)
        && let Ok(text) = std::fs::read_to_string(absolute(editor, &panel.take_path))
        && let Some(take) = state.report(Take::parse(&text, Path::new(&panel.take_path)))
    {
        panel.take = take;
    }
    path_field(ui, "Model", &mut panel.take_model);
    let joints: Vec<String> = load_rig(&absolute(editor, &panel.take_model))
        .map(|(s, _)| s.joints.iter().map(|j| j.name.clone()).collect())
        .unwrap_or_default();
    ui.horizontal(|ui| {
        ui.add(
            egui::DragValue::new(&mut panel.take.length)
                .range(0.05..=60.0)
                .suffix(" s"),
        );
        ui.add(
            egui::DragValue::new(&mut panel.take.rate)
                .range(1.0..=120.0)
                .suffix(" fps"),
        );
        ui.add(egui::Slider::new(&mut panel.take_time, 0.0..=panel.take.length).text("time"));
    });
    ui.horizontal(|ui| {
        ui.label("Control");
        egui::ComboBox::from_id_salt("pose_control")
            .selected_text(panel.control.clone())
            .show_ui(ui, |ui| {
                for effector in [
                    "hips",
                    "head",
                    "left_hand",
                    "right_hand",
                    "left_foot",
                    "right_foot",
                ] {
                    ui.selectable_value(
                        &mut panel.control,
                        format!("effector:{effector}"),
                        format!("{effector} (effector)"),
                    );
                }
                for joint in &joints {
                    ui.selectable_value(&mut panel.control, format!("joint:{joint}"), joint);
                }
            });
    });
    let control = match panel.control.split_once(':') {
        Some(("effector", name)) => Some(Control::Effector(name.to_owned())),
        Some(("joint", name)) => Some(Control::Joint(name.to_owned())),
        _ => None,
    };
    ui.horizontal(|ui| {
        for (axis, value) in ["x", "y", "z"].iter().zip(panel.value.iter_mut()) {
            ui.label(*axis);
            ui.add(egui::DragValue::new(value).speed(0.01));
        }
        if let Some(control) = &control {
            if ui.button("Set key").clicked() {
                panel
                    .take
                    .set_key(control, panel.take_time, Vec3::from_array(panel.value));
            }
            if ui.button("Remove key").clicked() {
                panel.take.remove_key(control, panel.take_time);
            }
            if ui.button("Read value").clicked()
                && let Some(track) = panel.take.track(control)
            {
                panel.value = track.value(panel.take_time).to_array();
            }
        }
    });
    // The keys of the control picked, with their tangents.
    if let Some(control) = &control
        && panel.take.track(control).is_some()
    {
        let track = panel.take.track_mut(control);
        for (axis, curve) in ["x", "y", "z"].iter().zip(track.curves_mut()) {
            ui.horizontal_wrapped(|ui| {
                ui.label(*axis);
                for key in &mut curve.keys {
                    ui.label(format!("{:.2}s = {:.3}", key.time, key.value));
                    egui::ComboBox::from_id_salt(format!("tan{axis}{}", key.time))
                        .selected_text(format!("{:?}", key.mode))
                        .show_ui(ui, |ui| {
                            for mode in [
                                TangentMode::Auto,
                                TangentMode::Flat,
                                TangentMode::Linear,
                                TangentMode::Step,
                                TangentMode::Free,
                            ] {
                                ui.selectable_value(&mut key.mode, mode, format!("{mode:?}"));
                            }
                        });
                    if key.mode == TangentMode::Free {
                        ui.add(
                            egui::DragValue::new(&mut key.in_tangent)
                                .speed(0.05)
                                .prefix("in "),
                        );
                        ui.add(
                            egui::DragValue::new(&mut key.out_tangent)
                                .speed(0.05)
                                .prefix("out "),
                        );
                    }
                }
            });
        }
    }
    ui.horizontal(|ui| {
        ui.checkbox(&mut panel.show_onion, "Onion skins");
        ui.add(
            egui::DragValue::new(&mut panel.onion)
                .range(0..=8)
                .suffix(" frames"),
        );
    });
    ui.label(format!("Keys at: {:?}", panel.take.key_times()));
    ui.horizontal(|ui| {
        if ui.button("Save take").clicked() && !panel.take_path.is_empty() {
            let path = absolute(editor, &panel.take_path);
            let text = panel.take.to_ron();
            state.report(editor.write_text_asset(&path, text, "Save Take", None));
        }
        ui.label("Bake as");
        ui.add(
            egui::TextEdit::singleline(&mut panel.bake_clip)
                .hint_text("clip")
                .desired_width(90.0),
        );
        ui.add(
            egui::TextEdit::singleline(&mut panel.bake_out)
                .hint_text("animations/wave.glb")
                .desired_width(150.0),
        );
        if ui.button("Bake").clicked() && !panel.bake_clip.is_empty() && !panel.bake_out.is_empty()
        {
            let (take, model, out) = (
                absolute(editor, &panel.take_path),
                absolute(editor, &panel.take_model),
                absolute(editor, &panel.bake_out),
            );
            if let Some(keys) =
                state.report(editor.bake_take(&take, &model, &panel.bake_clip, &out))
            {
                state.notify(format!(
                    "baked {} ({keys} keys) into {}",
                    panel.bake_clip, panel.bake_out
                ));
            }
        }
    });
}

// ----- Debugger (80e) ----------------------------------------------------------------

fn debugger(
    ui: &mut egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    panel: &mut AnimationPanel,
) {
    ui.horizontal(|ui| {
        let mut recording = editor.animation_recording();
        if ui
            .checkbox(&mut recording, "Record the world's graphs")
            .changed()
        {
            editor.set_animation_recording(recording);
            panel.trace = None;
        }
        if path_field(ui, "or a trace", &mut panel.trace_path) {
            panel.trace =
                state.report(editor.load_animation_trace(&absolute(editor, &panel.trace_path)));
        }
    });
    let range = match &panel.trace {
        Some(trace) => trace.range(),
        None => editor.animation_timeline_range(),
    };
    let Some((first, last)) = range else {
        ui.label(
            "Nothing recorded yet: play the scene with recording on, or open a trace written \
             by `ackee run --simulate --replay <replay> --anim-trace <file>`.",
        );
        return;
    };
    ui.horizontal(|ui| {
        let mut live = panel.tick.is_none();
        if ui.checkbox(&mut live, "Latest").changed() {
            panel.tick = if live { None } else { Some(last) };
        }
        if let Some(tick) = &mut panel.tick {
            ui.add(egui::Slider::new(tick, first..=last).text("tick"));
        }
    });
    let frame: Option<AnimFrame> = match &panel.trace {
        Some(trace) => panel
            .tick
            .and_then(|t| trace.frame(t))
            .or_else(|| trace.latest())
            .cloned(),
        None => editor.animation_frame(panel.tick),
    };
    let Some(frame) = frame else {
        return;
    };
    ui.label(RichText::new(format!("Tick {}", frame.tick)).strong());
    for character in &frame.characters {
        egui::CollapsingHeader::new(format!("{} ({})", character.name, character.graph))
            .default_open(true)
            .show(ui, |ui| {
                for machine in &character.machines {
                    let weights: Vec<String> = machine
                        .weights
                        .iter()
                        .map(|(s, w)| format!("{s} {:.0}%", w * 100.0))
                        .collect();
                    ui.label(format!(
                        "{}: {} for {:.2} s  [{}]",
                        machine.machine,
                        machine.state,
                        machine.time_in_state,
                        weights.join(", ")
                    ));
                }
                for clip in &character.clips {
                    ui.horizontal(|ui| {
                        let (rect, _) = ui.allocate_exact_size(vec2(80.0, 10.0), Sense::hover());
                        ui.painter().rect_filled(rect, 1.0, Color32::from_gray(50));
                        let mut fill = rect;
                        fill.set_width(rect.width() * clip.weight.clamp(0.0, 1.0));
                        ui.painter()
                            .rect_filled(fill, 1.0, Color32::from_rgb(90, 160, 230));
                        ui.label(format!(
                            "{} at {:.2} s ({}, {:.0}%)",
                            clip.clip,
                            clip.time,
                            clip.owner,
                            clip.weight * 100.0
                        ));
                    });
                }
                for matched in &character.matches {
                    ui.label(format!(
                        "motion match {}: {} at {:.2} s{}{}",
                        matched.node,
                        matched.clip,
                        matched.time,
                        if matched.searched { ", searched" } else { "" },
                        if matched.switched { ", switched" } else { "" }
                    ));
                    if !matched.candidates.is_empty() {
                        egui::Grid::new(format!("cand{}{}", character.entity, matched.node))
                            .striped(true)
                            .show(ui, |ui| {
                                ui.label("candidate");
                                ui.label("cost");
                                for name in CHANNELS {
                                    ui.label(name.replace('_', " "));
                                }
                                ui.end_row();
                                for c in &matched.candidates {
                                    ui.label(format!("{} {:.2}s", c.clip, c.time));
                                    ui.label(format!("{:.3}", c.cost));
                                    for v in c.channels {
                                        ui.label(format!("{v:.3}"));
                                    }
                                    ui.end_row();
                                }
                            });
                    }
                }
                if !character.events.is_empty() {
                    ui.label(format!("fired: {}", character.events.join(", ")));
                }
                if !character.curves.is_empty() {
                    let curves: Vec<String> = character
                        .curves
                        .iter()
                        .map(|(k, v)| format!("{k} {v:.3}"))
                        .collect();
                    ui.label(format!("curves: {}", curves.join(", ")));
                }
                let parameters: Vec<String> = character
                    .parameters
                    .iter()
                    .map(|(k, v)| format!("{k} = {v}"))
                    .collect();
                ui.label(RichText::new(parameters.join("  ")).weak());
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chooser_conditions_round_trip_through_their_text() {
        let text = "speed > 3.5, armed == true, stance == \"Crouch\", ammo <= 0";
        let parsed = parse_conditions(text).unwrap();
        assert_eq!(parsed.len(), 4);
        assert_eq!(parsed[0].compare, Compare::Greater);
        assert_eq!(parsed[3].compare, Compare::LessOrEqual);
        assert_eq!(parse_conditions(&conditions_text(&parsed)).unwrap(), parsed);
        assert!(parse_conditions("speed >").is_none());
    }
}
