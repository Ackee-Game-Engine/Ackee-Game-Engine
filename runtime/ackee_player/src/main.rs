//! Standalone player: loads gameplay modules and runs them in a demo scene.
//!
//! Phase 2 has no scene files yet, so the player builds a small scene (camera,
//! light, textured cube) and attaches the requested components to the cube.
//!
//! ```text
//! ackee_player --module path/to/spinner_cpp.dll --component Spinner
//! ackee_player --module a.dll --module b.so --component a.Mover --component b.Health
//!              [--frames N] [--screenshot out.png] [--no-hot-reload]
//! ```

use std::path::PathBuf;
use std::process::ExitCode;

use ackee_engine::prelude::*;

const USAGE: &str = "usage: ackee_player --module <path>... [--component <Type|module.Type>]... \
                     [--frames N] [--screenshot out.png] [--no-hot-reload]";

#[derive(Debug, Default)]
struct Args {
    modules: Vec<PathBuf>,
    components: Vec<String>,
    frames: Option<u64>,
    screenshot: Option<PathBuf>,
    hot_reload: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        hot_reload: true,
        ..Default::default()
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut value = |name: &str| it.next().ok_or_else(|| format!("{name} needs a value"));
        match arg.as_str() {
            "--module" => args.modules.push(value("--module")?.into()),
            "--component" => args.components.push(value("--component")?),
            "--frames" => {
                args.frames = Some(
                    value("--frames")?
                        .parse()
                        .map_err(|_| "--frames needs a number".to_string())?,
                );
            }
            "--screenshot" => args.screenshot = Some(value("--screenshot")?.into()),
            "--no-hot-reload" => args.hot_reload = false,
            "--help" | "-h" => return Err(USAGE.into()),
            other => return Err(format!("unknown argument `{other}`\n{USAGE}")),
        }
    }
    Ok(args)
}

fn assets_dir() -> PathBuf {
    std::env::var_os("ACKEE_ASSETS")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples/assets"))
}

/// Resolves `Type` or `module.Type` against the loaded modules.
fn resolve_component(host: &ScriptHost, name: &str) -> Result<String, String> {
    let names = host.type_names();
    if names.iter().any(|n| n == name) {
        return Ok(name.to_owned());
    }
    let matches: Vec<_> = names
        .iter()
        .filter(|n| n.rsplit('.').next() == Some(name))
        .collect();
    match matches.as_slice() {
        [single] => Ok((*single).clone()),
        [] => Err(format!(
            "no loaded module has a component named `{name}` (available: {})",
            names.join(", ")
        )),
        _ => Err(format!(
            "`{name}` is ambiguous; use one of: {}",
            matches
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

fn spawn_demo_scene(world: &mut World, components: &[String]) {
    let path = assets_dir().join("cube.gltf");
    let model = load_gltf(&path).unwrap_or_else(|e| panic!("{e}"));
    let renderer = world
        .resource_mut::<Renderer>()
        .expect("renderer exists during startup");
    let textures: Vec<_> = model
        .images
        .iter()
        .map(|image| renderer.upload_texture(image))
        .collect();
    let primitive = &model.primitives[0];
    let material_data = primitive.material.map(|i| &model.materials[i]);
    let material = renderer.create_material(MaterialDesc {
        base_color: material_data.map_or([1.0; 4], |m| m.base_color_factor),
        base_color_texture: material_data
            .and_then(|m| m.base_color_texture)
            .map(|i| textures[i]),
        ..Default::default()
    });
    let mesh = renderer.upload_mesh(&primitive.mesh);

    let cube = world.spawn_bundle((
        Transform::default().with_scale(Vec3::splat(1.5)),
        MeshRenderer { mesh, material },
    ));
    world.spawn_bundle((
        Transform::from_xyz(0.0, 1.2, 4.0).looking_at(Vec3::ZERO, Vec3::Y),
        Camera::default(),
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.6, -1.0, -0.7), Vec3::Y),
        DirectionalLight::default(),
    ));

    world.resource_scope::<ScriptHost, _>(|world, host| {
        for component in components {
            if let Err(error) = host.add_script(world, cube, component) {
                ackee_engine::core::log::error!(%error, component, "failed to attach component");
            }
        }
    });
}

fn close_on_escape(world: &mut World) {
    if world
        .resource::<Input>()
        .is_some_and(|input| input.key_pressed(KeyCode::Escape))
    {
        world.insert_resource(AppExit);
    }
}

fn run() -> Result<(), String> {
    let args = parse_args()?;
    if args.modules.is_empty() {
        return Err(format!("no gameplay modules given\n{USAGE}"));
    }

    let mut app = App::new();
    for module in &args.modules {
        app.load_module(module).map_err(|e| e.to_string())?;
    }
    let host = app
        .world()
        .resource::<ScriptHost>()
        .expect("load_module adds the host");
    for (_, info) in host.modules() {
        println!(
            "loaded {} ({}, {})",
            info.name,
            info.language_label(),
            info.toolchain
        );
    }
    let components = args
        .components
        .iter()
        .map(|name| resolve_component(host, name))
        .collect::<Result<Vec<_>, _>>()?;

    let title = format!("Ackee Player — {}", components.join(", "));
    app.set_window(WindowConfig {
        title,
        ..Default::default()
    })
    .set_frame_limit(args.frames)
    .add_plugin(ScriptPlugin {
        hot_reload: args.hot_reload && args.screenshot.is_none(),
    })
    .add_startup_system(move |world| spawn_demo_scene(world, &components))
    .add_system(close_on_escape);

    match args.screenshot {
        Some(path) => {
            let image = app
                .run_headless(1280, 720, args.frames.unwrap_or(60))
                .map_err(|e| e.to_string())?;
            image
                .save_png(&path)
                .map_err(|e| format!("failed to save {}: {e}", path.display()))?;
            println!("saved {}", path.display());
            Ok(())
        }
        None => app.run().map_err(|e| e.to_string()),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}
