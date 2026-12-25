//! The player's performance overlay (Phase 31e).
//!
//! A key the games do not use — F10 unless `[debug] overlay_key` in `ackee.toml` says
//! otherwise — shows, over the game in the UI layer:
//!
//! - the frame time in milliseconds and the frames a second it means; while frames are
//!   generated, that of the frames drawn and that of the frames shown, each as both;
//! - the CPU scopes that took longest in the last frame, and the GPU passes that took longest
//!   in the last frame the GPU has reported (a frame or two behind);
//! - what the renderer drew: its draw counts ([`RenderStats`]);
//! - latency: the engine's own measure, from a frame's input being read to its present, and
//!   beside it the GPU driver's report where the window has a low latency mode (NVIDIA
//!   Reflex, ADR 0126) -- from the simulation's start to the GPU finishing the frame;
//! - the video memory the renderer's allocator holds.
//!
//! Pressed again, it turns to its **audio page** (Phase 83a): the mix as the audio debugger
//! sees it ([`ackee_audio::AudioDebugView::overlay_lines`]): real and virtual voices and what
//! they cost the audio thread, every bus with its volume, ducking and meter, the snapshots
//! playing, and the loudest voices. A third press closes it. While the audio page is open the
//! debugger records its timeline ([`crate::mix_desk::AudioDebugger`]), so the editor's Audio
//! panel or `audio.why_silent` can look back over what was heard.
//!
//! Every number comes from the profiler ([`ackee_core::profile`]) and the renderer's stats, so
//! the overlay shows what a trace would. The profiler is switched on while the overlay is open
//! (and with it the GPU's timestamp queries, which run only while the profiler records) and
//! back off when it closes, unless something else had it on. Only the windowed player inserts
//! [`PerfOverlay`], and the system draws nothing in a headless run, so screenshots, replays and
//! parity runs never see it.

use std::fmt::Write as _;

use ackee_core::profile::{self, FrameRecord, GPU_THREAD};
use ackee_ecs::World;
use ackee_platform::{Input, KeyCode};
use ackee_render::{RenderStats, Renderer};
use ackee_scene::ui::{TextAlign, UiCanvas};

/// What the overlay shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OverlayPage {
    /// Frame times, scopes, draws and video memory.
    #[default]
    Performance,
    /// The mix (Phase 83a).
    Audio,
}

/// Voices the audio page lists, loudest first.
const AUDIO_VOICES: usize = 12;

/// The key that opens the overlay unless the project names another.
pub const DEFAULT_KEY: KeyCode = KeyCode::F10;

/// Scopes listed per track.
const TOP_SCOPES: usize = 5;
/// Frames between refreshes of the text, so that it can be read.
const REFRESH_FRAMES: u32 = 15;
/// Frames between asking the allocator for its report, which walks every block.
const MEMORY_FRAMES: u32 = 60;

/// The performance overlay: present only in the windowed player.
#[derive(Debug, Clone)]
pub struct PerfOverlay {
    /// The key that opens and closes it; `None` for none.
    pub key: Option<KeyCode>,
    pub open: bool,
    /// Which page it shows while open (Phase 83a).
    pub page: OverlayPage,
    /// Whether the profiler was on before the overlay switched it on.
    profiler_was_on: bool,
    /// The frame time, smoothed, in milliseconds.
    smoothed_ms: Option<f64>,
    /// The renderer's counts at the last refresh, and when that was.
    counted: Option<PresentCount>,
    frames: u32,
    memory: Option<VideoMemory>,
    lines: Vec<String>,
}

impl PerfOverlay {
    /// A closed overlay opened by `key`.
    pub fn new(key: Option<KeyCode>) -> Self {
        Self {
            key,
            open: false,
            page: OverlayPage::Performance,
            profiler_was_on: false,
            smoothed_ms: None,
            counted: None,
            frames: 0,
            memory: None,
            lines: Vec::new(),
        }
    }

