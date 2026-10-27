//! The Particles tab (Phase 41f): an emitter's settings -- a `*.particles.ron` file, or the
//! selected entity's emitter -- with a live preview that plays, pauses, restarts and scrubs
//! along a timeline, the emitter's bounds drawn round it, and its curves and gradients edited
//! with the curve widget. Save writes the file (or Apply the entity) as an undo step.

use std::path::{Path, PathBuf};

use ackee_editor_core::Editor;
use ackee_editor_core::curves;
use ackee_editor_core::particle_editor::ParticlePreview;
use ackee_engine::core::math::Vec3;
use ackee_engine::ecs::Entity;
use ackee_engine::scene::format::ParticlesDesc;
use egui::{Rect, RichText, Sense, Stroke, StrokeKind, vec2};

use crate::app::UiState;
use crate::icons::Icon;
use crate::theme;
use crate::widgets::{self, ButtonKind};

/// Where the settings being edited came from, and so where they go back to.
#[derive(Debug, Clone, PartialEq)]
pub enum ParticleSource {
    File(PathBuf),
    Entity(Entity),
}

/// Which way the preview looks at the emitter.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PreviewAxis {
    /// From the side: x across, y up.
    #[default]
    Side,
    /// From above: x across, z down the picture.
    Top,
}

/// The emitter open in the tab.
#[derive(Debug, Default)]
pub struct ParticlePanel {
    pub source: Option<ParticleSource>,
    /// The settings being edited, and as the file or the entity has them.
    pub desc: ParticlesDesc,
    pub saved: ParticlesDesc,
    pub preview: Option<ParticlePreview>,
    pub axis: PreviewAxis,
    /// The half-size of the world square the preview shows, grown to fit and never shrunk
    /// while the same emitter is open, so the picture does not breathe.
    pub extent: f32,
    /// An effect (`*.fx.ron`, Phase 76) open in the tab in place of a particles file.
    pub effect: Option<crate::effects::EffectPanel>,
}

impl ParticlePanel {
    pub fn is_dirty(&self) -> bool {
        (self.source.is_some() && self.desc != self.saved)
            || self.effect.as_ref().is_some_and(|e| e.is_dirty())
    }

    fn start(&mut self, editor: &Editor, source: ParticleSource, desc: ParticlesDesc) {
        *self = Self {
            preview: Some(editor.particle_preview(&desc)),
            source: Some(source),
            saved: desc.clone(),
            desc,
            axis: self.axis,
            extent: 1.0,
            effect: None,
        };
    }

    /// Opens a particles file.
    pub fn open_file(&mut self, editor: &Editor, path: &Path) -> Result<(), String> {
        let path =
            ackee_project::normalize(path).map_err(|e| format!("`{}`: {e}", path.display()))?;
        if path
            .to_string_lossy()
            .ends_with(ackee_engine::fx::EFFECT_EXTENSION)
        {
            let effect = crate::effects::EffectPanel::open(editor, &path)?;
            *self = Self {
                axis: self.axis,
                effect: Some(effect),
                ..Default::default()
            };
            return Ok(());
        }
        let desc = editor.load_particles_file(&path)?;
        self.start(editor, ParticleSource::File(path), desc);
        Ok(())
    }

    /// Opens an entity's emitter.
    pub fn open_entity(&mut self, editor: &Editor, entity: Entity) -> Result<(), String> {
        let desc = editor
            .description(entity)
            .and_then(|d| d.particles)
            .ok_or_else(|| "the selection has no particles".to_owned())?;
        self.start(editor, ParticleSource::Entity(entity), desc);
        Ok(())
    }

    /// Writes the settings back where they came from, as an undo step.
    pub fn save(&mut self, editor: &mut Editor) -> Result<(), String> {
        match &self.source {
            Some(ParticleSource::File(path)) => editor.save_particles_file(path, &self.desc)?,
            Some(ParticleSource::Entity(entity)) => editor.set_particles(*entity, &self.desc)?,
            None => return Err("no particles open".to_owned()),
        }
        self.saved = self.desc.clone();
        Ok(())
    }

    /// Moves the preview on by `delta` seconds with the settings as they are now.
    pub fn advance(&mut self, delta: f32) {
        if let Some(preview) = &mut self.preview {
            preview.set_desc(&self.desc);
            preview.advance(delta);
        }
    }
}

