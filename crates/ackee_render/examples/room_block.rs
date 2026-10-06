//! Room and portal culling on a city block's building, for `docs/perf.md` (ADR 0064).
//!
//! Builds the stand-in of `tests/support/room_block.rs` -- by default nine storeys of four by
//! three rooms, 108 rooms each with ten pieces of furniture, two spot lights (one shadowed, one
//! with a beam in the fog) and a lamp, doors between them two in three open, a window a room --
//! and renders it headless from inside a room and from the street, with room culling off and
//! on, waiting for the GPU after every frame. Prints, per case, the medians of the renderer's
//! CPU scopes (the extraction and the lists built before submission), the whole `render_world`
//! call, the frame with the GPU's wait, and the GPU's own span of the frame; and, for the view
//! from inside, the same frame on a block built with only the rooms that view reaches.
//!
//! ```text
//! cargo run --release -p ackee_render --example room_block -- [--width 1920] [--height 1080]
//!     [--frames 300] [--floors 9] [--no-sun-shadows] [--no-fog]
//! ```

#[path = "../tests/support/room_block.rs"]
mod room_block;

use std::time::{Duration, Instant};

use ackee_core::math::Vec3;
use ackee_core::profile;
use ackee_render::{AntiAliasing, PostSettings, Renderer};
use room_block::{Block, BlockOptions};

struct Options {
    width: u32,
    height: u32,
    frames: usize,
    floors: usize,
    sun_shadows: bool,
    fog: bool,
}

fn options() -> Options {
    let mut options = Options {
        width: 1920,
        height: 1080,
        frames: 300,
        floors: 9,
        sun_shadows: true,
        fog: true,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut number = || -> usize {
            args.next()
                .and_then(|v| v.parse().ok())
                .unwrap_or_else(|| panic!("{arg} needs a number"))
        };
        match arg.as_str() {
            "--width" => options.width = number() as u32,
            "--height" => options.height = number() as u32,
            "--frames" => options.frames = number(),
            "--floors" => options.floors = number(),
            "--no-sun-shadows" => options.sun_shadows = false,
            "--no-fog" => options.fog = false,
            other => panic!("unknown argument {other}"),
        }
    }
    options
}

#[derive(Debug, Clone, Copy)]
enum View {
    /// In a room on the fifth storey, looking at its open door to the next room along x.
    Inside,
    /// In the street before the facade, looking up at it.
    Street,
}

impl View {
    fn place(self, block: &mut Block) {
        match self {
            View::Inside => {
                let floor = block.room_floor(4, 1, 1);
                let eye = floor + Vec3::new(-1.5, 1.6, 1.2);
                block.look(eye, eye + Vec3::new(4.0, -0.2, -1.0));
            }
            View::Street => {
                let middle = block.room_floor(0, 0, 2) - Vec3::new(ROOM_HALF_X, 0.0, 0.0);
                block.look(
                    Vec3::new(middle.x - 4.0, 1.7, -14.0),
                    Vec3::new(middle.x, 12.0, 6.0),
                );
            }
        }
    }

    fn name(self) -> &'static str {
        match self {
            View::Inside => "inside a room",
            View::Street => "from the street",
        }
    }
}

const ROOM_HALF_X: f32 = room_block::ROOM.x * 0.5;

#[derive(Debug, Default, Clone, Copy)]
struct Medians {
    extract: f64,
    lists: f64,
    render_world: f64,
    frame: f64,
    gpu: f64,
}

fn median(mut values: Vec<f64>) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(f64::total_cmp);
    values[values.len() / 2]
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

