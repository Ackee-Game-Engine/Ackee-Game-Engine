//! The low latency mode's markers through the renderer
//! ([ADR 0126](../../../docs/adr/0126-nvidia-reflex.md)), against a driver that writes down what
//! it is told ([`ackee_render::low_latency::fake`]): a presented frame sends its markers in
//! order under its own number, on the calling thread and on a render thread, in 3D and in 2D
//! alike; a renderer without a window sends none. Frame generation's are in
//! `tests/frame_generation.rs`, beside the scene they need.
//!
//! One test here drives the real driver, and needs no window to: NVIDIA Reflex through NVAPI
//! takes a D3D12 device alone, so with `WGPU_BACKEND=dx12` on an NVIDIA GPU the mode is set,
//! the driver's sleep is called and returns, the driver says it sees the sleep, and every
//! marker is accepted, on an offscreen renderer. It skips on any other backend or GPU, unless
//! `ACKEE_REQUIRE_REFLEX=1` makes a D3D12 device without Reflex a failure. What needs a
//! swapchain (all of Vulkan's extension; the driver taking the mode up, which it does not do
//! for a device that presents nothing; a latency report of presented frames) is the engine's
//! test, behind a window that is never shown (`crates/ackee_engine/tests/reflex.rs`).
//!
//! These present through [`Renderer::recording`], the stand-in for a window. Skips (passes with
//! a message) when no GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1` is set.

use std::sync::Arc;

use ackee_ecs::World;
use ackee_render::low_latency::Unavailable;
use ackee_render::low_latency::fake::FakeLatency;
use ackee_render::testing::{TWO_D_REFERENCE_SIZE, draw_2d_reference};
use ackee_render::{LatencyMarker, LowLatency, LowLatencyMode, RenderError, Renderer};

/// These tests take turns on the GPU.
fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn made(renderer: Result<Renderer, RenderError>) -> Option<Renderer> {
    match renderer {
        Ok(renderer) => Some(renderer),
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create a renderer: {e}"),
    }
}

fn recording((width, height): (u32, u32)) -> Option<Renderer> {
    made(pollster::block_on(Renderer::recording(
        &Renderer::create_instance(),
        width,
        height,
    )))
}

/// A renderer driving a fake driver's mode.
fn with_fake(renderer: &mut Renderer) -> (Arc<LowLatency>, Arc<FakeLatency>) {
    let fake = Arc::new(FakeLatency::default());
    let low_latency = LowLatency::with_backend(Box::new(Arc::clone(&fake)));
    renderer.set_low_latency(Arc::clone(&low_latency));
    (low_latency, fake)
}

/// The markers sent for `frame`, in the order they were sent.
fn markers_of(fake: &FakeLatency, frame: u64) -> Vec<LatencyMarker> {
    fake.markers()
        .into_iter()
        .filter(|(_, at)| *at == frame)
        .map(|(marker, _)| marker)
        .collect()
}

/// What a presented frame sends: the runner's two, then the renderer's.
const A_FRAME: [LatencyMarker; 7] = [
    LatencyMarker::SimulationStart,
    LatencyMarker::InputSample,
    LatencyMarker::SimulationEnd,
    LatencyMarker::RenderSubmitStart,
    LatencyMarker::RenderSubmitEnd,
    LatencyMarker::PresentStart,
    LatencyMarker::PresentEnd,
];

fn a_presented_frame_sends_its_markers_in_order(pipelined: bool) {
    let _gpu = one_at_a_time();
    let Some(mut renderer) = recording((160, 90)) else {
        return;
    };
    let (low_latency, fake) = with_fake(&mut renderer);
    assert!(Arc::ptr_eq(renderer.low_latency(), &low_latency));
    low_latency.set_mode(LowLatencyMode::On);
    renderer.set_pipelined(pipelined).unwrap();
    let world = World::new();
    const FRAMES: u64 = 6;
    for frame in 1..=FRAMES {
        // What the windowed runner does around a frame.
        low_latency.sleep();
        assert_eq!(low_latency.begin_frame(), frame);
        low_latency.mark(LatencyMarker::InputSample, frame);
        renderer.render_world(&world).unwrap();
    }
    renderer.set_pipelined(false).unwrap();
    assert_eq!(renderer.take_presented_images().len(), FRAMES as usize);
    for frame in 1..=FRAMES {
        assert_eq!(
            markers_of(&fake, frame),
            A_FRAME,
            "frame {frame}, on a render thread: {pipelined}"
        );
    }
    assert_eq!(fake.markers().len(), A_FRAME.len() * FRAMES as usize);
    assert_eq!(fake.sleeps(), FRAMES as usize);
    // The engine's own measure has every frame.
    assert_eq!(low_latency.report().frame, FRAMES);
    assert_eq!(
        low_latency.input_to_present_history().len(),
        FRAMES as usize
    );
}

