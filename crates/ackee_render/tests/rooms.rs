//! Rooms and portals (ADR 0064): what the camera's room and the open portals it can see reach
//! is drawn, and the rest of the building's rooms are left out of the frame's packet -- their
//! furniture, their lights, the lights' shadow views and beams -- while the picture stays the
//! picture culling off draws. A door opened brings its room back the same frame; a camera in
//! the street sees into the rooms whose windows it can see; and a render thread culls exactly
//! as the synchronous renderer does, since what was culled travels in the packet.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

#[path = "support/room_block.rs"]
mod room_block;

use std::path::PathBuf;

use ackee_asset::ImageData;
use ackee_core::math::Vec3;
use ackee_render::{
    AntiAliasing, PostSettings, PresentedImage, RenderError, RenderStats, Renderer, Room,
    RoomReport,
};
use room_block::{Block, BlockOptions, ROOM};

const SIZE: (u32, u32) = (160, 96);

/// These tests take turns on the GPU, as `tests/render_thread.rs`'s do: with the others'
/// renderers drawing beside it, the pipelined run once presented a first frame one level off
/// in seventeen pixels of the street, which it never does alone.
fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn renderer() -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(SIZE.0, SIZE.1)) {
        Ok(mut renderer) => {
            renderer.set_post_settings(PostSettings {
                bloom_intensity: 0.0,
                anti_aliasing: AntiAliasing::None,
                ..Default::default()
            });
            Some(renderer)
        }
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

fn save(image: &ImageData, name: &str) {
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        image.save_png(PathBuf::from(dir).join(name)).unwrap();
    }
}

/// A small block: two storeys of three by three rooms, so the middle room of each has only
/// doors, and every door shut unless `door_open` says otherwise.
fn small(door_open: fn(usize) -> bool) -> BlockOptions {
    BlockOptions {
        floors: 2,
        columns: 3,
        rows: 3,
        props: 6,
        door_open,
        ..Default::default()
    }
}

struct Frame {
    image: ImageData,
    stats: RenderStats,
    report: RoomReport,
}

/// One frame of the block, on a renderer of its own, with culling on or off, after `edit`.
fn frame(options: BlockOptions, culling: bool, edit: impl Fn(&mut Block)) -> Option<Frame> {
    let mut renderer = renderer()?;
    renderer.set_room_culling(culling);
    let mut block = room_block::build(&mut renderer, options);
    edit(&mut block);
    renderer.render_world(&block.world).unwrap();
    Some(Frame {
        image: renderer.read_pixels().unwrap(),
        stats: renderer.stats(),
        report: renderer.room_report(),
    })
}

fn same_picture(on: &Frame, off: &Frame, name: &str) {
    if on.image.rgba8 != off.image.rgba8 {
        save(&on.image, &format!("rooms_{name}_on.png"));
        save(&off.image, &format!("rooms_{name}_off.png"));
        panic!("{name}: culling changed the picture");
    }
}

/// Inside the first storey's middle room, looking at its door towards the row in front.
fn in_the_middle_room(block: &mut Block) {
    let floor = block.room_floor(1, 1, 1);
    let eye = floor + Vec3::new(0.0, 1.6, 1.8);
    block.look(eye, eye + Vec3::new(0.3, -0.1, -4.0));
}

/// The interior door between the middle room (storey 1) and the room in front of it (row 0):
/// the first storey's second row wall line's middle door.
fn front_door_of_the_middle_room(block: &Block) -> usize {
    // Doors are made storey by storey: the x-walls' (rows - 1) * columns, then the z-walls'
    // (columns - 1) * rows. The middle room's front door is on storey 1's first partition
    // line (between rows 0 and 1), in column 1.
    let options = &block.options;
    let per_storey = (options.rows - 1) * options.columns + (options.columns - 1) * options.rows;
    per_storey + 1
}

#[test]
fn a_room_with_its_doors_shut_draws_only_itself_and_the_same_picture() {
    let _gpu = one_at_a_time();
    let Some(off) = frame(small(|_| false), false, in_the_middle_room) else {
        return;
    };
    let on = frame(small(|_| false), true, in_the_middle_room).unwrap();
    assert!(on.report.active);
    let block = {
        let mut renderer = renderer().unwrap();
        room_block::build(&mut renderer, small(|_| false))
    };
    let middle = block.rooms[block.room_index(1, 1, 1)];
    assert_eq!(on.report.camera_room, Some(middle));
    assert_eq!(
        on.report.reached,
        vec![middle],
        "shut in: the room and nothing else"
    );
    assert!(!on.report.outside);
    // Everything in the other seventeen rooms is out of the frame's views, and so are the
    // walls and door leaves between two of them, which are inside the rooms' margins.
    assert!(on.report.culled.meshes >= 17 * 6, "{:?}", on.report.culled);
    assert!(
        on.report.culled.lights >= 17 * 3 - 4,
        "{:?}",
        on.report.culled
    );
    // A light in a room the walk did not reach costs nothing: no shadow map, no place in the
    // cluster lists. Off, the neighbours' lights behind the walls were in both.
    assert!(
        off.stats.local_lights > on.stats.local_lights,
        "{:?} {:?}",
        off.stats,
        on.stats
    );
    assert_eq!(
        on.stats.local_lights, 3,
        "the room's own two spots and its lamp"
    );
    assert_eq!(on.stats.local_shadows, 1, "the room's own shadowed spot");
    assert!(off.stats.local_shadows > 1);
    // The sun's cascades still draw the culled rooms' furniture (ADR 0064): not portal-culled,
    // and on the GPU-driven path marked for the cascades alone.
    assert_eq!(on.stats.shadow_cascades, off.stats.shadow_cascades);
    // And what is seen is what was seen: the walls hid all of it.
    same_picture(&on, &off, "shut_in");
}

