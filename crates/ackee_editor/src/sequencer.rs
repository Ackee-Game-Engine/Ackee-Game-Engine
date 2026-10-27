//! The Sequencer tab (Phase 42c, the cinematics editor since Phase 81a): a `*.sequence.ron`
//! file's tracks on a timeline. Drag the playhead to scrub the scene view (nothing is saved),
//! drag keys to move them, pick a key to set its ease -- by the Phase 41 curve widget for a
//! curve -- and key the selected entity's field from what the scene shows.
//!
//! Phase 81a adds what a cutscene is cut from: curve tracks, edited with Phase 80d's curves
//! and tangents in the shared curve editor; shots and camera cuts; sub-sequences; fades; and
//! takes posing characters -- each a block on the timeline that is dragged in time and picked
//! to edit. Phase 81e puts the captions (59e's track) on the timeline the same way: a block
//! each for as long as it shows, with who speaks and the line. Every change is an undo step of
//! the file.

use std::path::{Path, PathBuf};

use ackee_editor_core::Editor;
use ackee_editor_core::sequencer::{
    Moment, SequenceScrub, add_caption, add_fade, add_shot, add_subsequence, add_take, camera_at,
    moment_span, move_key, move_moment, remove_moment,
};
use ackee_engine::scene::format::{
    CaptionKey, CurveDesc, Ease, FadeKey, PropertyTrack, SequenceDesc, ShotDesc, SubSequenceKey,
    TakeKey,
};
use egui::{Color32, Pos2, Rect, RichText, Sense, Stroke, vec2};

use crate::app::UiState;
use crate::icons::Icon;
use crate::theme;
use crate::widgets::{self, ButtonKind};

const ROW: f32 = 22.0;
const LABEL: f32 = 190.0;

/// What is picked on the timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Picked {
    /// A property track's key: track and key.
    Key(usize, usize),
    /// A curve track, and the key of its curve picked in the curve editor.
    Curve(usize, Option<usize>),
    /// A shot, cut, sub-sequence, fade, take or caption.
    Moment(Moment),
}

/// The sequence open in the tab.
#[derive(Debug, Default)]
pub struct SequencePanel {
    pub path: Option<PathBuf>,
    /// What the file holds, read again whenever the history moves.
    pub desc: SequenceDesc,
    history: Option<u64>,
    pub scrub: SequenceScrub,
    /// The playhead, seconds.
    pub time: f32,
    pub playing: bool,
    /// What is picked.
    pub picked: Option<Picked>,
    /// A key or a moment being dragged, and where it is now.
    dragging: Option<(Picked, f32)>,
    /// The track being added: component, field and channel (empty for the whole field).
    pub new_component: String,
    pub new_field: String,
    pub new_channel: String,
    /// The caption being added: speaker (none when empty), line or string key, seconds.
    pub new_caption: (String, String, f32),
    /// The file a sub-sequence or a take being added names.
    pub new_file: String,
}

impl SequencePanel {
    pub fn open(&mut self, editor: &mut Editor, path: &Path) -> Result<(), String> {
        let desc = editor.load_sequence_file(path)?;
        self.close(editor);
        *self = Self {
            path: Some(path.to_path_buf()),
            desc,
            history: Some(editor.history().state_id()),
            new_component: "Transform".into(),
            new_field: "translation".into(),
            new_caption: (String::new(), String::new(), 2.0),
            ..Default::default()
        };
        Ok(())
    }

    /// Ends any scrub, putting the scene back.
    pub fn close(&mut self, editor: &mut Editor) {
        if self.scrub.is_active() {
            editor.end_scrub(&mut self.scrub);
        }
        self.playing = false;
    }

    fn reload(&mut self, editor: &Editor) {
        let id = editor.history().state_id();
        if self.history == Some(id) {
            return;
        }
        self.history = Some(id);
        if let Some(path) = &self.path
            && let Ok(desc) = editor.load_sequence_file(path)
        {
            self.desc = desc;
        }
    }

    fn edit(
        &mut self,
        editor: &mut Editor,
        state: &mut UiState,
        label: &str,
        change: impl FnOnce(&mut SequenceDesc) -> Result<(), String>,
    ) {
        self.edit_merging(editor, state, label, None, change);
    }

    fn edit_merging(
        &mut self,
        editor: &mut Editor,
        state: &mut UiState,
        label: &str,
        merge: Option<String>,
        change: impl FnOnce(&mut SequenceDesc) -> Result<(), String>,
    ) {
        let Some(path) = self.path.clone() else {
            return;
        };
        if let Some(desc) = state.report(editor.edit_sequence_merging(&path, label, merge, change))
        {
            self.desc = desc;
            self.history = Some(editor.history().state_id());
        }
    }
}