/// Renders `frames` frames of the block from `view` and returns the medians.
fn measure(renderer: &mut Renderer, block: &Block, frames: usize) -> Medians {
    let frame = |renderer: &mut Renderer| {
        let start = Instant::now();
        renderer.render_world(&block.world).expect("frame renders");
        let render_world = start.elapsed();
        renderer
            .device()
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("the GPU finishes the frame");
        (render_world, start.elapsed())
    };
    for _ in 0..60 {
        frame(renderer);
    }
    profile::set_enabled(true);
    profile::set_capacity(frames + 8);
    profile::clear();
    let mut walls = Vec::new();
    let mut totals = Vec::new();
    for index in 0..frames {
        profile::begin_frame(index as u64);
        let (render_world, total) = frame(renderer);
        profile::end_frame();
        walls.push(ms(render_world));
        totals.push(ms(total));
    }
    // The GPU's timings of the last frames arrive a frame or two late.
    for index in frames..frames + 4 {
        profile::begin_frame(index as u64);
        frame(renderer);
        profile::end_frame();
    }
    let records = profile::frames();
    profile::set_enabled(false);
    let scope = |record: &profile::FrameRecord, names: &[&str]| -> f64 {
        record
            .scopes
            .iter()
            .filter(|s| s.thread != profile::GPU_THREAD && names.contains(&s.name.as_ref()))
            .map(|s| ms(s.duration))
            .sum()
    };
    let measured: Vec<&profile::FrameRecord> = records
        .iter()
        .filter(|r| (r.index as usize) < frames)
        .collect();
    let gpu: Vec<f64> = measured
        .iter()
        .filter_map(|record| {
            let gpu: Vec<&profile::ScopeRecord> = record
                .scopes
                .iter()
                .filter(|s| s.thread == profile::GPU_THREAD)
                .collect();
            let start = gpu.iter().map(|s| s.start).min()?;
            let end = gpu.iter().map(|s| s.start + s.duration).max()?;
            Some(ms(end - start))
        })
        .collect();
    Medians {
        extract: median(
            measured
                .iter()
                .map(|r| scope(r, &["render extract"]))
                .collect(),
        ),
        lists: median(
            measured
                .iter()
                .map(|r| {
                    scope(
                        r,
                        &[
                            "render extract",
                            "render draw lists",
                            "render shadow lists",
                            "render objects",
                        ],
                    )
                })
                .collect(),
        ),
        render_world: median(walls),
        frame: median(totals),
        gpu: median(gpu),
    }
}

fn renderer(options: &Options) -> Renderer {
    let mut renderer = pollster::block_on(Renderer::headless(options.width, options.height))
        .expect("a GPU adapter");
    renderer.set_post_settings(PostSettings {
        anti_aliasing: AntiAliasing::Taa,
        exposure: ackee_render::Exposure::Manual(1.2),
        ..Default::default()
    });
    if options.fog {
        renderer.set_fog(ackee_render::fog::FogSettings {
            density: 0.015,
            height: 40.0,
            ..Default::default()
        });
    }
    renderer
}

fn block_options(options: &Options) -> BlockOptions {
    BlockOptions {
        floors: options.floors,
        sun_shadows: options.sun_shadows,
        ..Default::default()
    }
}

fn row(label: &str, m: &Medians, extra: &str) {
    println!(
        "| {label} | {:.3} | {:.3} | {:.2} | {:.2} | {:.2} | {extra} |",
        m.extract, m.lists, m.render_world, m.frame, m.gpu
    );
}

fn main() {
    let options = options();
    let mut renderer = renderer(&options);
    let info = renderer.info();
    println!(
        "{} ({}), {:?} tier, {}x{}, {} frames a case",
        info.adapter_name, info.backend, info.tier, options.width, options.height, options.frames
    );
    let mut block = room_block::build(&mut renderer, block_options(&options));
    println!(
        "block: {} rooms, {} doors, {} windows, {} entities",
        block.rooms.len(),
        block.doors.len(),
        block.windows.len(),
        block.world.entity_count()
    );
    println!(
        "| Case | extract (ms) | extract + lists (ms) | render_world (ms) | frame (ms) | GPU (ms) | rooms reached, culled |"
    );
    println!("|---|---:|---:|---:|---:|---:|---|");
    let mut inside_reached = Vec::new();
    for view in [View::Inside, View::Street] {
        view.place(&mut block);
        for culling in [false, true] {
            renderer.set_room_culling(culling);
            let medians = measure(&mut renderer, &block, options.frames);
            let report = renderer.room_report();
            let stats = renderer.stats();
            let extra = format!(
                "{} of {} rooms; culled {} meshes, {} lights; {} lights and {} shadow views drawn",
                if report.active {
                    report.reached.len()
                } else {
                    block.rooms.len()
                },
                block.rooms.len(),
                report.culled.meshes,
                report.culled.lights,
                stats.local_lights,
                stats.local_shadows
            );
            let label = format!(
                "{}, culling {}",
                view.name(),
                if culling { "on" } else { "off" }
            );
            row(&label, &medians, &extra);
            if culling && matches!(view, View::Inside) {
                inside_reached = report
                    .reached
                    .iter()
                    .filter_map(|room| block.rooms.iter().position(|r| r == room))
                    .collect();
            }
        }
    }
    // The done-when's comparison: the same frame on a block with only the rooms it reaches.
    let mut only = renderer_only(&options, inside_reached.clone());
    let medians = measure(&mut only.0, &only.1, options.frames);
    row(
        "inside, only the reached rooms built, culling off",
        &medians,
        &format!("{} rooms built", inside_reached.len()),
    );
}

fn renderer_only(options: &Options, rooms: Vec<usize>) -> (Renderer, Block) {
    let mut renderer = renderer(options);
    renderer.set_room_culling(false);
    let mut block = room_block::build(
        &mut renderer,
        BlockOptions {
            only_rooms: Some(rooms),
            ..block_options(options)
        },
    );
    View::Inside.place(&mut block);
    (renderer, block)
}
