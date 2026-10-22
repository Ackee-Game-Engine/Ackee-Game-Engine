//! The profiler panel: frame times and where the last frame's time went, and (Phase 38d)
//! the time each graph node takes while playing.

use std::time::Duration;

use ackee_engine::core::profile;
use egui::{Color32, RichText, Stroke};

use crate::app::UiState;
use crate::icons::Icon;
use crate::theme;
use crate::widgets::{self, ButtonKind};

pub fn show(ui: &mut egui::Ui, editor: &mut ackee_editor_core::Editor, state: &mut UiState) {
    graph_nodes(ui, editor, state);
    memory(ui, editor, state);
    let attached = attach(ui, state);
    let mut recording = profile::is_enabled();
    let label = if recording { "Recording" } else { "Record" };
    ui.horizontal(|ui| {
        let kind = if recording {
            ButtonKind::Solid(theme::STOP, egui::Color32::WHITE)
        } else {
            ButtonKind::Normal
        };
        if widgets::button(ui, Some(Icon::Chart), label, kind)
            .on_hover_text(
                "Time every frame (engine systems, scripts per component type, render passes)",
            )
            .clicked()
        {
            recording = !recording;
            profile::set_enabled(recording);
            // Counting from launch keeps counting whether or not frames are recorded.
            if !state.prefs.count_memory {
                ackee_engine::core::memory::set_enabled(recording);
            }
        }
        if widgets::icon_button(ui, Icon::Trash, "Clear the captured frames").clicked() {
            profile::clear();
        }
        if widgets::button(ui, None, "Save Chrome trace", ButtonKind::Quiet)
            .on_hover_text("Open the file in chrome://tracing or ui.perfetto.dev")
            .clicked()
        {
            let path = std::env::temp_dir().join("ackee_profile.json");
            match profile::write_chrome_trace(&path) {
                Ok(()) => state.notify(format!("Saved {}", path.display())),
                Err(error) => state.error(format!("cannot save the trace: {error}")),
            }
        }
    });
    ui.add_space(2.0);

    // A player's stream, while attached; the editor's own frames otherwise.
    let (frames, names) = match &attached {
        Some((frames, names)) => (frames.clone(), names.clone()),
        None => (profile::frames(), profile::thread_names()),
    };
    if frames.is_empty() {
        widgets::empty_state(
            ui,
            Icon::Chart,
            "No frames captured",
            "Press Record, then play or move the camera, to see where each frame's time goes.",
        );
        return;
    }

    // Frame time graph: one bar per frame, with 16.7 ms and 33.3 ms guides.
    let height = 80.0;
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), height),
        egui::Sense::hover(),
    );
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 2.0, theme::INSET);
    let scale_ms = 50.0;
    let y_for = |ms: f32| rect.bottom() - (ms / scale_ms).min(1.0) * rect.height();
    for (ms, label) in [(16.7, "60 fps"), (33.3, "30 fps")] {
        let y = y_for(ms);
        painter.line_segment(
            [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
            Stroke::new(1.0, Color32::from_white_alpha(40)),
        );
        painter.text(
            egui::pos2(rect.left() + 4.0, y - 2.0),
            egui::Align2::LEFT_BOTTOM,
            label,
            egui::FontId::proportional(10.0),
            Color32::from_white_alpha(90),
        );
    }
    let visible = frames.len().min(rect.width().max(1.0) as usize / 3);
    let bar = rect.width() / visible.max(1) as f32;
    for (i, frame) in frames[frames.len() - visible..].iter().enumerate() {
        let ms = frame.duration.as_secs_f32() * 1000.0;
        let color = if ms > 33.3 {
            theme::ERROR
        } else if ms > 16.7 {
            theme::WARNING
        } else {
            theme::OK
        };
        let x = rect.left() + i as f32 * bar;
        painter.rect_filled(
            egui::Rect::from_min_max(
                egui::pos2(x, y_for(ms)),
                egui::pos2(x + bar.max(1.0) - 1.0, rect.bottom()),
            ),
            0.0,
            color,
        );
    }

    let last = frames.last().expect("not empty");
    let average = frames.iter().map(|f| f.duration).sum::<Duration>()
        / u32::try_from(frames.len()).unwrap_or(u32::MAX);
    ui.label(format!(
        "Last frame {:.2} ms, average {:.2} ms over {} frames",
        last.duration.as_secs_f64() * 1000.0,
        average.as_secs_f64() * 1000.0,
        frames.len()
    ));
    ui.separator();

    // GPU timings arrive a frame or two after their frame, so they come from the newest frame
    // that has them.
    let is_gpu = |scope: &profile::ScopeRecord| scope.thread == profile::GPU_THREAD;
    let gpu_frame = frames.iter().rev().find(|f| f.scopes.iter().any(is_gpu));

    // One table per thread. With the engine on one thread this is the single "Scope" table it
    // has always been; with the pool running, each worker gets its own, named as the Chrome
    // trace names it.
    let mut threads: Vec<u64> = last
        .scopes
        .iter()
        .filter(|s| !is_gpu(s))
        .map(|s| s.thread)
        .collect();
    threads.sort_unstable();
    threads.dedup();
    let one_thread = threads.len() <= 1;
    let tracks: Vec<(String, Vec<_>)> = threads
        .iter()
        .map(|&thread| {
            let heading = if one_thread {
                "Scope".to_owned()
            } else {
                match names.iter().find(|(id, _)| *id == thread) {
                    Some((_, name)) => name.clone(),
                    None => format!("Thread {thread}"),
                }
            };
            let rows = totals(
                last.scopes
                    .iter()
                    .filter(|s| !is_gpu(s) && s.thread == thread),
            );
            (heading, rows)
        })
        .collect();

    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            let frame_time = last.duration;
            for (i, (heading, rows)) in tracks.iter().enumerate() {
                if i > 0 {
                    ui.add_space(8.0);
                }
                scope_table(ui, &format!("profile_totals_{i}"), heading, rows, frame_time, theme::BLUE);
            }
            match gpu_frame {
                Some(frame) => {
                    ui.add_space(8.0);
                    let rows = totals(frame.scopes.iter().filter(|s| is_gpu(s)));
                    let label = format!("GPU pass (frame {})", frame.index);
                    scope_table(ui, "profile_gpu_totals", &label, &rows, frame.duration, theme::OK);
                }
                None => {
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new("No GPU timings: the GPU has no timestamp queries, or none have arrived yet.")
                            .weak(),
                    );
                }
            }
        });
}