pub fn show(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    let mut panel = std::mem::take(&mut state.sequencer);
    body(ui, editor, state, &mut panel);
    state.sequencer = panel;
}

/// A row of the timeline that holds moments, and what draws there.
struct Lane {
    name: &'static str,
    color: Color32,
    /// Each entry's moment (where it can be picked), start, length and label.
    items: Vec<(Option<Moment>, f32, f32, String)>,
}

fn lanes(desc: &SequenceDesc) -> Vec<Lane> {
    let file = |p: &str| {
        Path::new(p)
            .file_name()
            .map_or_else(|| p.to_owned(), |n| n.to_string_lossy().into_owned())
    };
    vec![
        Lane {
            name: "Shots",
            color: theme::BLUE,
            items: desc
                .shots
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    (
                        Some(Moment::Shot(i)),
                        s.start,
                        (s.end - s.start).max(0.0),
                        format!("{} ({})", s.name, s.camera),
                    )
                })
                .collect(),
        },
        Lane {
            name: "Camera cuts",
            color: theme::gizmo::CAMERA,
            items: desc
                .camera
                .iter()
                .enumerate()
                .map(|(i, c)| (Some(Moment::Cut(i)), c.time, c.blend, c.camera.clone()))
                .collect(),
        },
        Lane {
            name: "Sub-sequences",
            color: theme::GRAPH,
            items: desc
                .subsequences
                .iter()
                .enumerate()
                .map(|(i, k)| {
                    (
                        Some(Moment::SubSequence(i)),
                        k.time,
                        k.length,
                        file(&k.sequence),
                    )
                })
                .collect(),
        },
        Lane {
            name: "Fades",
            color: theme::TEXT_SECONDARY,
            items: desc
                .fades
                .iter()
                .enumerate()
                .map(|(i, f)| {
                    (
                        Some(Moment::Fade(i)),
                        f.time,
                        f.seconds,
                        format!("to {:.2}", f.to),
                    )
                })
                .collect(),
        },
        Lane {
            name: "Takes",
            color: theme::gizmo::JOINT,
            items: desc
                .takes
                .iter()
                .enumerate()
                .map(|(i, k)| {
                    (
                        Some(Moment::Take(i)),
                        k.time,
                        k.length,
                        format!("{} {}", k.target, file(&k.take)),
                    )
                })
                .collect(),
        },
        Lane {
            name: "Captions",
            color: theme::ACCENT,
            items: desc
                .captions
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    let line = match &c.speaker {
                        Some(speaker) => format!("{speaker}: {}", c.text),
                        None => c.text.clone(),
                    };
                    (Some(Moment::Caption(i)), c.time, c.seconds, line)
                })
                .collect(),
        },
        Lane {
            name: "Animation",
            color: theme::TEXT_SECONDARY,
            items: desc
                .animation
                .iter()
                .map(|k| (None, k.time, 0.0, k.clip.clone()))
                .collect(),
        },
        Lane {
            name: "Audio",
            color: theme::TEXT_SECONDARY,
            items: desc
                .audio
                .iter()
                .map(|k| (None, k.time, 0.0, file(&k.sound)))
                .collect(),
        },
        Lane {
            name: "Particles",
            color: theme::TEXT_SECONDARY,
            items: desc
                .particles
                .iter()
                .map(|k| (None, k.time, 0.0, k.target.clone()))
                .collect(),
        },
        Lane {
            name: "Events",
            color: theme::TEXT_SECONDARY,
            items: desc
                .events
                .iter()
                .map(|k| (None, k.time, 0.0, k.function.clone()))
                .collect(),
        },
    ]
}

fn body(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState, panel: &mut SequencePanel) {
    let Some(path) = panel.path.clone() else {
        widgets::empty_state(
            ui,
            Icon::Play,
            "No sequence open",
            "Double-click a .sequence.ron file in the Content panel, or right-click a folder \
             there for New Sequence.",
        );
        return;
    };
    panel.reload(editor);
    let name = path
        .strip_prefix(editor.asset_root())
        .unwrap_or(&path)
        .to_string_lossy()
        .replace('\\', "/");
    let duration = panel.desc.duration().max(1.0);

    // Playing moves the playhead and scrubs as it goes; it saves nothing.
    if panel.playing {
        panel.time += ui.input(|i| i.stable_dt).min(0.1);
        if panel.time >= duration {
            panel.time = duration;
            panel.playing = false;
        }
        ui.ctx().request_repaint();
    }

    ui.horizontal(|ui| {
        widgets::icon(ui, Icon::Play, theme::ACCENT);
        ui.label(RichText::new(&name).monospace().strong());
        if let Some(shot) = panel.desc.shot_at(panel.time) {
            ui.label(RichText::new(format!("shot: {}", shot.name)).color(theme::BLUE));
        }
        if let Some(camera) = camera_at(&panel.desc, panel.time) {
            ui.label(RichText::new(format!("camera: {camera}")).color(theme::TEXT_TERTIARY));
        }
        let (fade, _) = panel.desc.fade_at(panel.time);
        if fade > 0.0 {
            ui.label(RichText::new(format!("fade: {fade:.2}")).color(theme::TEXT_TERTIARY));
        }
    });
    transport(ui, editor, state, panel, duration);
    if panel.path.is_none() {
        return;
    }
    add_bar(ui, editor, state, panel, &path);
    ui.add_space(4.0);
    timeline(ui, editor, state, panel, duration);

    // Show the scene at the playhead while the playhead has been moved or is playing.
    if panel.playing || panel.time > 0.0 || panel.scrub.is_active() {
        if panel.scrub.time != Some(panel.time) {
            let desc = panel.desc.clone();
            editor.scrub_sequence(&mut panel.scrub, &desc, panel.time);
        }
        ui.ctx().request_repaint();
    }

    ui.add_space(6.0);
    picked_controls(ui, editor, state, panel, &path, duration);
}