    /// The lines it showed last.
    pub fn lines(&self) -> &[String] {
        &self.lines
    }
}

impl Default for PerfOverlay {
    fn default() -> Self {
        Self::new(Some(DEFAULT_KEY))
    }
}

/// The key a project's `[debug] overlay_key` names: a key code's name (`F10`, `KeyP`,
/// `Backquote`), or `none` or nothing for no overlay.
pub fn parse_key(name: &str) -> Result<Option<KeyCode>, String> {
    let name = name.trim();
    if name.is_empty() || name.eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    ackee_platform::text_input::key_code_by_name(name)
        .map(Some)
        .ok_or_else(|| format!("`{name}` is not a key code (like F10, KeyP or Backquote)"))
}

/// The video memory the renderer's allocator holds, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoMemory {
    pub allocated: u64,
    pub reserved: u64,
}

/// How many frames a window had shown at a moment, and how many of those were generated.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PresentCount {
    pub at: std::time::Duration,
    pub presented: u64,
    pub generated: u64,
}

impl PresentCount {
    fn of(renderer: &Renderer) -> Self {
        Self {
            at: profile::now(),
            presented: renderer.presented_frames(),
            generated: renderer.generated_frames(),
        }
    }
}

/// The frame times on either side of frame generation, in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GeneratedSample {
    /// From one frame the renderer drew to the next.
    pub rendered_ms: f64,
    /// From one frame the window showed to the next, generated ones included.
    pub displayed_ms: f64,
}

impl GeneratedSample {
    /// What the frames between two counts came to; `None` where none of them was generated.
    pub fn between(before: PresentCount, now: PresentCount) -> Option<Self> {
        let elapsed = now.at.checked_sub(before.at)?.as_secs_f64() * 1000.0;
        let shown = now.presented.checked_sub(before.presented)?;
        let generated = now.generated.checked_sub(before.generated)?;
        let drawn = shown.checked_sub(generated)?;
        (generated > 0 && drawn > 0).then_some(Self {
            rendered_ms: elapsed / drawn as f64,
            displayed_ms: elapsed / shown as f64,
        })
    }
}

/// What the overlay shows, gathered from the profiler and the renderer.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OverlaySample {
    /// The frame time in milliseconds (smoothed by the caller).
    pub frame_ms: Option<f64>,
    /// The two frame times while frames are generated, shown in the place of the one.
    pub generated: Option<GeneratedSample>,
    /// The last frame the profiler finished, for its CPU scopes.
    pub cpu: Option<FrameRecord>,
    /// The last frame with GPU scopes in it.
    pub gpu: Option<FrameRecord>,
    pub stats: Option<RenderStats>,
    pub memory: Option<VideoMemory>,
    /// The window's latency figures, once a frame was presented.
    pub latency: Option<LatencySample>,
}

/// The latency the overlay shows: the engine's own measure, and the driver's report where the
/// window has a low latency mode.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LatencySample {
    pub report: ackee_render::LatencyReport,
    /// The driver's technology by name, where the window has one ("NVIDIA Reflex").
    pub technology: Option<&'static str>,
    /// The mode asked for.
    pub mode: ackee_render::LowLatencyMode,
}

impl LatencySample {
    /// The window's figures now; `None` before its first present.
    pub fn of(renderer: &Renderer) -> Option<Self> {
        let low_latency = renderer.low_latency();
        let report = low_latency.report();
        (report.frame > 0).then(|| Self {
            report,
            technology: low_latency
                .availability()
                .ok()
                .map(|technology| technology.name()),
            mode: low_latency.mode(),
        })
    }

