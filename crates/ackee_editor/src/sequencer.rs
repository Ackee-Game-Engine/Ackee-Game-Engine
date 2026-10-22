//! The Sequencer tab (Phase 42c): a `*.sequence.ron` file's tracks on a timeline. Drag the
//! playhead to scrub the scene view (nothing is saved), drag keys to move them, pick a key to
//! set its ease -- by the Phase 41 curve widget for a curve -- and key the selected entity's
//! field from what the scene shows. Captions (Phase 59e) are added at the playhead, with who
//! speaks, the line or its string key, and how long it shows. Every change is an undo step of
//! the file.

use std::path::{Path, PathBuf};

use ackee_editor_core::Editor;
use ackee_editor_core::sequencer::{SequenceScrub, camera_at, move_key};
use ackee_engine::scene::format::{CurveDesc, Ease, PropertyTrack, SequenceDesc};
use egui::{Color32, Pos2, Rect, RichText, Sense, Stroke, vec2};

use crate::app::UiState;
use crate::icons::Icon;
use crate::theme;
use crate::widgets::{self, ButtonKind};

const ROW: f32 = 22.0;
const LABEL: f32 = 190.0;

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
    /// The selected property key: track and key.
    pub selected: Option<(usize, usize)>,
    /// A key being dragged: track, key, and where it is now.
    dragging: Option<(usize, usize, f32)>,
    /// The track being added: component and field.
    pub new_component: String,
    pub new_field: String,
    /// The caption being added: speaker (none when empty), line or string key, seconds.
    pub new_caption: (String, String, f32),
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
        let Some(path) = self.path.clone() else {
            return;
        };
        if let Some(desc) = state.report(editor.edit_sequence(&path, label, change)) {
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
        if let Some(camera) = camera_at(&panel.desc, panel.time) {
            ui.label(RichText::new(format!("camera: {camera}")).color(theme::TEXT_TERTIARY));
        }
    });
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
        if ui
            .add_enabled_ui(selection.is_some() && editor.is_editing(), |ui| {
                widgets::button(ui, Some(Icon::Plus), "Track", ButtonKind::Normal)
            })
            .inner
            .on_hover_text("Add a track for the selected entity's field below")
            .clicked()
            && let Some(target) = selection.and_then(|e| editor.sequence_path(e))
        {
            let (component, field) = (panel.new_component.clone(), panel.new_field.clone());
            panel.edit(editor, state, "Add Track", move |desc| {
                desc.properties.push(PropertyTrack {
                    target,
                    component,
                    field,
                    keys: Vec::new(),
                });
                Ok(())
            });
        }
        ui.add(egui::TextEdit::singleline(&mut panel.new_component).desired_width(90.0));
        ui.add(egui::TextEdit::singleline(&mut panel.new_field).desired_width(90.0));
        if widgets::button(ui, Some(Icon::Close), "Close", ButtonKind::Normal).clicked() {
            panel.close(editor);
            *panel = SequencePanel::default();
        }
    });
    if panel.path.is_none() {
        return;
    }
    // A caption at the playhead (Phase 59e), shown as gameplay's `caption_show` shows one.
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
        let ready = !text.trim().is_empty();
        if ui
            .add_enabled_ui(ready, |ui| {
                widgets::button(ui, Some(Icon::Plus), "At playhead", ButtonKind::Normal)
            })
            .inner
            .on_hover_text("Show this caption from the playhead for its seconds")
            .clicked()
        {
            let key = ackee_engine::scene::format::CaptionKey {
                time: panel.time,
                speaker: (!speaker.trim().is_empty()).then(|| speaker.trim().to_owned()),
                text: text.trim().to_owned(),
                seconds: *seconds,
            };
            text.clear();
            panel.edit(editor, state, "Add Caption", move |desc| {
                let at = desc
                    .captions
                    .iter()
                    .position(|k| k.time > key.time)
                    .unwrap_or(desc.captions.len());
                desc.captions.insert(at, key);
                Ok(())
            });
        }
        if ui
            .add_enabled_ui(!panel.desc.captions.is_empty(), |ui| {
                widgets::button(ui, Some(Icon::Trash), "Last caption", ButtonKind::Quiet)
            })
            .inner
            .on_hover_text("Remove the caption nearest the playhead")
            .clicked()
        {
            let time = panel.time;
            panel.edit(editor, state, "Remove Caption", move |desc| {
                let nearest = desc
                    .captions
                    .iter()
                    .enumerate()
                    .min_by(|a, b| (a.1.time - time).abs().total_cmp(&(b.1.time - time).abs()))
                    .map(|(i, _)| i)
                    .ok_or("there is no caption")?;
                desc.captions.remove(nearest);
                Ok(())
            });
        }
    });
    ui.add_space(4.0);

    let rows = panel.desc.properties.len() + 6;
    let width = ui.available_width().max(LABEL + 120.0);
    let (rect, response) = ui.allocate_exact_size(
        vec2(width, ROW * (rows as f32 + 1.0)),
        Sense::click_and_drag(),
    );
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, theme::INSET);
    let lane = Rect::from_min_max(Pos2::new(rect.left() + LABEL, rect.top()), rect.max);
    let x_of = |t: f32| lane.left() + t / duration * lane.width();
    let t_of = |x: f32| ((x - lane.left()) / lane.width() * duration).clamp(0.0, duration);
    // The ruler: whole seconds.
    for second in 0..=duration.floor() as u32 {
        let x = x_of(second as f32);
        painter.vline(x, lane.y_range(), Stroke::new(1.0, theme::LINE_SOFT));
        painter.text(
            Pos2::new(x + 2.0, rect.top() + 2.0),
            egui::Align2::LEFT_TOP,
            format!("{second}s"),
            egui::FontId::proportional(10.0),
            theme::TEXT_TERTIARY,
        );
    }
    let row_y = |row: usize| rect.top() + ROW * (row as f32 + 1.0) + ROW * 0.5;
    let label = |row: usize, text: String| {
        painter.text(
            Pos2::new(rect.left() + 6.0, row_y(row)),
            egui::Align2::LEFT_CENTER,
            text,
            egui::FontId::proportional(11.0),
            theme::TEXT_SECONDARY,
        );
    };
    let pointer = response.interact_pointer_pos().or(response.hover_pos());
    let mut hovered_key = None;
    for (i, track) in panel.desc.properties.iter().enumerate() {
        label(
            i,
            format!("{} {}.{}", track.target, track.component, track.field),
        );
        for (k, key) in track.keys.iter().enumerate() {
            let time = match panel.dragging {
                Some((t, kk, at)) if (t, kk) == (i, k) => at,
                _ => key.time,
            };
            let at = Pos2::new(x_of(time), row_y(i));
            if pointer.is_some_and(|p| p.distance(at) < 7.0) {
                hovered_key = Some((i, k));
            }
            let selected = panel.selected == Some((i, k));
            let fill = match key.ease {
                Ease::Step => theme::BLUE,
                Ease::Curve(_) => theme::GRAPH,
                _ => theme::ACCENT,
            };
            let r = if selected { 6.0 } else { 4.5 };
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
        }
    }
    // The moments, a row each kind.
    let base = panel.desc.properties.len();
    let moments: [(&str, Vec<f32>); 6] = [
        ("Camera", panel.desc.camera.iter().map(|k| k.time).collect()),
        (
            "Animation",
            panel.desc.animation.iter().map(|k| k.time).collect(),
        ),
        ("Audio", panel.desc.audio.iter().map(|k| k.time).collect()),
        (
            "Particles",
            panel.desc.particles.iter().map(|k| k.time).collect(),
        ),
        ("Events", panel.desc.events.iter().map(|k| k.time).collect()),
        (
            "Captions",
            panel.desc.captions.iter().map(|k| k.time).collect(),
        ),
    ];
    for (row, (name, times)) in moments.iter().enumerate() {
        label(base + row, (*name).to_owned());
        for time in times {
            let x = x_of(*time);
            let y = row_y(base + row);
            painter.vline(
                x,
                (y - 6.0)..=(y + 6.0),
                Stroke::new(2.0, theme::TEXT_SECONDARY),
            );
        }
    }
    // The playhead.
    painter.vline(
        x_of(panel.time),
        lane.y_range(),
        Stroke::new(1.5, theme::RUST),
    );

    // Dragging a key moves it (one step when let go); dragging anywhere else scrubs.
    if response.drag_started() {
        panel.dragging = hovered_key.map(|(t, k)| (t, k, panel.desc.properties[t].keys[k].time));
        if let Some((t, k)) = hovered_key {
            panel.selected = Some((t, k));
        }
    }
    if response.dragged()
        && let Some(p) = response.interact_pointer_pos()
    {
        match &mut panel.dragging {
            Some((_, _, at)) => *at = t_of(p.x),
            None if p.x >= lane.left() => {
                panel.time = t_of(p.x);
                panel.playing = false;
            }
            None => {}
        }
    }
    if response.drag_stopped()
        && let Some((t, k, at)) = panel.dragging.take()
    {
        let mut moved = (t, k);
        panel.edit(editor, state, "Move Key", |desc| {
            let track = desc.properties.get_mut(t).ok_or("the track is gone")?;
            moved = (t, move_key(track, k, at));
            Ok(())
        });
        panel.selected = Some(moved);
    }
    if response.clicked()
        && let Some(p) = response.interact_pointer_pos()
    {
        match hovered_key {
            Some(key) => panel.selected = Some(key),
            None if p.x >= lane.left() => {
                panel.time = t_of(p.x);
                panel.selected = None;
            }
            None => {}
        }
    }

    // Show the scene at the playhead while the playhead has been moved or is playing.
    if panel.playing || panel.time > 0.0 || panel.scrub.is_active() {
        if panel.scrub.time != Some(panel.time) {
            let desc = panel.desc.clone();
            editor.scrub_sequence(&mut panel.scrub, &desc, panel.time);
        }
        ui.ctx().request_repaint();
    }

    ui.add_space(6.0);
    ui.horizontal(|ui| {
        let can_key = editor.is_editing() && !panel.desc.properties.is_empty();
        if ui
            .add_enabled_ui(can_key, |ui| {
                widgets::button(ui, Some(Icon::Plus), "Key from Scene", ButtonKind::Normal)
            })
            .inner
            .on_hover_text(
                "Key the selected key's track (or the first) at the playhead with the value \
                 the scene has now",
            )
            .clicked()
        {
            let track = panel.selected.map_or(0, |(t, _)| t);
            // The scene's own value, not the scrub's: put the scene back first.
            editor.end_scrub(&mut panel.scrub);
            let result = editor.key_from_world(&path, track, panel.time);
            if let Some(desc) = state.report(result) {
                panel.desc = desc;
                panel.history = Some(editor.history().state_id());
            }
        }
        if let Some((t, k)) = panel.selected
            && ui
                .add_enabled_ui(editor.is_editing(), |ui| {
                    widgets::button(ui, Some(Icon::Trash), "Delete Key", ButtonKind::Normal)
                })
                .inner
                .clicked()
        {
            panel.edit(editor, state, "Delete Key", |desc| {
                let track = desc.properties.get_mut(t).ok_or("the track is gone")?;
                if k < track.keys.len() {
                    track.keys.remove(k);
                }
                Ok(())
            });
            panel.selected = None;
        }
    });

    // The selected key's ease, and its curve.
    let Some((t, k)) = panel.selected else {
        return;
    };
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
        let result = editor.edit_sequence_merging(
            &path,
            "Ease",
            Some(format!("ease {} {t} {k}", path.display())),
            move |desc| {
                let key = desc
                    .properties
                    .get_mut(t)
                    .and_then(|track| track.keys.get_mut(k))
                    .ok_or("the key is gone")?;
                key.ease = ease;
                Ok(())
            },
        );
        if let Some(desc) = state.report(result) {
            panel.desc = desc;
            panel.history = Some(editor.history().state_id());
        }
    }
}