/// Play, stop, the playhead's time, adding a property or curve track, closing.
fn transport(
    ui: &mut egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    panel: &mut SequencePanel,
    duration: f32,
) {
    ui.horizontal(|ui| {
        let (icon, tip) = match panel.playing {
            true => (Icon::Pause, "Pause"),
            false => (Icon::Play, "Play in the scene view (nothing is saved)"),
        };
        if widgets::icon_button(ui, icon, tip).clicked() {
            if !panel.playing && panel.time >= duration {
                panel.time = 0.0;
            }
            panel.playing = !panel.playing;
        }
        if widgets::icon_button(ui, Icon::Stop, "Stop and put the scene back").clicked() {
            panel.close(editor);
            panel.time = 0.0;
        }
        ui.add(
            egui::DragValue::new(&mut panel.time)
                .range(0.0..=duration)
                .speed(0.01)
                .suffix(" s"),
        );
        let selection = editor.selection();
        let target = selection.and_then(|e| editor.sequence_path(e));
        let can = target.is_some() && editor.is_editing();
        if ui
            .add_enabled_ui(can, |ui| {
                widgets::button(ui, Some(Icon::Plus), "Track", ButtonKind::Normal)
            })
            .inner
            .on_hover_text("Add a property track for the selected entity's field")
            .clicked()
            && let Some(target) = target.clone()
        {
            let (component, field) = (panel.new_component.clone(), panel.new_field.clone());
            panel.edit(editor, state, "Add Track", move |desc| {
                desc.properties.push(PropertyTrack {
                    target,
                    component,
                    field,
                    keys: Vec::new(),
                    window: None,
                });
                Ok(())
            });
        }
        if ui
            .add_enabled_ui(can, |ui| {
                widgets::button(ui, Some(Icon::Graph), "Curve", ButtonKind::Normal)
            })
            .inner
            .on_hover_text(
                "Add a curve track (keys with tangents) for the selected entity's field, or the \
                 channel given (0 to 3: x, y, z, w; a rotation's angle about X, Y or Z)",
            )
            .clicked()
            && let (Some(target), Some(path)) = (target, panel.path.clone())
        {
            let channel = panel.new_channel.trim().parse::<u8>().ok();
            let result = editor.add_curve_track(
                &path,
                &target,
                &panel.new_component,
                &panel.new_field,
                channel,
            );
            if let Some(desc) = state.report(result) {
                panel.picked = Some(Picked::Curve(desc.curves.len() - 1, None));
                panel.desc = desc;
                panel.history = Some(editor.history().state_id());
            }
        }
        ui.add(egui::TextEdit::singleline(&mut panel.new_component).desired_width(90.0));
        ui.add(egui::TextEdit::singleline(&mut panel.new_field).desired_width(90.0));
        ui.add(
            egui::TextEdit::singleline(&mut panel.new_channel)
                .hint_text("channel")
                .desired_width(50.0),
        );
        if widgets::button(ui, Some(Icon::Close), "Close", ButtonKind::Normal).clicked() {
            panel.close(editor);
            *panel = SequencePanel::default();
        }
    });
}

