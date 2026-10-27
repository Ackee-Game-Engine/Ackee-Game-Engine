//! The effect editor and debugger (Phase 76), shown in the Particles tab when a `*.fx.ron` is
//! open: each emitter's spawn, update and render stacks, a module at a time (add, remove,
//! reorder, edit its text), a live preview with an exact timeline scrubber, and the effects
//! debugger's table -- live particles, capacity, CPU cost in ms and fps, GPU module size and
//! lights per emitter -- with the budget warnings. Save writes the file as an undo step.

use std::path::{Path, PathBuf};

use ackee_editor_core::Editor;
use ackee_editor_core::effect_editor::{
    EffectPreview, ModuleAt, add_module, module_text, move_module, parse_module, remove_module,
};
use ackee_engine::fx::{BUILT_IN_MODULES, EffectDesc, Stage};
use egui::{RichText, Sense, Stroke, vec2};

use crate::app::UiState;
use crate::icons::Icon;
use crate::theme;
use crate::widgets::{self, ButtonKind};

/// The effect open in the Particles tab.
#[derive(Debug)]
pub struct EffectPanel {
    pub path: PathBuf,
    pub effect: EffectDesc,
    pub saved: EffectDesc,
    pub preview: EffectPreview,
    /// The emitter whose stacks are shown.
    pub emitter: usize,
    /// The text of the module being added or edited, and where it goes.
    pub draft: String,
    pub draft_stage: Option<Stage>,
    pub editing: Option<ModuleAt>,
    pub extent: f32,
}

impl EffectPanel {
    pub fn open(editor: &Editor, path: &Path) -> Result<Self, String> {
        let effect = editor.load_effect_file(path)?;
        Ok(Self {
            path: path.to_path_buf(),
            preview: editor.effect_preview(&effect),
            saved: effect.clone(),
            effect,
            emitter: 0,
            draft: String::new(),
            draft_stage: None,
            editing: None,
            extent: 1.0,
        })
    }

    pub fn is_dirty(&self) -> bool {
        self.effect != self.saved
    }
}

pub fn show(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    let Some(panel) = state.particles.effect.as_mut() else {
        return;
    };
    let delta = ui.input(|i| i.stable_dt).min(0.1);
    panel.preview.set_effect(&panel.effect);
    panel.preview.advance(delta);
    if panel.preview.playing {
        ui.ctx().request_repaint();
    }
    let name = panel
        .path
        .strip_prefix(editor.asset_root())
        .unwrap_or(&panel.path)
        .to_string_lossy()
        .replace('\\', "/");
    let dirty = panel.is_dirty();
    ui.horizontal(|ui| {
        widgets::icon(ui, Icon::Spark, theme::ACCENT);
        ui.label(RichText::new(&name).monospace().strong());
        if dirty {
            widgets::dot(ui, theme::ACCENT);
        }
    });
    let mut close = false;
    let mut message = None;
    ui.horizontal_wrapped(|ui| {
        let editing = editor.is_editing();
        if ui
            .add_enabled_ui(dirty && editing, |ui| {
                widgets::button(ui, Some(Icon::File), "Save", ButtonKind::Accent)
            })
            .inner
            .on_hover_text("Write the effect (an undo step)")
            .clicked()
        {
            message = Some(
                editor
                    .save_effect_file(&panel.path, &panel.effect)
                    .map(|()| format!("Saved {name}")),
            );
            if matches!(message, Some(Ok(_))) {
                panel.saved = panel.effect.clone();
            }
        }
        if ui
            .add_enabled_ui(dirty, |ui| {
                widgets::button(ui, Some(Icon::Undo), "Revert", ButtonKind::Normal)
            })
            .inner
            .clicked()
        {
            panel.effect = panel.saved.clone();
        }
        if widgets::button(ui, Some(Icon::Close), "Close", ButtonKind::Normal).clicked() {
            close = true;
        }
    });
    preview(ui, panel);
    ui.separator();
    debugger(ui, panel);
    ui.separator();
    stacks(ui, panel);
    if close {
        state.particles.effect = None;
    }
    match message {
        Some(Ok(text)) => state.notify(text),
        Some(Err(error)) => state.notify(error),
        None => {}
    }
}

fn preview(ui: &mut egui::Ui, panel: &mut EffectPanel) {
    let side = ui.available_width().clamp(160.0, 360.0);
    let (rect, _) = ui.allocate_exact_size(vec2(side, side * 0.75), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 6.0, theme::INSET);
    let mut particles = panel.preview.particles();
    let reach = particles
        .iter()
        .flat_map(|p| [p.position.x.abs(), p.position.y.abs()])
        .fold(0.0f32, f32::max);
    panel.extent = panel.extent.max(reach * 1.1);
    let scale = rect.height().min(rect.width()) * 0.5 / panel.extent.max(0.1);
    let to_screen = |x: f32, y: f32| rect.center() + vec2(x * scale, -y * scale);
    painter.hline(
        rect.x_range(),
        to_screen(0.0, 0.0).y,
        Stroke::new(1.0, theme::LINE_SOFT),
    );
    particles.sort_by(|a, b| a.position.z.total_cmp(&b.position.z));
    for p in &particles {
        painter.circle_filled(
            to_screen(p.position.x, p.position.y),
            (p.size * 0.5 * scale).max(1.0),
            crate::curve_widget::display_color(p.color),
        );
    }
    ui.horizontal(|ui| {
        let preview = &mut panel.preview;
        let (icon, tip) = match preview.playing {
            true => (Icon::Pause, "Pause"),
            false => (Icon::Play, "Play"),
        };
        if widgets::icon_button(ui, icon, tip).clicked() {
            preview.playing = !preview.playing;
        }
        if widgets::icon_button(ui, Icon::Refresh, "Restart").clicked() {
            preview.restart();
        }
        ui.checkbox(&mut preview.looping, "Loop");
    });
    // The scrubber: exact, since seeking re-simulates in the fixed steps playing takes.
    let mut at = panel.preview.time();
    let end = panel.preview.timeline();
    if ui
        .add(
            egui::Slider::new(&mut at, 0.0..=end)
                .suffix(" s")
                .fixed_decimals(2)
                .text("time"),
        )
        .changed()
    {
        panel.preview.playing = false;
        panel.preview.seek(at);
    }
}