    /// The overlay's line.
    pub fn line(&self) -> String {
        let mut line = format!(
            "Latency {:.2} ms input to present",
            self.report.input_to_present_ms
        );
        if let Some(technology) = self.technology {
            let mode = match self.mode {
                ackee_render::LowLatencyMode::Off => "off",
                ackee_render::LowLatencyMode::On => "on",
                ackee_render::LowLatencyMode::Boost => "on + boost",
            };
            let _ = write!(line, "; {technology} {mode}");
            if let Some(driver) = self.report.driver {
                let _ = write!(
                    line,
                    ": {:.2} ms simulation to GPU done (game {:.2} ms, render {:.2} ms)",
                    driver.total_ms, driver.game_ms, driver.render_ms
                );
            }
        }
        line
    }
}

/// Milliseconds with two places.
fn ms(duration: std::time::Duration) -> String {
    format!("{:.2} ms", duration.as_secs_f64() * 1000.0)
}

/// The longest scopes of `frame` on the CPU (`gpu` false) or the GPU track, by total time.
fn top_scopes(frame: &FrameRecord, gpu: bool) -> Vec<String> {
    let only = FrameRecord {
        scopes: frame
            .scopes
            .iter()
            .filter(|scope| (scope.thread == GPU_THREAD) == gpu && (gpu || scope.depth == 0))
            .cloned()
            .collect(),
        ..frame.clone()
    };
    only.totals()
        .into_iter()
        .take(TOP_SCOPES)
        .map(|(name, total, count)| {
            let name = name.strip_prefix("GPU ").unwrap_or(&name).to_owned();
            if count > 1 {
                format!("{name} {} (x{count})", ms(total))
            } else {
                format!("{name} {}", ms(total))
            }
        })
        .collect()
}

/// The overlay's lines for a sample.
pub fn overlay_lines(sample: &OverlaySample) -> Vec<String> {
    let mut lines = Vec::new();
    let time = |name: &str, ms: f64| format!("{name} {ms:.2} ms ({:.1} fps)", 1000.0 / ms);
    match (sample.generated, sample.frame_ms) {
        (Some(times), _) => {
            lines.push(time("Rendered", times.rendered_ms));
            lines.push(time("Displayed", times.displayed_ms));
        }
        (None, Some(frame_ms)) if frame_ms > 0.0 => lines.push(time("Frame", frame_ms)),
        _ => lines.push("Frame -".to_owned()),
    }
    let track = |label: &str, frame: &Option<FrameRecord>, gpu: bool| {
        let scopes = frame
            .as_ref()
            .map(|frame| top_scopes(frame, gpu))
            .unwrap_or_default();
        if scopes.is_empty() {
            format!("{label} -")
        } else {
            format!("{label} {}", scopes.join(", "))
        }
    };
    lines.push(track("CPU", &sample.cpu, false));
    lines.push(track("GPU", &sample.gpu, true));
    if let Some(stats) = &sample.stats {
        let mut draws = format!(
            "Draws {} forward, {} shadow over {} cascades, {} skinned",
            stats.forward_draws, stats.shadow_draws, stats.shadow_cascades, stats.skinned_draws
        );
        if stats.meshlets > 0 {
            let _ = write!(draws, ", {} meshlets", stats.meshlets);
        }
        let _ = write!(
            draws,
            "; {} meshes in view, {} particles",
            stats.visible, stats.particles
        );
        lines.push(draws);
    }
    if let Some(memory) = sample.memory {
        let gib = |bytes: u64| bytes as f64 / (1u64 << 30) as f64;
        lines.push(format!(
            "Video memory {:.2} GiB allocated ({:.2} GiB reserved)",
            gib(memory.allocated),
            gib(memory.reserved)
        ));
    }
    if let Some(latency) = &sample.latency {
        lines.push(latency.line());
    }
    lines
}

/// The last frame the profiler stored with GPU timings in it.
fn last_gpu_frame() -> Option<FrameRecord> {
    profile::frames()
        .into_iter()
        .rev()
        .take(8)
        .find(|frame| frame.scopes.iter().any(|scope| scope.thread == GPU_THREAD))
}