/// Adding at the playhead: a shot from the active camera, a caption, a fade, a sub-sequence or
/// a take.
fn add_bar(
    ui: &mut egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    panel: &mut SequencePanel,
    path: &Path,
) {
    let time = panel.time;
    let editing = editor.is_editing();
    let own = path
        .strip_prefix(editor.asset_root())
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/");
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("At the playhead").color(theme::TEXT_TERTIARY));
        // A shot from the selected camera, or the camera showing now, for two seconds.
        let camera = editor
            .selection()
            .filter(|&e| {
                editor
                    .world()
                    .get::<ackee_engine::render::Camera>(e)
                    .is_some()
            })
            .and_then(|e| editor.sequence_path(e))
            .or_else(|| camera_at(&panel.desc, time).map(str::to_owned));
        if ui
            .add_enabled(editing && camera.is_some(), egui::Button::new("Shot"))
            .on_hover_text("A two-second shot from the selected camera (or the one showing)")
            .clicked()
            && let Some(camera) = camera
        {
            let number = panel.desc.shots.len() + 1;
            let mut added = None;
            panel.edit(editor, state, "Add Shot", |desc| {
                added = Some(add_shot(
                    desc,
                    ShotDesc {
                        name: format!("Shot {number}"),
                        start: time,
                        end: time + 2.0,
                        camera,
                    },
                ));
                Ok(())
            });
            panel.picked = added.map(Picked::Moment);
        }
        for (label, to) in [("Fade out", 1.0), ("Fade in", 0.0)] {
            if ui.add_enabled(editing, egui::Button::new(label)).clicked() {
                let mut added = None;
                panel.edit(editor, state, "Add Fade", |desc| {
                    added = Some(add_fade(
                        desc,
                        FadeKey {
                            time,
                            seconds: 1.0,
                            to,
                            color: [0.0; 3],
                        },
                    ));
                    Ok(())
                });
                panel.picked = added.map(Picked::Moment);
            }
        }
        ui.add(
            egui::TextEdit::singleline(&mut panel.new_file)
                .hint_text("cutscenes/b.sequence.ron or takes/wave.take.ron")
                .desired_width(220.0),
        );
        let file = panel.new_file.trim().replace('\\', "/");
        if ui
            .add_enabled(
                editing && file.ends_with(".sequence.ron") && file != own,
                egui::Button::new("Sub-sequence"),
            )
            .clicked()
        {
            let mut added = None;
            panel.edit(editor, state, "Add Sub-sequence", |desc| {
                added = Some(add_subsequence(
                    desc,
                    SubSequenceKey {
                        time,
                        sequence: file.clone(),
                        start: 0.0,
                        length: 0.0,
                    },
                ));
                Ok(())
            });
            panel.picked = added.map(Picked::Moment);
        }
        let character = editor.selection().and_then(|e| editor.sequence_path(e));
        if ui
            .add_enabled(
                editing && file.ends_with(".take.ron") && character.is_some(),
                egui::Button::new("Take"),
            )
            .on_hover_text("The take posing the selected character from the playhead")
            .clicked()
            && let Some(target) = character
        {
            let mut added = None;
            panel.edit(editor, state, "Add Take", |desc| {
                added = Some(add_take(
                    desc,
                    TakeKey {
                        time,
                        target,
                        take: file.clone(),
                        length: 0.0,
                        until: None,
                    },
                ));
                Ok(())
            });
            panel.picked = added.map(Picked::Moment);
        }
    });
    // A caption at the playhead (Phase 59e, on the timeline since 81e), shown as gameplay's
    // `caption_show` shows one.
    ui.horizontal(|ui| {
        let (speaker, text, seconds) = &mut panel.new_caption;
        ui.label("Caption");
        ui.add(
            egui::TextEdit::singleline(speaker)
                .hint_text("speaker")
                .desired_width(80.0),
        );
        ui.add(
            egui::TextEdit::singleline(text)
                .hint_text("line or string key")
                .desired_width(200.0),
        );
        ui.add(
            egui::DragValue::new(seconds)
                .range(0.1..=30.0)
                .speed(0.05)
                .suffix(" s"),
        );
        let ready = !text.trim().is_empty() && editing;
        if ui
            .add_enabled_ui(ready, |ui| {
                widgets::button(ui, Some(Icon::Plus), "At playhead", ButtonKind::Normal)
            })
            .inner
            .on_hover_text("Show this caption from the playhead for its seconds")
            .clicked()
        {
            let key = CaptionKey {
                time,
                speaker: (!speaker.trim().is_empty()).then(|| speaker.trim().to_owned()),
                text: text.trim().to_owned(),
                seconds: *seconds,
            };
            text.clear();
            let mut added = None;
            panel.edit(editor, state, "Add Caption", |desc| {
                added = Some(add_caption(desc, key));
                Ok(())
            });
            panel.picked = added.map(Picked::Moment);
        }
    });
}