/// The debugger's table and warnings.
fn debugger(ui: &mut egui::Ui, panel: &EffectPanel) {
    egui::Grid::new("effect stats")
        .striped(true)
        .show(ui, |ui| {
            for heading in ["Emitter", "Live", "Capacity", "CPU", "GPU instr.", "Lights"] {
                ui.label(RichText::new(heading).strong());
            }
            ui.end_row();
            for s in panel.preview.stats() {
                ui.label(&s.name);
                ui.label(s.live.to_string());
                ui.label(s.capacity.to_string());
                ui.label(if s.cpu_ms > 0.0 {
                    format!("{:.3} ms ({:.0} fps)", s.cpu_ms, 1000.0 / s.cpu_ms)
                } else {
                    "-".to_owned()
                });
                ui.label(s.gpu_instructions.to_string());
                ui.label(s.lights.to_string());
                ui.end_row();
            }
        });
    for warning in panel.preview.warnings() {
        ui.colored_label(theme::WARNING, warning.to_string());
    }
    for error in &panel.preview.errors {
        ui.colored_label(theme::ERROR, error);
    }
    for problem in panel.effect.problems() {
        ui.colored_label(theme::WARNING, problem.to_string());
    }
}

/// A change to the effect, made when the stacks have been drawn.
type StackEdit = Box<dyn FnOnce(&mut EffectDesc) -> Result<(), String>>;

/// One emitter's stacks, a module a row.
fn stacks(ui: &mut egui::Ui, panel: &mut EffectPanel) {
    if panel.effect.emitters.is_empty() {
        ui.label("The effect has no emitters.");
        return;
    }
    panel.emitter = panel.emitter.min(panel.effect.emitters.len() - 1);
    ui.horizontal_wrapped(|ui| {
        for (i, e) in panel.effect.emitters.iter().enumerate() {
            if ui.selectable_label(panel.emitter == i, &e.name).clicked() {
                panel.emitter = i;
            }
        }
    });
    let name = panel.effect.emitters[panel.emitter].name.clone();
    let mut action: Option<StackEdit> = None;
    for stage in Stage::ALL {
        ui.label(RichText::new(stage.name()).strong());
        let modules = panel.effect.emitters[panel.emitter].stack(stage).clone();
        for (index, module) in modules.iter().enumerate() {
            let at = ModuleAt { stage, index };
            ui.horizontal(|ui| {
                ui.label(RichText::new(module_text(module)).monospace());
                let emitter = name.clone();
                if widgets::icon_button(ui, Icon::Redo, "Up").clicked() && index > 0 {
                    action = Some(Box::new(move |e| {
                        move_module(e, &emitter, at, index - 1).map(|_| ())
                    }));
                }
                let emitter = name.clone();
                if widgets::icon_button(ui, Icon::Down, "Down").clicked() {
                    action = Some(Box::new(move |e| {
                        move_module(e, &emitter, at, index + 1).map(|_| ())
                    }));
                }
                if widgets::icon_button(ui, Icon::Wrench, "Edit").clicked() {
                    panel.draft = module_text(module);
                    panel.editing = Some(at);
                }
                let emitter = name.clone();
                if widgets::icon_button(ui, Icon::Trash, "Remove").clicked() {
                    action = Some(Box::new(move |e| {
                        remove_module(e, &emitter, at).map(|_| ())
                    }));
                }
            });
        }
    }
    ui.separator();
    ui.horizontal(|ui| {
        egui::ComboBox::from_id_salt("effect module")
            .selected_text("Built-in module")
            .show_ui(ui, |ui| {
                for (module, stage) in BUILT_IN_MODULES {
                    if ui.button(format!("{module} ({})", stage.name())).clicked() {
                        panel.draft = format!("{module}()");
                        panel.draft_stage = Some(*stage);
                        panel.editing = None;
                    }
                }
            });
        ui.add(egui::TextEdit::singleline(&mut panel.draft).code_editor());
        let label = if panel.editing.is_some() {
            "Set"
        } else {
            "Add"
        };
        if widgets::button(ui, None, label, ButtonKind::Normal).clicked() {
            let draft = panel.draft.clone();
            let emitter = name.clone();
            let editing = panel.editing.take();
            let stage = panel.draft_stage;
            action = Some(Box::new(move |e| {
                let module = parse_module(&draft)?;
                match editing {
                    Some(at) => {
                        let slot = e
                            .emitter_mut(&emitter)
                            .and_then(|em| em.stack_mut(at.stage).get_mut(at.index))
                            .ok_or("the module is gone")?;
                        *slot = module;
                        Ok(())
                    }
                    None => add_module(e, &emitter, module, stage, None).map(|_| ()),
                }
            }));
        }
    });
    if let Some(action) = action {
        let mut changed = panel.effect.clone();
        match action(&mut changed) {
            Ok(()) => panel.effect = changed,
            Err(error) => {
                ui.colored_label(theme::ERROR, error);
            }
        }
    }
}