#[test]
fn opening_a_door_brings_the_next_room_back_the_same_frame() {
    let _gpu = one_at_a_time();
    let open_front = |block: &mut Block| {
        in_the_middle_room(block);
        let door = front_door_of_the_middle_room(block);
        block.set_door(door, true);
    };
    let Some(on) = frame(small(|_| false), true, open_front) else {
        return;
    };
    let off = frame(small(|_| false), false, open_front).unwrap();
    let block = {
        let mut renderer = renderer().unwrap();
        room_block::build(&mut renderer, small(|_| false))
    };
    let front = block.rooms[block.room_index(1, 0, 1)];
    assert!(
        on.report.reached.contains(&front),
        "the room through the opened door: {:?}",
        on.report
    );
    assert!(on.stats.local_lights > 3);
    same_picture(&on, &off, "door_opened");
}

#[test]
fn from_the_street_the_block_draws_what_culling_off_draws() {
    let _gpu = one_at_a_time();
    let street = |block: &mut Block| {
        let front = block.room_floor(0, 0, 1);
        block.look(
            Vec3::new(front.x - 2.0, 2.0, -9.0),
            Vec3::new(front.x + 1.0, 3.5, 4.0),
        );
    };
    let Some(on) = frame(small(|i| i % 2 == 0), true, street) else {
        return;
    };
    let off = frame(small(|i| i % 2 == 0), false, street).unwrap();
    assert!(on.report.active);
    assert_eq!(on.report.camera_room, None, "outside every room");
    assert!(on.report.outside);
    assert!(
        !on.report.reached.is_empty() && on.report.reached.len() < 18,
        "into some rooms through their windows: {:?}",
        on.report.reached.len()
    );
    assert!(on.report.culled.meshes > 0 && on.report.culled.lights > 0);
    same_picture(&on, &off, "street");
}

#[test]
fn a_scene_without_rooms_culls_nothing() {
    let _gpu = one_at_a_time();
    let no_rooms = |block: &mut Block| {
        in_the_middle_room(block);
        let rooms: Vec<_> = block.rooms.clone();
        for room in rooms {
            block.world.remove::<Room>(room);
        }
    };
    let Some(on) = frame(small(|_| false), true, no_rooms) else {
        return;
    };
    let off = frame(small(|_| false), false, no_rooms).unwrap();
    assert!(!on.report.active);
    assert_eq!(on.report.culled, Default::default());
    assert_eq!(on.stats, off.stats);
    same_picture(&on, &off, "no_rooms");
}

/// A pipelined renderer (Phase 23, step 5) draws the packet the main thread culled: walking
/// from the street into the block and through a door opened on the way, every present is the
/// synchronous renderer's, byte for byte.
#[test]
fn a_render_thread_culls_as_the_synchronous_renderer_does() {
    let _gpu = one_at_a_time();
    let run = |pipelined: bool| -> Option<(Vec<PresentedImage>, Vec<RoomReport>)> {
        let mut renderer = match pollster::block_on(Renderer::recording(
            &Renderer::create_instance(),
            SIZE.0,
            SIZE.1,
        )) {
            Ok(renderer) => renderer,
            Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
                eprintln!("skipping GPU test: no adapter available ({e})");
                return None;
            }
            Err(e) => panic!("failed to create a renderer: {e}"),
        };
        renderer.set_post_settings(PostSettings {
            bloom_intensity: 0.0,
            anti_aliasing: AntiAliasing::Taa,
            ..Default::default()
        });
        let mut block = room_block::build(&mut renderer, small(|_| false));
        renderer.set_pipelined(pipelined).unwrap();
        let start = block.room_floor(0, 0, 1);
        // The ground storey's door from the front room (row 0) to the middle one (row 1).
        let door = front_door_of_the_middle_room(&block) - 12;
        let mut reports = Vec::new();
        for frame in 0..16 {
            // From the street, through the front window, then standing in the room looking at
            // the door to the middle room, which opens at frame 10.
            let t = frame as f32 / 15.0;
            let eye = match frame < 8 {
                true => Vec3::new(start.x, 1.6 + start.y, -8.0 + 7.0 * t),
                false => start + Vec3::new(0.0, 1.6, 1.0),
            };
            block.look(eye, eye + Vec3::new(0.2, -0.05, ROOM.z));
            if frame == 10 {
                block.set_door(door, true);
            }
            renderer.render_world(&block.world).unwrap();
            if !pipelined {
                renderer.present_pending().unwrap();
            }
            reports.push(renderer.room_report());
        }
        renderer.set_pipelined(false).unwrap();
        Some((renderer.take_presented_images(), reports))
    };
    let Some((synchronous, reports)) = run(false) else {
        return;
    };
    let (pipelined, threaded_reports) = run(true).unwrap();
    assert_eq!(
        reports, threaded_reports,
        "the same rooms culled, frame by frame"
    );
    assert!(reports.iter().all(|report| report.active));
    assert!(reports.iter().any(|report| report.culled.meshes > 0));
    assert_eq!(synchronous.len(), pipelined.len());
    for (i, (a, b)) in synchronous.iter().zip(&pipelined).enumerate() {
        if a.image.rgba8 != b.image.rgba8 {
            save(&a.image, &format!("rooms_thread_{i}_synchronous.png"));
            save(&b.image, &format!("rooms_thread_{i}_pipelined.png"));
            panic!("present {i} differs on the render thread");
        }
    }
}