/// The rows: property tracks, curve tracks and the moments' lanes, with the ruler and the
/// playhead. Dragging a key or a block moves it (one step when let go); dragging anywhere
/// else scrubs.
fn timeline(
    ui: &mut egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    panel: &mut SequencePanel,
    duration: f32,
) {
    let lanes = lanes(&panel.desc);
    let properties = panel.desc.properties.len();
    let curves = panel.desc.curves.len();
    let rows = properties + curves + lanes.len();
    let width = ui.available_width().max(LABEL + 120.0);
    let (rect, response) = ui.allocate_exact_size(
        vec2(width, ROW * (rows as f32 + 1.0)),
        Sense::click_and_drag(),
    );
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, theme::INSET);
    let lane_rect = Rect::from_min_max(Pos2::new(rect.left() + LABEL, rect.top()), rect.max);
    let x_of = |t: f32| lane_rect.left() + t / duration * lane_rect.width();
    let t_of =
        |x: f32| ((x - lane_rect.left()) / lane_rect.width() * duration).clamp(0.0, duration);
    for second in 0..=duration.floor() as u32 {
        let x = x_of(second as f32);
        painter.vline(x, lane_rect.y_range(), Stroke::new(1.0, theme::LINE_SOFT));
        painter.text(
            Pos2::new(x + 2.0, rect.top() + 2.0),
            egui::Align2::LEFT_TOP,
            format!("{second}s"),
            egui::FontId::proportional(10.0),
            theme::TEXT_TERTIARY,
        );
    }
    let row_y = |row: usize| rect.top() + ROW * (row as f32 + 1.0) + ROW * 0.5;
    let label = |row: usize, text: String, color: Color32| {
        painter.text(
            Pos2::new(rect.left() + 6.0, row_y(row)),
            egui::Align2::LEFT_CENTER,
            text,
            egui::FontId::proportional(11.0),
            color,
        );
    };
    let pointer = response.interact_pointer_pos().or(response.hover_pos());
    let mut hovered: Option<(Picked, f32)> = None;
    let dragging = panel.dragging;
    let dragged_time = |picked: Picked, time: f32| match dragging {
        Some((p, at)) if p == picked => at,
        _ => time,
    };
    let diamond = |at: Pos2, r: f32, fill: Color32, selected: bool| {
        painter.add(egui::Shape::convex_polygon(
            vec![
                at + vec2(0.0, -r),
                at + vec2(r, 0.0),
                at + vec2(0.0, r),
                at + vec2(-r, 0.0),
            ],
            fill,
            Stroke::new(
                1.0,
                if selected {
                    Color32::WHITE
                } else {
                    theme::LINE_DARK
                },
            ),
        ));
    };
    for (i, track) in panel.desc.properties.iter().enumerate() {
        label(
            i,
            format!("{} {}.{}", track.target, track.component, track.field),
            theme::TEXT_SECONDARY,
        );
        for (k, key) in track.keys.iter().enumerate() {
            let picked = Picked::Key(i, k);
            let at = Pos2::new(x_of(dragged_time(picked, key.time)), row_y(i));
            if pointer.is_some_and(|p| p.distance(at) < 7.0) {
                hovered = Some((picked, key.time));
            }
            let fill = match key.ease {
                Ease::Step => theme::BLUE,
                Ease::Curve(_) => theme::GRAPH,
                _ => theme::ACCENT,
            };
            let selected = panel.picked == Some(picked);
            diamond(at, if selected { 6.0 } else { 4.5 }, fill, selected);
        }
    }
    for (c, track) in panel.desc.curves.iter().enumerate() {
        let row = properties + c;
        let channel = track.channel.map(|c| format!("[{c}]")).unwrap_or_default();
        label(
            row,
            format!(
                "{} {}.{}{channel}",
                track.target, track.component, track.field
            ),
            theme::GRAPH,
        );
        // The curve itself, faintly, across its row.
        if track.curve.keys.len() > 1 {
            let (low, high) = track
                .curve
                .keys
                .iter()
                .fold((f32::MAX, f32::MIN), |(l, h), k| {
                    (l.min(k.value), h.max(k.value))
                });
            let span = (high - low).max(1e-6);
            let line: Vec<Pos2> = (0..=96)
                .map(|s| {
                    let t = duration * s as f32 / 96.0;
                    let v = (track.curve.evaluate(t) - low) / span;
                    Pos2::new(x_of(t), row_y(row) + ROW * 0.35 - v * ROW * 0.7)
                })
                .collect();
            painter.add(egui::Shape::line(
                line,
                Stroke::new(1.0, theme::GRAPH.gamma_multiply(0.5)),
            ));
        }
        for (k, key) in track.curve.keys.iter().enumerate() {
            let picked = Picked::Curve(c, Some(k));
            let at = Pos2::new(x_of(dragged_time(picked, key.time)), row_y(row));
            if pointer.is_some_and(|p| p.distance(at) < 7.0) {
                hovered = Some((picked, key.time));
            }
            let selected = panel.picked == Some(picked);
            diamond(at, if selected { 6.0 } else { 4.5 }, theme::GRAPH, selected);
        }
    }
    let base = properties + curves;
    for (l, lane) in lanes.iter().enumerate() {
        let row = base + l;
        label(row, lane.name.to_owned(), theme::TEXT_SECONDARY);
        let y = row_y(row);
        for (moment, start, length, text) in &lane.items {
            let start = match moment {
                Some(m) => dragged_time(Picked::Moment(*m), *start),
                None => *start,
            };
            let selected = moment.is_some_and(|m| panel.picked == Some(Picked::Moment(m)));
            let stroke = Stroke::new(
                if selected { 2.0 } else { 1.0 },
                if selected { Color32::WHITE } else { lane.color },
            );
            let (x0, x1) = (x_of(start), x_of(start + length.max(0.0)));
            let block = Rect::from_min_max(
                Pos2::new(x0, y - ROW * 0.36),
                Pos2::new(x1.max(x0 + 3.0), y + ROW * 0.36),
            );
            if *length > 0.0 {
                painter.rect_filled(block, 3.0, lane.color.gamma_multiply(0.25));
                painter.rect_stroke(block, 3.0, stroke, egui::StrokeKind::Inside);
                painter.with_clip_rect(block.intersect(lane_rect)).text(
                    Pos2::new(x0 + 4.0, y),
                    egui::Align2::LEFT_CENTER,
                    text,
                    egui::FontId::proportional(10.0),
                    theme::TEXT,
                );
            } else {
                painter.vline(x0, (y - 6.0)..=(y + 6.0), stroke);
            }
            if let (Some(m), Some(p)) = (moment, pointer)
                && block.expand(3.0).contains(p)
            {
                hovered = Some((Picked::Moment(*m), start));
            }
        }
    }
    painter.vline(
        x_of(panel.time),
        lane_rect.y_range(),
        Stroke::new(1.5, theme::RUST),
    );

    if response.drag_started() {
        panel.dragging = hovered;
        if let Some((picked, _)) = hovered {
            panel.picked = Some(picked);
        }
    }
    if response.dragged()
        && let Some(p) = response.interact_pointer_pos()
    {
        let delta = response.drag_delta().x / lane_rect.width() * duration;
        match &mut panel.dragging {
            // Blocks move by the drag, so grabbing one by its middle does not jump it.
            Some((Picked::Moment(_), at)) => *at = (*at + delta).clamp(0.0, duration),
            Some((_, at)) => *at = t_of(p.x),
            None if p.x >= lane_rect.left() => {
                panel.time = t_of(p.x);
                panel.playing = false;
            }
            None => {}
        }
    }
    if response.drag_stopped()
        && let Some((picked, at)) = panel.dragging.take()
    {
        let mut moved = Some(picked);
        match picked {
            Picked::Key(t, k) => panel.edit(editor, state, "Move Key", |desc| {
                let track = desc.properties.get_mut(t).ok_or("the track is gone")?;
                moved = Some(Picked::Key(t, move_key(track, k, at)));
                Ok(())
            }),
            Picked::Curve(c, Some(k)) => panel.edit(editor, state, "Move Key", |desc| {
                let curve = &mut desc.curves.get_mut(c).ok_or("the track is gone")?.curve;
                moved = Some(Picked::Curve(c, curve.move_key(k, at.max(0.0))));
                Ok(())
            }),
            Picked::Curve(_, None) => {}
            Picked::Moment(m) => panel.edit(editor, state, "Move", |desc| {
                moved = move_moment(desc, m, at).map(Picked::Moment);
                Ok(())
            }),
        }
        panel.picked = moved;
    }
    if response.clicked()
        && let Some(p) = response.interact_pointer_pos()
    {
        match hovered {
            Some((picked, _)) => panel.picked = Some(picked),
            None if p.x >= lane_rect.left() => {
                panel.time = t_of(p.x);
                panel.picked = None;
            }
            None => {
                // A click on a curve track's name picks the track.
                let row = ((p.y - rect.top()) / ROW).floor() as usize;
                if row >= 1 && (properties..properties + curves).contains(&(row - 1)) {
                    panel.picked = Some(Picked::Curve(row - 1 - properties, None));
                }
            }
        }
    }
}

