//! ABI 1.51 engine functions (ADR 0126): the window's low latency mode from gameplay, which is
//! NVIDIA Reflex where the machine has it.
//!
//! The mode is the renderer's ([`ackee_render::LowLatency`], shared with the render and
//! presenting threads), the one `graphics_get` and `graphics_set` reach by name as
//! `low_latency`; these calls add what a name cannot carry: which technology it is, why there
//! is none, and the whole latency report. A game without a renderer (a headless simulation, a
//! dedicated server) has no mode: no technology, a reason of its own, nothing to set and no
//! report. The rows are `host`, as `graphics_get` and `graphics_set` are.

use std::sync::Arc;

use ackee_abi_core::{SizedOut, TextOut};
use ackee_ecs::World;
use ackee_render::{LatencyReport, LowLatency, LowLatencyMode, Renderer};
use ackee_script_api::*;

use crate::api::HostState;

/// Why a game without a renderer has no low latency mode.
const NO_RENDERER: &str = "the game runs without a renderer";

/// The renderer's low latency mode, where the world has a renderer.
fn low_latency(world: &World) -> Option<&Arc<LowLatency>> {
    world.resource::<Renderer>().map(Renderer::low_latency)
}

/// The engine's report as the ABI carries it: the driver's figures zero where it has reported
/// nothing.
fn abi_report(report: &LatencyReport) -> AckeeLatencyReport {
    let driver = report.driver.unwrap_or_default();
    AckeeLatencyReport {
        struct_size: size_of::<AckeeLatencyReport>() as u32,
        driver_frames: driver.frames,
        frame: report.frame,
        input_to_present_ms: report.input_to_present_ms,
        driver_total_ms: driver.total_ms,
        driver_game_ms: driver.game_ms,
        driver_render_ms: driver.render_ms,
        simulation_ms: driver.simulation_ms,
        render_submit_ms: driver.render_submit_ms,
        present_ms: driver.present_ms,
        driver_ms: driver.driver_ms,
        os_render_queue_ms: driver.os_render_queue_ms,
        gpu_render_ms: driver.gpu_render_ms,
    }
}

pub(crate) fn low_latency_technology(_: &mut HostState, world: &mut World) -> u32 {
    low_latency(world)
        .and_then(|latency| latency.availability().ok())
        .map_or(ACKEE_LATENCY_TECH_NONE, |technology| technology.index())
}

pub(crate) fn low_latency_reason(_: &mut HostState, world: &mut World, out: TextOut<'_>) -> usize {
    let reason = match low_latency(world).map(|latency| latency.availability()) {
        Some(Ok(_)) => String::new(),
        Some(Err(why)) => why.to_string(),
        None => NO_RENDERER.to_owned(),
    };
    out.put(&reason)
}

pub(crate) fn low_latency_set(_: &mut HostState, world: &mut World, mode: u32) -> bool {
    let Some(latency) = low_latency(world) else {
        return false;
    };
    let Some(mode) = LowLatencyMode::ALL
        .into_iter()
        .find(|known| known.index() == mode)
    else {
        return false;
    };
    latency.set_mode(mode);
    true
}

pub(crate) fn low_latency_get(_: &mut HostState, world: &mut World) -> u32 {
    low_latency(world).map_or(ACKEE_LOW_LATENCY_OFF, |latency| latency.mode().index())
}

pub(crate) fn latency_report(
    _: &mut HostState,
    world: &mut World,
    out: SizedOut<'_, AckeeLatencyReport>,
) -> bool {
    // Frames are numbered from 1: 0 is a renderer that has presented nothing yet.
    let report = low_latency(world)
        .map(|latency| latency.report())
        .filter(|report| report.frame != 0);
    out.write(report.as_ref().map(abi_report).unwrap_or_default());
    report.is_some()
}

#[cfg(test)]
mod tests {
    use ackee_render::low_latency::fake::FakeLatency;
    use ackee_render::low_latency::{FrameTimings, LatencyMarker};

    use super::*;

    /// A world with a headless renderer. `None` (with a message) where there is no GPU, unless
    /// `ACKEE_REQUIRE_GPU=1`.
    fn world_with_renderer() -> Option<World> {
        let renderer = match pollster::block_on(Renderer::headless(64, 64)) {
            Ok(renderer) => renderer,
            Err(ackee_render::RenderError::NoAdapter(e))
                if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() =>
            {
                eprintln!("skipping GPU test: no adapter available ({e})");
                return None;
            }
            Err(e) => panic!("failed to create headless renderer: {e}"),
        };
        let mut world = World::new();
        ackee_render::insert_renderer(&mut world, renderer);
        Some(world)
    }