#[test]
fn a_presented_frame_sends_its_markers_in_order_on_the_calling_thread() {
    a_presented_frame_sends_its_markers_in_order(false);
}

#[test]
fn a_presented_frame_sends_its_markers_in_order_on_a_render_thread() {
    a_presented_frame_sends_its_markers_in_order(true);
}

/// A 2D game's frame is presented by the same path: the same markers in the same order, and
/// the image a window would show is the image a headless renderer draws of the same scene.
#[test]
fn a_2d_frame_sends_the_same_markers() {
    let _gpu = one_at_a_time();
    let Some(mut renderer) = recording(TWO_D_REFERENCE_SIZE) else {
        return;
    };
    let (low_latency, fake) = with_fake(&mut renderer);
    let frame = low_latency.begin_frame();
    low_latency.mark(LatencyMarker::InputSample, frame);
    // The helper draws the scene and then reads an offscreen target back, which a presenting
    // renderer has not got: the frame is drawn and presented before that is refused.
    let refused = draw_2d_reference(&mut renderer, "lit").expect_err("a presenting renderer");
    assert_eq!(refused, RenderError::NotOffscreen.to_string());
    assert_eq!(markers_of(&fake, frame), A_FRAME);
    let presented = renderer.take_presented_images();
    assert_eq!(presented.len(), 1);
    assert!(!presented[0].generated);

    let (width, height) = TWO_D_REFERENCE_SIZE;
    let Some(mut headless) = made(pollster::block_on(Renderer::headless(width, height))) else {
        return;
    };
    let drawn = draw_2d_reference(&mut headless, "lit").unwrap();
    assert!(
        presented[0].image.rgba8 == drawn.rgba8,
        "the 2D frame a window shows is not the frame drawn offscreen"
    );
}

/// A renderer without a window has no mode, says why, keeps what it is asked and sends
/// nothing; the frames it draws are numbered by no one.
#[test]
fn a_renderer_without_a_window_has_no_mode() {
    let _gpu = one_at_a_time();
    let Some(mut renderer) = made(pollster::block_on(Renderer::headless(64, 64))) else {
        return;
    };
    let low_latency = Arc::clone(renderer.low_latency());
    assert_eq!(low_latency.availability(), Err(&Unavailable::NoWindow));
    assert!(!low_latency.paces_frames());
    low_latency.set_mode(LowLatencyMode::Boost);
    assert_eq!(low_latency.mode(), LowLatencyMode::Boost);
    renderer.render_world(&World::new()).unwrap();
    assert_eq!(low_latency.current_frame(), 0);
    assert_eq!(low_latency.report(), ackee_render::LatencyReport::default());
    assert!(low_latency.driver_timings().is_empty());
    assert_eq!(low_latency.driver_status(), None);

    // A fake driver on an offscreen renderer hears of a frame's draw, which presents nothing.
    let (low_latency, fake) = with_fake(&mut renderer);
    let frame = low_latency.begin_frame();
    renderer.render_world(&World::new()).unwrap();
    assert_eq!(
        markers_of(&fake, frame),
        [
            LatencyMarker::SimulationStart,
            LatencyMarker::SimulationEnd,
            LatencyMarker::RenderSubmitStart,
            LatencyMarker::RenderSubmitEnd,
        ]
    );
}

