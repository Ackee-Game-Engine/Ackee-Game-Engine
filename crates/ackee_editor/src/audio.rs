//! The Audio panel (Phase 83a): the audio debugger. Real and virtual voices with what each costs
//! the audio thread, buses with their meters, ducking and snapshots, the occlusion rays, and
//! why a sound is not heard, live or scrubbed back over the run.

use ackee_editor_core::Editor;
use ackee_editor_core::audio_debugger::AudioScrub;
use egui::{Color32, RichText};

use crate::app::UiState;
use crate::theme;

/// What the panel keeps between frames.
#[derive(Debug, Clone, Default)]
pub struct AudioPanel {
    pub scrub: AudioScrub,
    pub query: String,
    pub answer: Option<Vec<String>>,
}

/// A meter's width for a level in dBFS: -60 empty, 0 full.
fn meter_fraction(db: f32) -> f32 {
    ((db + 60.0) / 60.0).clamp(0.0, 1.0)
}

pub fn show(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    // The panel open is what keeps the timeline recording.
    if !editor.audio_recording() {
        editor.set_audio_recording(true);
    }
    let panel = &mut state.audio;
    ui.horizontal(|ui| {
        let mut live = panel.scrub == AudioScrub::Live;
        if ui.checkbox(&mut live, "Live").changed() {
            panel.scrub = if live {
                AudioScrub::Live
            } else {
                AudioScrub::Frame(editor.audio_timeline_range().map_or(0, |r| r.1))
            };
        }
        if let (AudioScrub::Frame(frame), Some((first, last))) =
            (&mut panel.scrub, editor.audio_timeline_range())
        {
            ui.add(egui::Slider::new(frame, first..=last).text("frame"));
        } else if let Some((first, last)) = editor.audio_timeline_range() {
            ui.label(format!("timeline frames {first} to {last}"));
        }
    });
    let Some(view) = editor.audio_view(panel.scrub) else {
        ui.label(
            "No audio in this world (play the scene, or scrub to a frame the timeline holds).",
        );
        return;
    };
    ui.label(
        RichText::new(format!(
            "Frame {}: {} real, {} virtual voices, {:.2} ms of the audio thread a second ({:.3} ms a 60 fps frame){}{}",
            view.frame,
            view.real_count(),
            view.virtual_count(),
            view.cost_us() / 1_000.0,
            view.cost_us() / 60_000.0,
            if view.hrtf { ", binaural" } else { "" },
            if view.device { "" } else { ", no device (recorded, not heard)" },
        ))
        .strong(),
    );

    ui.horizontal(|ui| {
        ui.label("Why is it silent?");
        let response = ui.text_edit_singleline(&mut panel.query);
        let asked = ui.button("Ask").clicked()
            || (response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
        if asked && !panel.query.trim().is_empty() {
            let diagnosis = ackee_engine::audio::why_silent(&view, &panel.query);
            let mut lines = Vec::new();
            if let Some(voice) = &diagnosis.voice {
                lines.push(format!(
                    "#{} {} on {}: {}",
                    voice.handle,
                    voice.path,
                    voice.bus,
                    if diagnosis.heard {
                        "heard"
                    } else {
                        "not heard"
                    }
                ));
            }
            lines.extend(
                diagnosis
                    .reasons
                    .iter()
                    .map(|r| format!("- {}", r.message())),
            );
            panel.answer = Some(lines);
        }
    });
    if let Some(answer) = &panel.answer {
        for line in answer {
            ui.label(line);
        }
    }
    ui.separator();

    egui::CollapsingHeader::new("Buses")
        .default_open(true)
        .show(ui, |ui| {
            egui::Grid::new("audio_buses")
                .num_columns(6)
                .striped(true)
                .show(ui, |ui| {
                    for head in ["Bus", "Volume", "Duck", "Meter", "Voices", ""] {
                        ui.label(RichText::new(head).strong());
                    }
                    ui.end_row();
                    for bus in &view.buses {
                        ui.label(bus.bus.to_string());
                        ui.label(format!("{:.2} (x{:.2})", bus.mixed, bus.chain));
                        ui.label(format!("{:.1} dB", bus.duck_db));
                        match bus.level_db {
                            Some(db) => {
                                ui.add(
                                    egui::ProgressBar::new(meter_fraction(db))
                                        .desired_width(120.0)
                                        .text(format!("{db:.1} dBFS")),
                                );
                            }
                            None => {
                                ui.label("-");
                            }
                        }
                        ui.label(bus.voices.to_string());
                        if bus.muted() {
                            ui.colored_label(theme::WARNING, "muted");
                        } else {
                            ui.label("");
                        }
                        ui.end_row();
                    }
                });
        });

    if !view.snapshots.is_empty() {
        egui::CollapsingHeader::new("Snapshots")
            .default_open(true)
            .show(ui, |ui| {
                for (name, weight) in &view.snapshots {
                    ui.add(egui::ProgressBar::new(*weight).text(format!("{name} {weight:.2}")));
                }
            });
    }

    egui::CollapsingHeader::new(format!("Voices ({})", view.voices.len()))
        .default_open(true)
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .max_height(320.0)
                .show(ui, |ui| {
                    egui::Grid::new("audio_voices")
                        .num_columns(8)
                        .striped(true)
                        .show(ui, |ui| {
                            for head in [
                                "#", "Kind", "File", "Bus", "State", "Heard", "Distance", "Cost",
                            ] {
                                ui.label(RichText::new(head).strong());
                            }
                            ui.end_row();
                            let mut voices: Vec<_> = view.voices.iter().collect();
                            voices.sort_by(|a, b| b.heard_db.total_cmp(&a.heard_db));
                            for voice in voices {
                                ui.label(voice.handle.to_string());
                                ui.label(voice.kind.name());
                                ui.label(&voice.path);
                                ui.label(voice.bus.to_string());
                                if voice.real {
                                    ui.label("real");
                                } else {
                                    ui.colored_label(Color32::GRAY, "virtual");
                                }
                                let mut heard = format!("{:.1} dB", voice.heard_db);
                                if voice.occlusion > 0.0 {
                                    heard += &format!(", occl {:.0}%", voice.occlusion * 100.0);
                                }
                                if voice.low_pass < 20_000.0 {
                                    heard += &format!(", lp {:.0} Hz", voice.low_pass);
                                }
                                ui.label(heard);
                                match (voice.distance, voice.max_distance) {
                                    (Some(d), Some(max)) => {
                                        ui.label(format!("{d:.1} / {max:.0} m"))
                                    }
                                    _ => ui.label("-"),
                                };
                                ui.label(format!("{:.2} ms/s", voice.cost_us / 1_000.0));
                                ui.end_row();
                            }
                        });
                });
        });

    if !view.rays.is_empty() {
        egui::CollapsingHeader::new(format!("Occlusion rays ({})", view.rays.len())).show(
            ui,
            |ui| {
                for ray in &view.rays {
                    ui.label(format!(
                        "#{} to ({:.1}, {:.1}, {:.1}): {:.0}% in the way",
                        ray.handle,
                        ray.to.x,
                        ray.to.y,
                        ray.to.z,
                        ray.occlusion * 100.0
                    ));
                }
            },
        );
    }
}