pub fn show(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    if state.particles.effect.is_some() {
        crate::effects::show(ui, editor, state);
        return;
    }
    let Some(source) = state.particles.source.clone() else {
        widgets::empty_state(
            ui,
            Icon::Spark,
            "No particles open",
            "Double-click a .particles.ron file in the Content panel, right-click a folder \
             there for New Particles, or edit the selected entity's emitter.",
        );
        let selected = editor
            .selection()
            .filter(|&e| editor.description(e).is_some_and(|d| d.particles.is_some()));
        if let Some(entity) = selected {
            ui.vertical_centered(|ui| {
                if widgets::button(
                    ui,
                    Some(Icon::Spark),
                    "Edit Selection's Particles",
                    ButtonKind::Normal,
                )
                .clicked()
                {
                    let result = state.particles.open_entity(editor, entity);
                    state.report(result);
                }
            });
        }
        return;
    };
    let name = match &source {
        ParticleSource::File(path) => path
            .strip_prefix(editor.asset_root())
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/"),
        ParticleSource::Entity(entity) => editor
            .description(*entity)
            .and_then(|d| d.name)
            .unwrap_or_else(|| "Entity".to_owned()),
    };
    // The clock runs while the tab is drawn.
    let delta = ui.input(|i| i.stable_dt).min(0.1);
    state.particles.advance(delta);
    if state.particles.preview.as_ref().is_some_and(|p| p.playing) {
        ui.ctx().request_repaint();
    }

    let dirty = state.particles.is_dirty();
    ui.horizontal(|ui| {
        widgets::icon(ui, Icon::Spark, theme::ACCENT);
        ui.label(RichText::new(&name).monospace().strong());
        if dirty {
            widgets::dot(ui, theme::ACCENT);
        }
    });
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        let editing = editor.is_editing();
        let label = match source {
            ParticleSource::File(_) => "Save",
            ParticleSource::Entity(_) => "Apply",
        };
        if ui
            .add_enabled_ui(dirty && editing, |ui| {
                widgets::button(ui, Some(Icon::File), label, ButtonKind::Accent)
            })
            .inner
            .on_hover_text("Write the settings back (an undo step)")
            .clicked()
        {
            let result = state.particles.save(editor);
            if state.report(result).is_some() {
                state.notify(format!("Saved {name}"));
            }
        }
        if ui
            .add_enabled_ui(dirty, |ui| {
                widgets::button(ui, Some(Icon::Undo), "Revert", ButtonKind::Normal)
            })
            .inner
            .clicked()
        {
            state.particles.desc = state.particles.saved.clone();
        }
        if widgets::button(ui, Some(Icon::Close), "Close", ButtonKind::Normal).clicked() {
            state.particles = ParticlePanel {
                axis: state.particles.axis,
                ..Default::default()
            };
        }
    });
    if state.particles.source.is_none() {
        return;
    }
    ui.add_space(6.0);
    preview(ui, &mut state.particles);
    ui.add_space(6.0);
    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            fields(ui, &mut state.particles.desc, editor.asset_root());
        });
}

/// The preview, its transport and its timeline.
fn preview(ui: &mut egui::Ui, panel: &mut ParticlePanel) {
    let Some(preview) = &mut panel.preview else {
        return;
    };
    let side = ui.available_width().clamp(160.0, 360.0);
    let (rect, _) = ui.allocate_exact_size(vec2(side, side * 0.75), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 6.0, theme::INSET);
    let flat = |p: Vec3| match panel.axis {
        PreviewAxis::Side => (p.x, p.y),
        PreviewAxis::Top => (p.x, -p.z),
    };
    let bounds = preview.bounds();
    if let Some((min, max)) = bounds {
        let reach = [min.x, min.y, min.z, max.x, max.y, max.z]
            .iter()
            .fold(0.0f32, |r, v| r.max(v.abs()));
        panel.extent = panel.extent.max(reach * 1.1);
    }
    let scale = rect.height().min(rect.width()) * 0.5 / panel.extent.max(0.1);
    let to_screen = |p: Vec3| {
        let (x, y) = flat(p);
        rect.center() + vec2(x * scale, -y * scale)
    };
    // The ground and the emitter.
    painter.hline(
        rect.x_range(),
        to_screen(Vec3::ZERO).y,
        Stroke::new(1.0, theme::LINE_SOFT),
    );
    painter.circle_stroke(
        to_screen(Vec3::ZERO),
        3.0,
        Stroke::new(1.0, theme::TEXT_TERTIARY),
    );
    // Back to front from the side the preview looks from.
    let mut particles = preview.particles();
    match panel.axis {
        PreviewAxis::Side => particles.sort_by(|a, b| a.position.z.total_cmp(&b.position.z)),
        PreviewAxis::Top => particles.sort_by(|a, b| a.position.y.total_cmp(&b.position.y)),
    }
    for p in &particles {
        painter.circle_filled(
            to_screen(p.position),
            (p.size * 0.5 * scale).max(1.0),
            crate::curve_widget::display_color(p.color),
        );
    }
    // The emitter's bounds, which is what the rooms cull it by.
    if let Some((min, max)) = bounds {
        let (a, b) = (to_screen(min), to_screen(max));
        painter.rect_stroke(
            Rect::from_two_pos(a, b),
            0.0,
            Stroke::new(1.0, theme::ACCENT_LINE),
            StrokeKind::Middle,
        );
    }
    painter.text(
        rect.left_top() + vec2(6.0, 4.0),
        egui::Align2::LEFT_TOP,
        format!("{} particles", preview.count()),
        egui::FontId::proportional(11.0),
        theme::TEXT_TERTIARY,
    );

    // Transport and timeline.
    ui.horizontal(|ui| {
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
        widgets::segmented(
            ui,
            &mut panel.axis,
            &[(PreviewAxis::Side, "Side"), (PreviewAxis::Top, "Top")],
        );
    });
    let mut at = preview.time();
    let end = preview.timeline();
    let response = ui.add(
        egui::Slider::new(&mut at, 0.0..=end)
            .suffix(" s")
            .fixed_decimals(2)
            .text("time"),
    );
    if response.changed() {
        preview.playing = false;
        preview.seek(at);
    }
}