    /// Runs `f` with a host's state, as a row's mode does.
    fn with_state<T>(f: impl FnOnce(&mut HostState) -> T) -> T {
        let host = crate::ScriptHost::new();
        let mut state = HostState::new(&host);
        f(&mut state)
    }

    /// The reason, read as an SDK reads it: the length first, then into room for it.
    fn reason(state: &mut HostState, world: &mut World) -> String {
        let length = low_latency_reason(state, world, TextOut::none());
        let mut buffer = vec![0u8; length];
        assert_eq!(
            low_latency_reason(state, world, TextOut::to(&mut buffer)),
            length
        );
        String::from_utf8(buffer).unwrap()
    }

    /// A report read into a struct full of something else, so that what the call leaves is
    /// what it wrote.
    fn report(state: &mut HostState, world: &mut World) -> (bool, AckeeLatencyReport) {
        let mut out = AckeeLatencyReport {
            struct_size: size_of::<AckeeLatencyReport>() as u32,
            driver_frames: 9,
            frame: 9,
            input_to_present_ms: 9.0,
            driver_total_ms: 9.0,
            driver_game_ms: 9.0,
            driver_render_ms: 9.0,
            simulation_ms: 9.0,
            render_submit_ms: 9.0,
            present_ms: 9.0,
            driver_ms: 9.0,
            os_render_queue_ms: 9.0,
            gpu_render_ms: 9.0,
        };
        let found = latency_report(state, world, SizedOut::to(&mut out));
        (found, out)
    }

    /// Nothing but the size the caller set.
    fn empty() -> AckeeLatencyReport {
        AckeeLatencyReport {
            struct_size: size_of::<AckeeLatencyReport>() as u32,
            ..Default::default()
        }
    }

    #[test]
    fn a_game_without_a_renderer_has_no_mode() {
        let mut world = World::new();
        with_state(|state| {
            assert_eq!(
                low_latency_technology(state, &mut world),
                ACKEE_LATENCY_TECH_NONE
            );
            assert_eq!(
                reason(state, &mut world),
                "the game runs without a renderer"
            );
            for mode in [
                ACKEE_LOW_LATENCY_OFF,
                ACKEE_LOW_LATENCY_ON,
                ACKEE_LOW_LATENCY_BOOST,
                7,
            ] {
                assert!(!low_latency_set(state, &mut world, mode), "{mode}");
            }
            assert_eq!(low_latency_get(state, &mut world), ACKEE_LOW_LATENCY_OFF);
            assert_eq!(report(state, &mut world), (false, empty()));
        });
    }

    /// A renderer without a window has no technology and says so, keeps the mode asked for,
    /// and has no figures.
    #[test]
    fn a_headless_renderer_keeps_the_mode_and_says_why_it_does_nothing() {
        let Some(mut world) = world_with_renderer() else {
            return;
        };
        with_state(|state| {
            assert_eq!(
                low_latency_technology(state, &mut world),
                ACKEE_LATENCY_TECH_NONE
            );
            let why = reason(state, &mut world);
            assert_eq!(why, "the renderer draws to no window");
            // A buffer too short takes what fits and still hears the whole length.
            let mut short = [0u8; 5];
            assert_eq!(
                low_latency_reason(state, &mut world, TextOut::to(&mut short)),
                why.len()
            );
            assert_eq!(&short, b"the r");

            assert_eq!(low_latency_get(state, &mut world), ACKEE_LOW_LATENCY_OFF);
            assert!(low_latency_set(state, &mut world, ACKEE_LOW_LATENCY_ON));
            assert_eq!(low_latency_get(state, &mut world), ACKEE_LOW_LATENCY_ON);
            for refused in [3, 7, u32::MAX] {
                assert!(!low_latency_set(state, &mut world, refused), "{refused}");
            }
            assert_eq!(
                low_latency_get(state, &mut world),
                ACKEE_LOW_LATENCY_ON,
                "a refused mode changes nothing"
            );
            assert!(low_latency_set(state, &mut world, ACKEE_LOW_LATENCY_BOOST));
            assert_eq!(low_latency_get(state, &mut world), ACKEE_LOW_LATENCY_BOOST);
            // The same mode `graphics_get` reads by name.
            assert_eq!(
                crate::api_graphics::graphics_get(state, &mut world, "low_latency"),
                2.0
            );
            assert!(low_latency_set(state, &mut world, ACKEE_LOW_LATENCY_OFF));
            assert_eq!(low_latency_get(state, &mut world), ACKEE_LOW_LATENCY_OFF);
            assert_eq!(report(state, &mut world), (false, empty()));
        });
    }