/// What the picked thing offers: a key's ease, a curve's editor, a moment's fields.
fn picked_controls(
    ui: &mut egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    panel: &mut SequencePanel,
    path: &Path,
    duration: f32,
) {
    ui.horizontal(|ui| {
        let can_key = editor.is_editing()
            && (!panel.desc.properties.is_empty()
                || matches!(panel.picked, Some(Picked::Curve(..))));
        if ui
            .add_enabled_ui(can_key, |ui| {
                widgets::button(ui, Some(Icon::Plus), "Key from Scene", ButtonKind::Normal)
            })
            .inner
            .on_hover_text(
                "Key the picked track (or the first property track) at the playhead with the \
                 value the scene has now",
            )
            .clicked()
        {
            // The scene's own value, not the scrub's: put the scene back first.
            editor.end_scrub(&mut panel.scrub);
            let result = match panel.picked {
                Some(Picked::Curve(c, _)) => editor.key_curve_from_world(path, c, panel.time),
                Some(Picked::Key(t, _)) => editor.key_from_world(path, t, panel.time),
                _ => editor.key_from_world(path, 0, panel.time),
            };
            if let Some(desc) = state.report(result) {
                panel.desc = desc;
                panel.history = Some(editor.history().state_id());
            }
        }
        let removable = panel
            .picked
            .is_some_and(|p| !matches!(p, Picked::Curve(_, None)));
        if ui
            .add_enabled_ui(editor.is_editing() && removable, |ui| {
                widgets::button(ui, Some(Icon::Trash), "Delete", ButtonKind::Normal)
            })
            .inner
            .on_hover_text("Take the picked key or block away")
            .clicked()
            && let Some(picked) = panel.picked
        {
            panel.edit(editor, state, "Delete", |desc| {
                match picked {
                    Picked::Key(t, k) => {
                        let track = desc.properties.get_mut(t).ok_or("the track is gone")?;
                        if k < track.keys.len() {
                            track.keys.remove(k);
                        }
                    }
                    Picked::Curve(c, Some(k)) => {
                        let track = desc.curves.get_mut(c).ok_or("the track is gone")?;
                        track.curve.remove_key(k);
                    }
                    Picked::Curve(_, None) => {}
                    Picked::Moment(m) => {
                        remove_moment(desc, m);
                    }
                }
                Ok(())
            });
            panel.picked = None;
        }
        if let Some(Picked::Curve(c, _)) = panel.picked
            && ui
                .add_enabled(editor.is_editing(), egui::Button::new("Remove curve track"))
                .clicked()
        {
            panel.edit(editor, state, "Remove Curve Track", |desc| {
                if c < desc.curves.len() {
                    desc.curves.remove(c);
                }
                Ok(())
            });
            panel.picked = None;
        }
    });
    match panel.picked {
        Some(Picked::Key(t, k)) => key_ease(ui, editor, state, panel, t, k),
        Some(Picked::Curve(c, key)) => curve_editor(ui, editor, state, panel, c, key, duration),
        Some(Picked::Moment(m)) => moment_fields(ui, editor, state, panel, m),
        None => {}
    }
}