/// Total time and count per scope name, largest first.
fn totals<'a>(
    scopes: impl Iterator<Item = &'a profile::ScopeRecord>,
) -> Vec<(std::borrow::Cow<'static, str>, Duration, u32)> {
    let mut rows: Vec<(std::borrow::Cow<'static, str>, Duration, u32)> = Vec::new();
    for scope in scopes {
        match rows.iter_mut().find(|(name, _, _)| *name == scope.name) {
            Some((_, total, count)) => {
                *total += scope.duration;
                *count += 1;
            }
            None => rows.push((scope.name.clone(), scope.duration, 1)),
        }
    }
    rows.sort_by_key(|row| std::cmp::Reverse(row.1));
    rows
}

/// A table of scopes with a bar for each one's share of `frame_time`.
fn scope_table(
    ui: &mut egui::Ui,
    id: &str,
    heading: &str,
    rows: &[(std::borrow::Cow<'static, str>, Duration, u32)],
    frame_time: Duration,
    color: Color32,
) {
    egui::Grid::new(id)
        .num_columns(3)
        .striped(true)
        .show(ui, |ui| {
            ui.label(RichText::new(heading).strong());
            ui.label(RichText::new("Time").strong());
            ui.label(RichText::new("Calls").strong());
            ui.end_row();
            let frame_ms = frame_time.as_secs_f32().max(1e-6);
            for (name, total, calls) in rows {
                let share = total.as_secs_f32() / frame_ms;
                ui.horizontal(|ui| {
                    let (bar, _) =
                        ui.allocate_exact_size(egui::vec2(60.0, 10.0), egui::Sense::hover());
                    ui.painter().rect_filled(bar, 1.0, theme::LINE);
                    ui.painter().rect_filled(
                        egui::Rect::from_min_size(bar.min, egui::vec2(60.0 * share.min(1.0), 10.0)),
                        1.0,
                        color,
                    );
                    ui.label(name.as_ref());
                });
                ui.label(format!("{:.3} ms", total.as_secs_f64() * 1000.0));
                ui.label(calls.to_string());
                ui.end_row();
            }
        });
}

/// How many of the slowest graph nodes are listed.
const GRAPH_NODES: usize = 25;

/// Each graph node's runs and time while profiling is on, slowest first; a row goes to the
/// node.
/// The player the Profiler is attached to (Phase 47d).
static CLIENT: std::sync::Mutex<Option<ackee_engine::profile_stream::ProfileClient>> =
    std::sync::Mutex::new(None);

type Frames = (Vec<profile::FrameRecord>, Vec<(u64, String)>);

/// Attaching to a running player's profiler stream: its frames while attached.
fn attach(ui: &mut egui::Ui, state: &mut UiState) -> Option<Frames> {
    use ackee_engine::profile_stream::ProfileClient;
    let mut client = CLIENT.lock().unwrap_or_else(|e| e.into_inner());
    let port_id = egui::Id::new("profile stream port");
    let mut port: String = ui
        .data(|d| d.get_temp(port_id))
        .unwrap_or_else(|| "7878".to_owned());
    ui.horizontal(|ui| match client.as_ref() {
        Some(attached) => {
            let status = match attached.connected() {
                Ok(true) => format!("Attached to the player on {}", attached.address()),
                Ok(false) => format!("The player on {} has finished", attached.address()),
                Err(error) => format!("Lost the player: {error}"),
            };
            ui.label(status);
            if ui.button("Detach").clicked() {
                *client = None;
            }
        }
        None => {
            ui.label("Player port");
            ui.add(egui::TextEdit::singleline(&mut port).desired_width(60.0));
            if ui
                .button("Attach")
                .on_hover_text("A player started with --profile-port PORT")
                .clicked()
            {
                match port.trim().parse::<u16>() {
                    Ok(number) => match ProfileClient::connect(number) {
                        Ok(connected) => *client = Some(connected),
                        Err(error) => state.error(error),
                    },
                    Err(_) => state.error(format!("`{port}` is not a port")),
                }
            }
        }
    });
    ui.data_mut(|d| d.insert_temp(port_id, port));
    client
        .as_ref()
        .map(|attached| (attached.frames(), attached.thread_names()))
}

/// CPU memory by tag, video memory by kind and by asset, the driver's own figures, and the
/// texture budget (Phase 47b).
fn memory(ui: &mut egui::Ui, editor: &ackee_editor_core::Editor, state: &mut UiState) {
    use ackee_engine::core::memory::OVERFLOW_TAG;
    use ackee_engine::memory_report::{self, mib};
    egui::CollapsingHeader::new("Memory")
        .id_salt("profile memory")
        .default_open(false)
        .show(ui, |ui| {
            if ui
                .checkbox(&mut state.prefs.count_memory, "Count CPU allocations from launch")
                .on_hover_text(
                    "Count by tag from the moment the project opens (or start the editor with \
                     --count-memory to count its loading too), not only while recording. \
                     Counting costs about 17 ns an allocation.",
                )
                .changed()
                && state.prefs.count_memory
            {
                ackee_engine::core::memory::set_enabled(true);
            }
            let snapshot = memory_report::capture(editor.world());
            let cpu = &snapshot.cpu;
            if !cpu.enabled {
                ui.label(
                    RichText::new(
                        "CPU allocations are counted while recording, or from launch: press \
                         Record or tick the box above.",
                    )
                    .weak(),
                );
            }
            let row = |ui: &mut egui::Ui, name: &str, bytes: u64| {
                ui.label(name);
                ui.label(format!("{:.2} MiB", mib(bytes)));
                ui.end_row();
            };
            if cpu.enabled || cpu.tags.iter().any(|t| t.allocations > 0) {
                ui.label(RichText::new("CPU, by tag").strong());
                egui::Grid::new("memory cpu").striped(true).num_columns(4).show(ui, |ui| {
                    let mut tags = cpu.tags.clone();
                    tags.sort_by_key(|t| std::cmp::Reverse(t.live_bytes));
                    for tag in tags {
                        ui.label(tag.name);
                        ui.label(format!("{:.2} MiB", tag.live_bytes as f64 / f64::from(1u32 << 20)));
                        ui.label(format!("{} blocks", tag.live_allocations));
                        ui.label(format!("{} made", tag.allocations));
                        ui.end_row();
                    }
                });
                // Blocks past the ledger's limit are counted here and in no tag's live
                // figures: say so, or the shortfall is invisible.
                if let Some(overflow) = cpu.tag(OVERFLOW_TAG).filter(|t| t.allocations > 0) {
                    ui.label(
                        RichText::new(format!(
                            "{} blocks went past the ledger's limit of {}: they are counted as \
                             `{OVERFLOW_TAG}` and are missing from every tag's live figures, so \
                             the tags read short.",
                            overflow.allocations,
                            ackee_engine::core::memory::block_limit()
                        ))
                        .color(theme::WARNING),
                    );
                }
            }
            let Some(gpu) = &snapshot.gpu else {
                return;
            };
            ui.label(RichText::new("Video memory the renderer counts").strong());
            egui::Grid::new("memory gpu").striped(true).num_columns(2).show(ui, |ui| {
                for (kind, bytes) in gpu.kinds() {
                    row(ui, kind, bytes);
                }
            });
            match &gpu.allocator {
                Some(allocator) => {
                    ui.label(RichText::new("Every GPU allocation, by kind").strong())
                        .on_hover_text(
                            "The GPU allocator's live allocations, filed by the label the \
                             renderer gave each texture and buffer",
                        );
                    egui::Grid::new("memory allocator").striped(true).num_columns(2).show(ui, |ui| {
                        for kind in allocator.kinds.iter().filter(|k| k.bytes > 0) {
                            let label = ui.label(kind.kind);
                            if !kind.largest.is_empty() {
                                let largest: Vec<String> = kind
                                    .largest
                                    .iter()
                                    .map(|(name, bytes)| format!("{name}: {:.2} MiB", mib(*bytes)))
                                    .collect();
                                label.on_hover_text(largest.join("\n"));
                            }
                            ui.label(format!(
                                "{:.2} MiB in {} allocations",
                                mib(kind.bytes),
                                kind.allocations
                            ));
                            ui.end_row();
                        }
                        row(ui, "allocated", allocator.allocated);
                        row(ui, "reserved in blocks", allocator.reserved);
                    });
                }
                None => {
                    ui.label(
                        RichText::new("This backend's allocator keeps no report of its allocations.")
                            .weak(),
                    );
                }
            }
            match &gpu.device {
                Some(device) => {
                    ui.label(
                        RichText::new(format!(
                            "The driver: {:.0} of {:.0} MiB of the GPU's memory in use, {:.0} MiB of \
                             system memory",
                            mib(device.local_usage),
                            mib(device.local_budget),
                            mib(device.non_local_usage)
                        ))
                        .strong(),
                    )
                    .on_hover_text(format!(
                        "From {}. The whole editor's use, not only the scene's.",
                        device.source
                    ));
                }
                None => {
                    ui.label(RichText::new("The driver's own figures can't be asked for here.").weak());
                }
            }
            let s = &gpu.streaming;
            if s.active {
                let over = s.committed_bytes > s.budget_bytes;
                let text = format!(
                    "Texture budget: {:.0} of {:.0} MiB committed, {:.0} resident; {} streamed, {} evictions{}",
                    mib(s.committed_bytes),
                    mib(s.budget_bytes),
                    mib(s.resident_bytes),
                    s.streamed_textures,
                    s.evictions,
                    if s.settled { "" } else { ", settling" }
                );
                ui.label(if over { RichText::new(text).color(theme::STOP) } else { RichText::new(text) });
            } else {
                ui.label(RichText::new("Texture streaming is off (no budget).").weak());
            }
            for (title, list) in [("Textures", &snapshot.textures), ("Meshes", &snapshot.meshes)] {
                egui::CollapsingHeader::new(format!("{title} by asset ({})", list.len()))
                    .id_salt(("memory assets", title))
                    .show(ui, |ui| {
                        egui::Grid::new(("memory asset grid", title)).striped(true).num_columns(2).show(ui, |ui| {
                            for asset in list.iter().take(200) {
                                row(ui, &asset.asset, asset.bytes);
                            }
                        });
                    });
            }
        });
}

fn graph_nodes(ui: &mut egui::Ui, editor: &mut ackee_editor_core::Editor, state: &mut UiState) {
    let mut on = editor.graph_profiling();
    egui::CollapsingHeader::new("Graph nodes")
        .id_salt("profile graph nodes")
        .default_open(on)
        .show(ui, |ui| {
            if ui
                .checkbox(&mut on, "Time each node while playing")
                .on_hover_text("From a node's start to the next node's, so its pure inputs count as its own. Turning it on starts the counts over.")
                .changed()
            {
                editor.set_graph_profiling(on);
            }
            if !on {
                return;
            }
            let times = editor.graph_node_times();
            if times.is_empty() {
                ui.label(RichText::new("No graph has run since profiling started.").weak());
                return;
            }
            egui::Grid::new("profile graph node grid")
                .striped(true)
                .num_columns(4)
                .show(ui, |ui| {
                    ui.label(RichText::new("Node").strong());
                    ui.label(RichText::new("Runs").strong());
                    ui.label(RichText::new("Total").strong());
                    ui.label(RichText::new("Each").strong());
                    ui.end_row();
                    for (graph, section, node, time) in times.into_iter().take(GRAPH_NODES) {
                        let title = state
                            .graphs
                            .node_title(editor, &graph, &section, node)
                            .unwrap_or_else(|| format!("node {}", node.0));
                        let short = graph.rsplit('.').next().unwrap_or(&graph).to_owned();
                        if ui
                            .link(format!("{title} ({short})"))
                            .on_hover_text(ackee_editor_core::graph_editor::section_name(&section))
                            .clicked()
                        {
                            state.pending = Some(crate::app::PendingAction::ShowGraphNode {
                                graph: graph.clone(),
                                section: section.clone(),
                                node,
                            });
                        }
                        ui.label(time.runs.to_string());
                        ui.label(format!("{:.3} ms", time.seconds * 1e3));
                        let each = time.seconds / time.runs.max(1) as f64;
                        ui.label(format!("{:.2} µs", each * 1e6));
                        ui.end_row();
                    }
                });
        });
}