    /// With a driver's mode: the technology, no reason, and a report that is the engine's own
    /// measure from the first present and the driver's figures once the driver has reported.
    #[test]
    fn a_driver_gives_a_technology_and_a_report() {
        let Some(mut world) = world_with_renderer() else {
            return;
        };
        let fake = Arc::new(FakeLatency::default());
        let latency = LowLatency::with_backend(Box::new(Arc::clone(&fake)));
        world
            .resource_mut::<Renderer>()
            .unwrap()
            .set_low_latency(Arc::clone(&latency));
        with_state(|state| {
            assert_eq!(
                low_latency_technology(state, &mut world),
                ACKEE_LATENCY_TECH_NVIDIA_REFLEX
            );
            assert_eq!(reason(state, &mut world), "");
            assert!(low_latency_set(state, &mut world, ACKEE_LOW_LATENCY_BOOST));
            assert_eq!(latency.mode(), LowLatencyMode::Boost);
            assert_eq!(low_latency_get(state, &mut world), ACKEE_LOW_LATENCY_BOOST);
            assert_eq!(
                report(state, &mut world),
                (false, empty()),
                "nothing was presented yet"
            );

            // A frame's input is read and its present returns: the engine's own measure.
            let frame = latency.begin_frame();
            latency.mark(LatencyMarker::InputSample, frame);
            latency.mark(LatencyMarker::PresentEnd, frame);
            let own = latency.report();
            assert_eq!(own.frame, 1);
            assert_eq!(
                report(state, &mut world),
                (
                    true,
                    AckeeLatencyReport {
                        frame: 1,
                        input_to_present_ms: own.input_to_present_ms,
                        ..empty()
                    }
                ),
                "the driver has reported nothing"
            );

            // The driver's report: two whole frames, 10 ms from the simulation's start to the
            // GPU's end on average.
            let timed = |frame: u64, base: u64, gpu: u64| FrameTimings {
                frame,
                input_sample: base + 50,
                simulation_start: base,
                simulation_end: base + 2_000,
                render_submit_start: base + 2_000,
                render_submit_end: base + 5_000,
                present_start: base + 5_000,
                present_end: base + 5_500,
                driver_start: base + 2_100,
                driver_end: base + 5_600,
                os_render_queue_start: base + 2_200,
                os_render_queue_end: base + 6_000,
                gpu_render_start: base + 2_300,
                gpu_render_end: base + gpu,
            };
            fake.set_timings(vec![
                timed(7, 1_000_000, 9_000),
                timed(8, 1_016_000, 11_000),
            ]);
            latency.read_driver_report();
            let (found, out) = report(state, &mut world);
            assert!(found);
            assert_eq!((out.frame, out.driver_frames), (1, 2));
            assert_eq!(out.input_to_present_ms, own.input_to_present_ms);
            let figures = [
                (out.driver_total_ms, 10.0),
                (out.driver_game_ms, 5.6),
                (out.driver_render_ms, 7.8),
                (out.simulation_ms, 2.0),
                (out.render_submit_ms, 3.0),
                (out.present_ms, 0.5),
                (out.driver_ms, 3.5),
                (out.os_render_queue_ms, 3.8),
                (out.gpu_render_ms, 7.7),
            ];
            for (index, (got, want)) in figures.into_iter().enumerate() {
                assert!((got - want).abs() < 1e-3, "figure {index}: {got} {want}");
            }

            // A driver that stops reporting leaves only the engine's measure again.
            fake.set_timings(Vec::new());
            latency.read_driver_report();
            let (found, out) = report(state, &mut world);
            assert!(found);
            assert_eq!(out.driver_frames, 0);
            assert_eq!(out.driver_total_ms, 0.0);
        });
    }
}