/// Where a press of the key takes the overlay: closed, the performance page, the audio page,
/// closed again.
pub fn next_page(open: bool, page: OverlayPage) -> (bool, OverlayPage) {
    match (open, page) {
        (false, _) => (true, OverlayPage::Performance),
        (true, OverlayPage::Performance) => (true, OverlayPage::Audio),
        (true, OverlayPage::Audio) => (false, OverlayPage::Performance),
    }
}

/// Opens and closes the overlay on its key and draws it. Runs every frame after gameplay's UI;
/// does nothing without a [`PerfOverlay`] or in a headless run.
pub fn perf_overlay_system(world: &mut World) {
    let Some(mut overlay) = world.resource::<PerfOverlay>().cloned() else {
        return;
    };
    if ackee_render::is_headless(world) {
        return;
    }
    let pressed = overlay.key.is_some_and(|key| {
        world
            .resource::<Input>()
            .is_some_and(|input| input.key_pressed(key))
    });
    if pressed {
        // Closed, then performance, then audio, then closed again.
        let was_audio = overlay.open && overlay.page == OverlayPage::Audio;
        (overlay.open, overlay.page) = next_page(overlay.open, overlay.page);
        overlay.frames = 0;
        let audio_page = overlay.open && overlay.page == OverlayPage::Audio;
        if audio_page != was_audio {
            crate::mix_desk::set_recording(world, audio_page);
        }
        if overlay.open && overlay.page == OverlayPage::Performance {
            // The GPU's timestamps run only while the profiler records.
            overlay.profiler_was_on = profile::is_enabled();
            profile::set_enabled(true);
            overlay.frames = 0;
            overlay.smoothed_ms = None;
            overlay.counted = None;
            overlay.memory = None;
        } else if !overlay.profiler_was_on {
            profile::set_enabled(false);
        }
    }
    if overlay.open {
        let cpu = profile::last_frame();
        if let Some(frame) = &cpu {
            let frame_ms = frame.duration.as_secs_f64() * 1000.0;
            overlay.smoothed_ms = Some(match overlay.smoothed_ms {
                Some(smoothed) => smoothed + (frame_ms - smoothed) * 0.1,
                None => frame_ms,
            });
        }
        if overlay.frames % MEMORY_FRAMES == 0 {
            overlay.memory = world.resource::<Renderer>().and_then(|renderer| {
                renderer
                    .device()
                    .generate_allocator_report()
                    .map(|report| VideoMemory {
                        allocated: report.total_allocated_bytes,
                        reserved: report.total_reserved_bytes,
                    })
            });
        }
        if overlay.page == OverlayPage::Audio {
            if overlay.frames % REFRESH_FRAMES == 0 {
                overlay.lines = crate::mix_desk::debug_view(world, None)
                    .map(|view| view.overlay_lines(AUDIO_VOICES))
                    .unwrap_or_else(|| vec!["Audio -".to_owned()]);
            }
        } else if overlay.frames % REFRESH_FRAMES == 0 {
            let counted = world.resource::<Renderer>().map(PresentCount::of);
            let generated = overlay
                .counted
                .zip(counted)
                .and_then(|(before, now)| GeneratedSample::between(before, now));
            overlay.counted = counted;
            let sample = OverlaySample {
                frame_ms: overlay.smoothed_ms,
                generated,
                cpu,
                gpu: last_gpu_frame(),
                stats: world.resource::<Renderer>().map(Renderer::stats),
                memory: overlay.memory,
                latency: world.resource::<Renderer>().and_then(LatencySample::of),
            };
            overlay.lines = overlay_lines(&sample);
        }
        overlay.frames = overlay.frames.wrapping_add(1);
        draw(world, &overlay.lines);
    }
    world.insert_resource(overlay);
}