/// The picked property key's ease, and its 0-to-1 curve.
fn key_ease(
    ui: &mut egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    panel: &mut SequencePanel,
    t: usize,
    k: usize,
) {
    let Some(key) = panel
        .desc
        .properties
        .get(t)
        .and_then(|track| track.keys.get(k))
    else {
        return;
    };
    let mut ease = key.ease.clone();
    let before = ease.clone();
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!("Key at {:.2} s eases", key.time)).color(theme::TEXT_TERTIARY),
        );
        for (label, value) in [
            ("Linear", Ease::Linear),
            ("Step", Ease::Step),
            ("Smooth", Ease::Smooth),
        ] {
            if ui.selectable_label(ease == value, label).clicked() {
                ease = value;
            }
        }
        if ui
            .selectable_label(matches!(ease, Ease::Curve(_)), "Curve")
            .clicked()
            && !matches!(ease, Ease::Curve(_))
        {
            ease = Ease::Curve(CurveDesc::new(&[(0.0, 0.0), (1.0, 1.0)]));
        }
    });
    if let Ease::Curve(curve) = &mut ease {
        crate::curve_widget::curve(ui, ("sequence ease", t, k), curve);
    }
    // Written as it changes; a drag of the curve merges into one undo step.
    if ease != before
        && let Some(path) = panel.path.clone()
    {
        let merge = Some(format!("ease {} {t} {k}", path.display()));
        panel.edit_merging(editor, state, "Ease", merge, move |desc| {
            let key = desc
                .properties
                .get_mut(t)
                .and_then(|track| track.keys.get_mut(k))
                .ok_or("the key is gone")?;
            key.ease = ease;
            Ok(())
        });
    }
}

/// A curve track in the curve editor shared with the Pose view (Phase 80d's curve, its keys
/// and tangents); a drag of the curve is one undo step.
fn curve_editor(
    ui: &mut egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    panel: &mut SequencePanel,
    c: usize,
    key: Option<usize>,
    duration: f32,
) {
    let Some(track) = panel.desc.curves.get(c) else {
        return;
    };
    let mut curve = track.curve.clone();
    let before = curve.clone();
    ui.label(
        RichText::new(format!(
            "{} {}.{}{}",
            track.target,
            track.component,
            track.field,
            track
                .channel
                .map(|c| format!(" channel {c}"))
                .unwrap_or_default()
        ))
        .color(theme::GRAPH),
    );
    let mut selected = key;
    crate::curve_widget::tangent_curve(
        ui,
        ("sequence curve", c),
        &mut curve,
        (0.0, duration),
        &mut selected,
    );
    crate::curve_widget::tangent_keys(ui, ("sequence curve keys", c), &mut curve, selected);
    panel.picked = Some(Picked::Curve(c, selected));
    if curve != before
        && let Some(path) = panel.path.clone()
    {
        let merge = Some(format!("curve {} {c}", path.display()));
        panel.edit_merging(editor, state, "Edit Curve", merge, move |desc| {
            desc.curves.get_mut(c).ok_or("the track is gone")?.curve = curve;
            Ok(())
        });
    }
}