/// NVIDIA Reflex on the real driver with no window at all: NVAPI's calls take the D3D12 device,
/// so an offscreen renderer on D3D12 can set the mode, call the driver's sleep, have the driver
/// say it saw the sleep, and send every marker. Nothing is presented, and the driver does not
/// take a mode up for a device that presents nothing (its status goes on saying low latency is
/// off, with no interval), so the mode read back and the latency report are the window test's.
#[test]
fn nvidia_reflex_drives_a_d3d12_device_without_a_window() {
    use ackee_render::low_latency::SleepSettings;
    use std::time::{Duration, Instant};

    let _gpu = one_at_a_time();
    let Some(renderer) = made(pollster::block_on(Renderer::headless(64, 64))) else {
        return;
    };
    if renderer.info().backend != "Dx12" {
        eprintln!(
            "skipping: NVAPI's Reflex needs a D3D12 device (WGPU_BACKEND=dx12), and this \
             renderer is on {}",
            renderer.info().backend
        );
        return;
    }
    let low_latency = LowLatency::for_device(renderer.adapter(), renderer.device());
    if let Err(why) = low_latency.availability() {
        let required = std::env::var_os("ACKEE_REQUIRE_REFLEX").is_some_and(|v| !v.is_empty());
        assert!(
            !required,
            "ACKEE_REQUIRE_REFLEX is set, but this D3D12 device has no Reflex: {why}"
        );
        eprintln!("skipping: {why}");
        return;
    }
    assert_eq!(
        low_latency
            .availability()
            .map(|technology| technology.name()),
        Ok("NVIDIA Reflex")
    );
    let status = low_latency
        .driver_status()
        .expect("NVAPI answers for itself");
    assert!(
        !status.low_latency,
        "off before anything is asked: {status:?}"
    );

    // Each mode, with and without a least interval: what the driver is told, what it then
    // says of itself, and its sleep returning for every frame.
    let cases = [
        (LowLatencyMode::On, Some(Duration::from_millis(5))),
        (LowLatencyMode::Boost, Some(Duration::from_millis(2))),
        (LowLatencyMode::On, None),
        (LowLatencyMode::Off, Some(Duration::from_millis(5))),
    ];
    const FRAMES: u32 = 40;
    for (mode, interval) in cases {
        low_latency.set_mode(mode);
        low_latency.set_minimum_interval(interval);
        let began = Instant::now();
        for _ in 0..FRAMES {
            let slept = low_latency.sleep();
            assert!(slept < Duration::from_secs(1), "a sleep of {slept:?}");
            let frame = low_latency.begin_frame();
            low_latency.mark(LatencyMarker::InputSample, frame);
            low_latency.mark(LatencyMarker::TriggerFlash, frame);
            low_latency.end_simulation();
            for marker in [
                LatencyMarker::RenderSubmitStart,
                LatencyMarker::RenderSubmitEnd,
                LatencyMarker::GeneratedPresentStart,
                LatencyMarker::GeneratedPresentEnd,
                LatencyMarker::PresentStart,
                LatencyMarker::PresentEnd,
            ] {
                low_latency.mark(marker, frame);
            }
        }
        let mean_ms = began.elapsed().as_secs_f64() * 1000.0 / f64::from(FRAMES);
        let on = mode != LowLatencyMode::Off;
        // The driver keeps the least interval only while the mode is on.
        let told = SleepSettings {
            mode,
            minimum_interval_us: match (on, interval) {
                (true, Some(interval)) => interval.as_micros() as u32,
                _ => 0,
            },
        };
        assert_eq!(low_latency.applied(), Some(told));
        let status = low_latency
            .driver_status()
            .expect("NVAPI answers for itself");
        eprintln!(
            "{} with {interval:?}: the driver says {status:?}; {FRAMES} frames of sleep and \
             markers took {mean_ms:.3} ms each",
            mode.name()
        );
        assert!(status.application_sleeps, "{mode:?}: {status:?}");
        // Without a swapchain the mode is accepted and not taken up: never on when off was
        // asked for is all the status can be held to here.
        assert!(on || !status.low_latency, "{mode:?}: {status:?}");
    }
    assert_eq!(
        low_latency.rejected_markers(),
        [],
        "the driver refused markers"
    );
    // The engine's own measure ran too: every frame had its input and its present.
    assert_eq!(low_latency.report().frame, u64::from(FRAMES) * 4);
}
