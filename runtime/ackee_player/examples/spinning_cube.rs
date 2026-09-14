//! Phase 1 milestone: a lit, textured glTF cube spinning in a window.
//!
//! cargo run -p ackee_player --example spinning_cube
//! cargo run -p ackee_player --example spinning_cube -- --frames 120
//! cargo run -p ackee_player --example spinning_cube -- --screenshot cube.png   (headless)

use std::path::PathBuf;
use std::process::ExitCode;

use ackee_engine::prelude::*;

/// Rotates its entity around two axes.
struct Spinner {
    radians_per_second: Vec3,
}

impl Component for Spinner {}

fn setup(world: &mut World) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples/assets/cube.gltf");
    let model = load_gltf(&path).unwrap_or_else(|e| panic!("{e}"));

    let renderer = world
        .resource_mut::<Renderer>()
        .expect("renderer exists during startup");
    let textures: Vec<_> = model
        .images
        .iter()
        .map(|image| renderer.upload_texture_with(image, TextureOptions::COLOR))
        .collect();
    let mut drawables = Vec::new();
    for primitive in &model.primitives {
        let material = primitive.material.map(|i| &model.materials[i]);
        let material = renderer.create_material(MaterialDesc {
            base_color: material.map_or([1.0; 4], |m| m.base_color_factor),
            base_color_texture: material.and_then(|m| m.base_color_texture).map(|t| {
                MaterialTexture {
                    texture: textures[t.image],
                    uv_set: t.uv_set,
                }
            }),
            ..Default::default()
        });
        drawables.push(MeshRenderer {
            mesh: renderer.upload_mesh(&primitive.mesh),
            material,
        });
    }

    for drawable in drawables {
        world.spawn_bundle((
            Transform::default().with_scale(Vec3::splat(1.5)),
            drawable,
            Spinner {
                radians_per_second: Vec3::new(0.35, 0.8, 0.0),
            },
        ));
    }
    world.spawn_bundle((
        Transform::from_xyz(0.0, 1.2, 4.0).looking_at(Vec3::ZERO, Vec3::Y),
        Camera::default(),
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.6, -1.0, -0.7), Vec3::Y),
        DirectionalLight::default(),
    ));
}

fn spin(world: &mut World) {
    let dt = world
        .resource::<Time>()
        .expect("Time resource")
        .delta_secs();
    for (transform, spinner) in world.query::<(&mut Transform, &Spinner)>() {
        transform.rotate_y(spinner.radians_per_second.y * dt);
        transform.rotate_x(spinner.radians_per_second.x * dt);
    }
}

fn close_on_escape(world: &mut World) {
    if world
        .resource::<Input>()
        .is_some_and(|input| input.key_pressed(KeyCode::Escape))
    {
        world.insert_resource(AppExit);
    }
}

fn main() -> ExitCode {
    let mut frames = None;
    let mut screenshot = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--frames" => frames = args.next().and_then(|n| n.parse::<u64>().ok()),
            "--screenshot" => screenshot = args.next().map(PathBuf::from),
            other => {
                eprintln!(
                    "unknown argument `{other}`\nusage: spinning_cube [--frames N] [--screenshot out.png]"
                );
                return ExitCode::FAILURE;
            }
        }
    }

    let mut app = App::new();
    app.set_window(WindowConfig {
        title: "Ackee Engine — Spinning Cube".into(),
        ..Default::default()
    })
    .set_frame_limit(frames)
    .add_startup_system(setup)
    .add_system(spin)
    .add_system(close_on_escape);

    let result = match screenshot {
        Some(path) => app
            .run_headless(1280, 720, frames.unwrap_or(90))
            .map(|image| {
                image
                    .save_png(&path)
                    .unwrap_or_else(|e| panic!("failed to save {}: {e}", path.display()));
                println!("saved {}", path.display());
            }),
        None => app.run(),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