/// The picked moment's own fields: a shot's name, span and camera; a caption's speaker, line
/// and seconds; a fade's seconds, level and colour; a sub-sequence's file and stretch; a
/// take's character, file and length. Typing merges into one undo step.
fn moment_fields(
    ui: &mut egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    panel: &mut SequencePanel,
    moment: Moment,
) {
    let mut desc = panel.desc.clone();
    if moment_span(&desc, moment).is_none() {
        panel.picked = None;
        return;
    }
    ui.horizontal_wrapped(|ui| match moment {
        Moment::Shot(i) => {
            let shot = &mut desc.shots[i];
            ui.label("Shot");
            ui.add(egui::TextEdit::singleline(&mut shot.name).desired_width(120.0));
            ui.add(
                egui::DragValue::new(&mut shot.start)
                    .speed(0.01)
                    .prefix("from "),
            );
            ui.add(
                egui::DragValue::new(&mut shot.end)
                    .speed(0.01)
                    .prefix("to "),
            );
            shot.end = shot.end.max(shot.start);
            ui.label("camera");
            ui.add(egui::TextEdit::singleline(&mut shot.camera).desired_width(120.0));
        }
        Moment::Cut(i) => {
            let cut = &mut desc.camera[i];
            ui.label("Cut to");
            ui.add(egui::TextEdit::singleline(&mut cut.camera).desired_width(120.0));
            ui.add(
                egui::DragValue::new(&mut cut.blend)
                    .speed(0.01)
                    .range(0.0..=10.0)
                    .prefix("blend ")
                    .suffix(" s"),
            );
        }
        Moment::SubSequence(i) => {
            let key = &mut desc.subsequences[i];
            ui.label("Sub-sequence");
            ui.add(egui::TextEdit::singleline(&mut key.sequence).desired_width(200.0));
            ui.add(
                egui::DragValue::new(&mut key.start)
                    .speed(0.01)
                    .range(0.0..=3600.0)
                    .prefix("from its "),
            );
            ui.add(
                egui::DragValue::new(&mut key.length)
                    .speed(0.01)
                    .range(0.0..=3600.0)
                    .prefix("for ")
                    .suffix(" s (0: to its end)"),
            );
        }
        Moment::Fade(i) => {
            let fade = &mut desc.fades[i];
            ui.label("Fade to");
            ui.add(egui::Slider::new(&mut fade.to, 0.0..=1.0));
            ui.add(
                egui::DragValue::new(&mut fade.seconds)
                    .speed(0.01)
                    .range(0.0..=60.0)
                    .prefix("over ")
                    .suffix(" s"),
            );
            ui.color_edit_button_rgb(&mut fade.color);
        }
        Moment::Take(i) => {
            let key = &mut desc.takes[i];
            ui.label("Take");
            ui.add(egui::TextEdit::singleline(&mut key.take).desired_width(180.0));
            ui.label("on");
            ui.add(egui::TextEdit::singleline(&mut key.target).desired_width(120.0));
            ui.add(
                egui::DragValue::new(&mut key.length)
                    .speed(0.01)
                    .range(0.0..=3600.0)
                    .prefix("for ")
                    .suffix(" s (0: its length)"),
            );
        }
        Moment::Caption(i) => {
            let caption = &mut desc.captions[i];
            ui.label("Caption");
            let mut speaker = caption.speaker.clone().unwrap_or_default();
            if ui
                .add(
                    egui::TextEdit::singleline(&mut speaker)
                        .hint_text("speaker")
                        .desired_width(80.0),
                )
                .changed()
            {
                caption.speaker = (!speaker.trim().is_empty()).then(|| speaker.trim().to_owned());
            }
            ui.add(egui::TextEdit::singleline(&mut caption.text).desired_width(240.0));
            ui.add(
                egui::DragValue::new(&mut caption.seconds)
                    .speed(0.05)
                    .range(0.1..=30.0)
                    .suffix(" s"),
            );
        }
    });
    if desc != panel.desc {
        let merge = panel
            .path
            .as_ref()
            .map(|p| format!("moment {} {moment:?}", p.display()));
        panel.edit_merging(editor, state, "Edit", merge, move |file| {
            *file = desc;
            Ok(())
        });
    }
}