/// The emitter's settings: every reflected field, then each curve and gradient with the
/// curve widget (switched on as the straight line it replaces, so turning one on changes
/// nothing).
fn fields(ui: &mut egui::Ui, desc: &mut ParticlesDesc, root: &Path) {
    const CURVES: [&str; 7] = [
        "size_curve",
        "color_gradient",
        "alpha_curve",
        "speed_curve",
        "drag_curve",
        "rotation_curve",
        "trail",
    ];
    crate::inspector::reflected_ui_except(ui, "particles editor", desc, root, &CURVES);
    ui.separator();
    let [size_start, size_end] = desc.size;
    let (start, end) = (desc.color_start, desc.color_end);
    curve_row(ui, "Size over life", &mut desc.size_curve, || {
        curves::line(size_start, size_end)
    });
    gradient_row(ui, "Colour over life", &mut desc.color_gradient, || {
        curves::color_line(start, end)
    });
    curve_row(ui, "Alpha over life", &mut desc.alpha_curve, || {
        curves::line(1.0, 1.0)
    });
    curve_row(ui, "Speed over life", &mut desc.speed_curve, || {
        curves::line(1.0, 1.0)
    });
    curve_row(ui, "Drag over life", &mut desc.drag_curve, || {
        curves::line(1.0, 1.0)
    });
    curve_row(
        ui,
        "Turn over life (degrees)",
        &mut desc.rotation_curve,
        || curves::line(0.0, 0.0),
    );
    ui.separator();
    let mut trail = desc.trail.is_some();
    if ui.checkbox(&mut trail, "Trail").changed() {
        desc.trail = trail.then(Default::default);
    }
    if let Some(trail) = &mut desc.trail {
        crate::inspector::reflected_ui_except(
            ui,
            "particles editor trail",
            trail,
            root,
            &["width_curve", "color_gradient", "alpha_curve"],
        );
        let [w0, w1] = trail.width;
        let (c0, c1) = (trail.color_start, trail.color_end);
        curve_row(ui, "Width along the trail", &mut trail.width_curve, || {
            curves::line(w0, w1)
        });
        gradient_row(
            ui,
            "Colour along the trail",
            &mut trail.color_gradient,
            || curves::color_line(c0, c1),
        );
        curve_row(ui, "Alpha along the trail", &mut trail.alpha_curve, || {
            curves::line(1.0, 1.0)
        });
    }
}

fn curve_row(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut Option<ackee_engine::scene::format::CurveDesc>,
    start: impl FnOnce() -> ackee_engine::scene::format::CurveDesc,
) {
    let mut on = value.is_some();
    if ui.checkbox(&mut on, label).changed() {
        *value = on.then(start);
    }
    if let Some(curve) = value {
        crate::curve_widget::curve(ui, ("particle curve", label), curve);
    }
}

fn gradient_row(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut Option<ackee_engine::scene::format::GradientDesc>,
    start: impl FnOnce() -> ackee_engine::scene::format::GradientDesc,
) {
    let mut on = value.is_some();
    if ui.checkbox(&mut on, label).changed() {
        *value = on.then(start);
    }
    if let Some(gradient) = value {
        crate::curve_widget::gradient(ui, ("particle gradient", label), gradient);
    }
}