/// The overlay's panel, at the top left over everything gameplay drew.
fn draw(world: &mut World, lines: &[String]) {
    let Some(canvas) = world.resource_mut::<UiCanvas>() else {
        return;
    };
    const SIZE: f32 = 15.0;
    const PAD: f32 = 8.0;
    let width = lines
        .iter()
        .map(|line| ackee_scene::ui::text_width(line, SIZE))
        .fold(0.0, f32::max);
    canvas.set_clip(None);
    canvas.rect(
        [
            PAD,
            PAD,
            width + 2.0 * PAD,
            SIZE * lines.len() as f32 + 2.0 * PAD,
        ],
        [0.0, 0.0, 0.0, 0.7],
    );
    for (i, line) in lines.iter().enumerate() {
        canvas.text(
            [2.0 * PAD, 2.0 * PAD + SIZE * i as f32],
            SIZE,
            [0.85, 1.0, 0.85, 1.0],
            TextAlign::Left,
            line.clone(),
        );
    }
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;
    use std::time::Duration;

    use ackee_core::profile::ScopeRecord;

    use super::*;

    fn scope(name: &'static str, thread: u64, micros: u64, depth: u32) -> ScopeRecord {
        ScopeRecord {
            name: Cow::Borrowed(name),
            thread,
            start: Duration::ZERO,
            duration: Duration::from_micros(micros),
            depth,
        }
    }

    #[test]
    fn the_overlay_s_values_come_from_the_profiler_and_the_renderer_s_stats() {
        let cpu = FrameRecord {
            index: 7,
            start: Duration::ZERO,
            duration: Duration::from_micros(16_667),
            scopes: vec![
                scope("scripts", 1, 2_100, 0),
                scope("physics", 1, 3_400, 0),
                scope("broad phase", 1, 3_000, 1),
                scope("render", 1, 6_000, 0),
                scope("GPU forward", GPU_THREAD, 4_000, 0),
            ],
        };
        let gpu = FrameRecord {
            index: 6,
            scopes: vec![
                scope("GPU forward", GPU_THREAD, 4_250, 0),
                scope("GPU shadows", GPU_THREAD, 1_500, 0),
                scope("GPU shadows", GPU_THREAD, 500, 0),
            ],
            ..cpu.clone()
        };
        let stats = RenderStats {
            forward_draws: 120,
            shadow_draws: 40,
            shadow_cascades: 3,
            skinned_draws: 4,
            visible: 150,
            particles: 900,
            ..Default::default()
        };
        let lines = overlay_lines(&OverlaySample {
            frame_ms: Some(cpu.duration.as_secs_f64() * 1000.0),
            generated: None,
            cpu: Some(cpu),
            gpu: Some(gpu),
            stats: Some(stats),
            memory: Some(VideoMemory {
                allocated: 3 << 29,
                reserved: 2 << 30,
            }),
            latency: Some(LatencySample {
                report: ackee_render::LatencyReport {
                    frame: 900,
                    input_to_present_ms: 12.5,
                    sleep_ms: 3.0,
                    driver: Some(ackee_render::low_latency::DriverLatency {
                        frames: 60,
                        frame: 898,
                        total_ms: 9.75,
                        game_ms: 4.0,
                        render_ms: 6.25,
                        ..Default::default()
                    }),
                },
                technology: Some("NVIDIA Reflex"),
                mode: ackee_render::LowLatencyMode::Boost,
            }),
        });
        assert_eq!(
            lines,
            [
                "Frame 16.67 ms (60.0 fps)",
                "CPU render 6.00 ms, physics 3.40 ms, scripts 2.10 ms",
                "GPU forward 4.25 ms, shadows 2.00 ms (x2)",
                "Draws 120 forward, 40 shadow over 3 cascades, 4 skinned; 150 meshes in view, \
                 900 particles",
                "Video memory 1.50 GiB allocated (2.00 GiB reserved)",
                "Latency 12.50 ms input to present; NVIDIA Reflex on + boost: 9.75 ms simulation \
                 to GPU done (game 4.00 ms, render 6.25 ms)",
            ]
        );
    }

    /// Without a driver's mode the line is the engine's own measure alone; with one that has
    /// reported nothing yet, the mode is named.
    #[test]
    fn the_latency_line_says_what_it_has() {
        let report = ackee_render::LatencyReport {
            frame: 3,
            input_to_present_ms: 7.0,
            ..Default::default()
        };
        let mut sample = LatencySample {
            report,
            technology: None,
            mode: ackee_render::LowLatencyMode::On,
        };
        assert_eq!(sample.line(), "Latency 7.00 ms input to present");
        sample.technology = Some("NVIDIA Reflex");
        assert_eq!(
            sample.line(),
            "Latency 7.00 ms input to present; NVIDIA Reflex on"
        );
        sample.mode = ackee_render::LowLatencyMode::Off;
        assert_eq!(
            sample.line(),
            "Latency 7.00 ms input to present; NVIDIA Reflex off"
        );
    }

    /// While frames are generated the frames drawn and the frames shown have a line each; a
    /// stretch without one has the frame time alone.
    #[test]
    fn generated_frames_split_the_frame_time_in_two() {
        let at = |ms, presented, generated| PresentCount {
            at: Duration::from_millis(ms),
            presented,
            generated,
        };
        let sample = |before, now| {
            overlay_lines(&OverlaySample {
                frame_ms: Some(20.0),
                generated: GeneratedSample::between(before, now),
                ..Default::default()
            })
        };
        // 2X: 15 frames drawn in 300 ms, 30 shown.
        assert_eq!(
            sample(at(1_000, 100, 40), at(1_300, 130, 55))[..2],
            [
                "Rendered 20.00 ms (50.0 fps)",
                "Displayed 10.00 ms (100.0 fps)"
            ]
        );
        // 4X: 15 drawn, 60 shown.
        assert_eq!(
            sample(at(1_000, 100, 40), at(1_300, 160, 85))[..2],
            [
                "Rendered 20.00 ms (50.0 fps)",
                "Displayed 5.00 ms (200.0 fps)"
            ]
        );
        for (before, now) in [
            (at(1_000, 100, 40), at(1_300, 115, 40)),
            // Another renderer, whose counts began again.
            (at(1_000, 100, 40), at(1_300, 15, 5)),
        ] {
            assert_eq!(sample(before, now)[0], "Frame 20.00 ms (50.0 fps)");
        }
    }

    #[test]
    fn with_nothing_measured_yet_it_says_so() {
        assert_eq!(
            overlay_lines(&OverlaySample::default()),
            ["Frame -", "CPU -", "GPU -"]
        );
    }

    #[test]
    fn the_key_turns_to_the_audio_page_then_closes() {
        let mut state = (false, OverlayPage::Performance);
        let mut seen = Vec::new();
        for _ in 0..4 {
            state = next_page(state.0, state.1);
            seen.push(state);
        }
        assert_eq!(
            seen,
            [
                (true, OverlayPage::Performance),
                (true, OverlayPage::Audio),
                (false, OverlayPage::Performance),
                (true, OverlayPage::Performance),
            ]
        );
    }

    #[test]
    fn the_key_comes_from_the_project() {
        assert_eq!(parse_key("F10"), Ok(Some(KeyCode::F10)));
        assert_eq!(parse_key("Backquote"), Ok(Some(KeyCode::Backquote)));
        assert_eq!(parse_key("none"), Ok(None));
        assert_eq!(parse_key(""), Ok(None));
        assert!(parse_key("F99").is_err());
    }

    #[test]
    fn a_headless_run_never_draws_it() {
        // A headless world (nothing draws it), and an overlay that was asked to open.
        let mut world = World::new();
        world.insert_resource(UiCanvas::default());
        world.insert_resource(PerfOverlay {
            open: true,
            ..PerfOverlay::default()
        });
        perf_overlay_system(&mut world);
        assert!(world.resource::<UiCanvas>().unwrap().commands.is_empty());
    }
}
