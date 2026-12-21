//! Scenes, physics, audio, input actions and save games wired into an [`App`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use ackee_asset::{AlphaMode, ColorSpace, MaterialData, MeshData, ModelData, TextureRef};
use ackee_audio::Audio;
use ackee_core::math::Vec3;
use ackee_core::{FixedTime, Handle, Time};
use ackee_ecs::{Entity, SystemAccess, World, WorldView};
use ackee_physics::{
    CharacterController, Collider, ColliderMesh, Joint, MeshGeometry, Physics, PhysicsMaterialDesc,
    RigidBody, ShapeDesc,
};
use ackee_platform::{Input, InputMap, InputRecording};
use ackee_ragdoll::Ragdoll;
use ackee_render::{
    Camera, Camera2d, DirectionalLight, GpuMesh, GpuTexture, Material, MaterialDesc,
    MaterialTemplate, MaterialTexture, MeshPart, MeshParts, MeshRenderer, MorphWeights,
    ParticleEmitter, PointLight, Renderer, SkinnedMeshRenderer, SpotLight, Sprite, TerrainDesc,
    TerrainLayerLook, TerrainLayerTextures, TerrainRenderer, TextureOptions, VirtualMeshRenderer,
};
use ackee_scene::character::CharacterAsset;
use ackee_scene::format::MaterialDesc as SceneMaterial;
use ackee_scene::format::{
    AntiAliasingDesc, CharacterDesc, EntityDesc, EnvironmentDesc, ExposureModeDesc, MeshDesc,
    PropertyLiteral, RagdollDesc, RagdollModeDesc, ReflectionModeDesc, ReflectionResolutionDesc,
    SceneFile, TransformDesc, VirtualRasterDesc,
};
use ackee_scene::texture_settings::TextureSettings;
use ackee_scene::ui::UiCanvas;
use ackee_scene::{
    EngineRequests, EntityMap, GameRandom, Globals, Name, PrefabSource, Rng, SceneEntity, SceneId,
    Transform,
};

use ackee_render::animation::{Animator, SpriteAnimator};
use ackee_render::shader::ShaderSources;
use ackee_script_host::ScriptHost;

use crate::app::{App, Plugin};
use crate::characters::{Character, MorphNames, Socket};
use crate::schedule::{Schedule, Stage, parallel_system, system};

/// Where the current game's files live.
#[derive(Debug, Clone)]
pub struct GameAssets {
    /// Directory scene, prefab, texture and sound paths are relative to.
    pub root: PathBuf,
    /// The scene loaded at startup (and reloaded by "restart").
    pub scene: PathBuf,
    /// Directory for save games.
    pub save_dir: PathBuf,
}

impl GameAssets {
    pub fn save_path(&self, slot: &str) -> PathBuf {
        ackee_scene::save_slot::slot_path(&self.save_dir, slot)
    }
}

/// How the game's saves are written (Phase 39a): `version` is `[game] save_version` from
/// `ackee.toml`, written into every slot and read back by `save_peek(slot, "@version")`, so a
/// game can migrate an older slot or refuse it. Without the resource, slots get version 0.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SaveSettings {
    pub version: u32,
}

/// The status line set by gameplay code (shown in the window title).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StatusText(pub String);

/// Replays recorded input instead of reading the keyboard.
#[derive(Debug, Clone, Default)]
pub struct InputReplay(pub InputRecording);

/// Scene gameplay: physics, audio, input actions, save games and the startup scene.
///
/// Adds the systems of [`add_game_systems`], plus scene-file reload when `hot_reload`
/// is on.
#[derive(Debug, Clone)]
pub struct GamePlugin {
    pub assets: GameAssets,
    pub input_map: Option<PathBuf>,
    /// Play sounds on the audio device (otherwise sounds are only recorded).
    pub audio_output: bool,
    pub hot_reload: bool,
    /// The project's collision layers (`[physics.layers]` in `ackee.toml`).
    pub physics_layers: ackee_physics::CollisionLayers,
    /// The project's network settings (`[net]` in `ackee.toml`): the tick rate sets the
    /// fixed step.
    pub net: ackee_net::NetConfig,
}

impl Plugin for GamePlugin {
    fn build(&self, app: &mut App) {
        self.insert_resources(app.world_mut());
        // Modules are loaded by now, so the registry sees every replicated field.
        app.add_startup_system(|world| {
            let registry = crate::replication::build_registry(world);
            world.insert_resource(registry);
        });
        let scene_path = self.assets.scene.clone();
        // Against `GameAssets::root` rather than against the scene's own directory, which is
        // what the field says it is for and what reloading the scene already does. The two are
        // the same directory for every game -- the scene lives in the assets -- and different
        // for a test that writes a scene of its own beside a set of assets it must not touch.
        let asset_root = self.assets.root.clone();
        app.add_startup_system(move |world| {
            note_scene(&scene_path, &asset_root);
            let started = std::time::Instant::now();
            let loaded = SceneFile::load(&scene_path)
                .map_err(|e| e.to_string())
                .and_then(|scene| spawn_scene(world, &scene, &asset_root));
            match loaded {
                Ok(_) => ackee_report::telemetry_scene_loaded(
                    &scene_label(&scene_path, &asset_root),
                    started.elapsed(),
                ),
                Err(error) => ackee_core::log::error!(%error, "failed to load the startup scene"),
            }
            warm_level_pipelines(world, &scene_path);
        });
        add_game_systems(app.schedule_mut(), self.hot_reload);
        if self.hot_reload {
            app.add_system_to(
                Stage::Update,
                system(|world: &mut World| {
                    reload_changed_scene(world);
                })
                .label(labels::SCENE_RELOAD)
                .after(labels::RENDER_ASSET_RELOAD)
                .resource_mut::<Renderer>(),
            );
        }
    }
}

/// Labels of the gameplay systems, for ordering game code around them.
pub mod labels {
    /// Pre-update: applies recorded input.
    pub const INPUT_REPLAY: &str = "input replay";
    /// Pre-update: moves the input contexts' triggers on (after the replay).
    pub const INPUT_CONTEXTS: &str = "input contexts";
    /// Pre-update: starts the physics frame (clears contact events).
    pub const PHYSICS_FRAME: &str = "physics frame";
    /// Pre-update: streams terrain tiles around the streaming sources and uploads a few.
    pub const TERRAIN_STREAMING: &str = "terrain streaming";
    /// Pre-update: grows terrain foliage around the views (after streaming).
    pub const TERRAIN_FOLIAGE: &str = "terrain foliage";
    /// Fixed update: records transforms of `Interpolated` entities.
    pub const INTERPOLATION: &str = "interpolation";
    /// Fixed update: gameplay `on_fixed_tick` callbacks.
    pub const SCRIPTS_FIXED: &str = "scripts fixed";
    /// Fixed update, after the scripts: agents see, hear and feel, and write what they are
    /// most aware of to their blackboards (Phase 45c).
    pub const PERCEPTION: &str = "perception";
    /// Fixed update, after perception and before the animation and the physics: every
    /// agent's behaviour tree takes one step (Phase 45a).
    pub const BEHAVIOURS: &str = "behaviours";
    /// Fixed update, before gameplay: property clips write their fields (Phase 42a), so
    /// gameplay reads this tick's values.
    pub const PROPERTY_ANIMATION: &str = "property animation";
    /// Fixed update, after the property clips and before gameplay: sequences' moments and
    /// tracks (Phase 42b).
    pub const SEQUENCES: &str = "sequences";
    /// Update, after gameplay and before the captions: the fade a sequence left drawn over the
    /// frame (Phase 81a).
    pub const SEQUENCE_FADE: &str = "sequence fade";
    /// Fixed update, before the animation: advances the weather and the time of day, and
    /// writes the wind every soft body reads.
    pub const WEATHER: &str = "weather";
    /// Fixed update, straight after [`WEATHER`]: the weather map's volumes, storms, forecast
    /// and climate, and the weather at the camera (Phase 53).
    pub const WEATHER_MAP: &str = "weather_map";
    /// Effects running down and smart objects freeing the slots of users that have gone;
    /// abilities moving on and the match stepping (Phase 87).
    pub const GAMEPLAY_FRAMEWORKS: &str = "gameplay_frameworks";
    /// Fixed update, after the physics: gameplay camera rigs and the director (Phase 87c).
    pub const GAMEPLAY_CAMERAS: &str = "gameplay cameras";
    /// Fixed update, after the gameplay cameras: cinematic rigs on rails and cranes, aimed
    /// and focused at their targets (Phase 81b).
    pub const CINE_CAMERAS: &str = "cine cameras";
    /// Fixed update, after the cinematic cameras: the take recorder keeps where its targets
    /// ended the tick (Phase 81d).
    pub const TAKE_RECORDER: &str = "take recorder";
    /// 2D physics' fixed step (Phase 58b).
    pub const PHYSICS_2D: &str = "physics_2d";
    /// Fixed update, straight after [`WEATHER`]: raises this tick's weather events, for native
    /// components to poll and for graph handlers to run.
    pub const WEATHER_EVENTS: &str = "weather events";
    /// Fixed update, after [`WEATHER_EVENTS`]: spawns this tick's lightning bolts, retires the
    /// spent ones and sounds the thunder.
    pub const LIGHTNING: &str = "lightning";
    /// Fixed update, after [`WEATHER`] and before the hair and the cloth: rebuilds the wind
    /// field, this tick's global wind and every wind zone standing in the world.
    pub const WIND_FIELD: &str = "wind field";
    /// Fixed update, after the weather: advances the surface grid (wetness, snow and tracks)
    /// around the camera.
    pub const SURFACE_STATE: &str = "surface state";
    /// Fixed update, straight after [`SURFACE_STATE`]: grounded characters and resting bodies
    /// press their tracks into the snow.
    pub const SURFACE_TRACKS: &str = "surface tracks";
    /// Fixed update: samples animators with `fixed_step` set (before physics).
    pub const ANIMATION_FIXED: &str = "animation fixed";
    /// Fixed update, after the fixed-step animators: evaluates every animation graph and gives
    /// its pose, morph weights, root motion and events to the entity.
    pub const ANIMATION_GRAPHS: &str = "animation graphs";
    /// Fixed update, after the graphs: plays facial performances and blinks, over the graph's
    /// morph weights and on top of its pose.
    pub const FACES: &str = "faces";
    /// Fixed update, after the faces and before the ragdolls: inverse kinematics, look-at and
    /// foot placement correct the pose.
    pub const CHARACTER_RIGS: &str = "character rigs";
    /// Fixed update: builds ragdolls and drives their bodies from the animation.
    pub const RAGDOLL_DRIVE: &str = "ragdoll drive";
    /// Fixed update: gives terrain tiles near streaming sources colliders (before physics).
    pub const TERRAIN_COLLIDERS: &str = "terrain colliders";
    /// Fixed update, before physics: hands the physics the water bodies when they changed
    /// (Phase 52).
    pub const WATER: &str = "water";
    /// Fixed update: one physics step.
    pub const PHYSICS: &str = "physics";
    /// Fixed update, after [`PHYSICS`]: contact forces damage destructibles, and broken ones
    /// come apart into bodies (Phase 62b).
    pub const DESTRUCTION: &str = "destruction";
    /// Crowds drawn from vertex animation textures play on (Phase 63b).
    pub const VAT_CROWDS: &str = "vat crowds";
    /// Update, after the particles: particles hit the physics scene (Phase 41c).
    pub const PARTICLE_COLLISION: &str = "particle_collision";
    /// Update, after the particles: effects' CPU modules run on the fixed step (Phase 76b).
    pub const EFFECT_MODULES: &str = "effect modules";
    /// Update, after the CPU modules: data channels burst their events (Phase 76d).
    pub const EFFECT_CHANNELS: &str = "effect channels";
    /// Update, after the sockets: entity trails follow where their entities now are (Phase
    /// 41e).
    pub const TRAILS: &str = "trails";
    pub const SOUND_OCCLUSION: &str = "sound_occlusion";
    /// Fixed update: reads ragdoll bodies back into their animators.
    pub const RAGDOLL_READBACK: &str = "ragdoll read-back";
    /// Fixed update, after the read-back: strand hair follows the pose the tick ended with.
    ///
    /// Last of the pose's consumers inside the step, and for the same reason sockets are last
    /// of them inside the frame: the head is not where it ends up until the graph has played,
    /// the rig has corrected it and a limp character's bones have come back from physics.
    pub const HAIR: &str = "hair";
    /// Fixed update, straight after the hair: cloth follows the same final pose.
    ///
    /// The two want the pose for the same reason and neither wants anything of the other, so
    /// the order between them is a choice rather than a dependency. Cloth goes second because
    /// the renderer's two compute solvers are advanced by one call: whichever system runs first
    /// makes it, and the second makes it only on a tick where the first did not.
    pub const CLOTH: &str = "cloth";
    /// Fixed update, last: plays the one-shots whose delay has run out (thunder, a shot heard
    /// across a valley).
    ///
    /// It is registered at the end of the stage rather than with an `after` edge, because what
    /// it must follow is whatever wrote this tick's state — the weather, when there is one —
    /// and insertion order already puts it after every system in the stage.
    pub const AUDIO_DELAYED: &str = "audio delayed";
    /// Fixed update, after the delayed sounds: starts, fades and stops the ambience beds.
    pub const AMBIENCE: &str = "ambience";
    /// Fixed update, after the ambience: blends the reverb zones at the listener into the
    /// `sfx` and `ambience` buses' reverb.
    pub const REVERB_ZONES: &str = "reverb zones";
    /// Update: gameplay `on_begin_play` / `on_tick` callbacks (and module hot reload).
    pub const SCRIPTS: &str = "scripts";
    /// Update: starts the preloads gameplay asked for and moves the running ones along.
    pub const PRELOADS: &str = "preloads";
    pub const LEVEL_STREAMING: &str = "level streaming";
    pub const WORLD_GRID: &str = "world grid";
    pub const SCENE_CHANGE: &str = "scene change";
    /// Update: sounds, prefab spawns, particle bursts, status text, save and load.
    pub const ENGINE_REQUESTS: &str = "engine requests";
    /// Update: gives new scene entities their network ids.
    pub const NET_IDS: &str = "net ids";
    pub const PROCEDURAL: &str = "procedural";
    /// Update: skeletal animation, sprite animation and particles.
    pub const ANIMATION: &str = "animation and particles";
    /// Update, after the animation: puts socketed children on their parents' joints.
    pub const SOCKETS: &str = "sockets";
    /// Update: loads textures for this frame's UI images.
    pub const UI_IMAGES: &str = "ui images";
    /// Update: reloads changed textures and models (hot reload only).
    pub const RENDER_ASSET_RELOAD: &str = "asset hot reload";
    /// Update: reloads the scene file when it changes (hot reload only, player only).
    pub const SCENE_RELOAD: &str = "scene hot reload";
    /// Post-update, before the transforms: turns the lights flagged `sun` and `moon` to where
    /// the time of day, the latitude and the date put their bodies.
    pub const SUN_AND_MOON: &str = "sun and moon";
    /// Post-update, after the sun and the moon: gives the renderer the baked light probes for
    /// the hour the clock is at (see [`crate::probe_keyframes`]).
    pub const PROBE_KEYFRAMES: &str = "probe keyframes";
    /// Post-update: writes the weather's global material parameters to the renderer.
    pub const SURFACE_PARAMETERS: &str = "surface parameters";
    /// Post-update, before transforms: rebuilds the navigation tiles gameplay asked for this
    /// frame, after its despawns (see [`crate::navigation`]).
    pub const NAVIGATION: &str = "navigation";
    /// Post-update: recomputes `GlobalTransform` of entities in hierarchies.
    pub const TRANSFORMS: &str = "transforms";
    /// Post-update: queues the physics debug lines with the renderer, while they are on.
    pub const PHYSICS_DEBUG: &str = "physics debug";
    /// Positional sounds: the listener on the camera and attached sounds on their entities,
    /// after the transforms (Phase 31a).
    pub const SPATIAL_AUDIO: &str = "spatial audio";
    /// The performance overlay (Phase 31e), after everything gameplay drew.
    pub const PERF_OVERLAY: &str = "performance overlay";
    /// Pre-update, first: the drop-down console takes what is typed (Phase 85c).
    pub const DEV_CONSOLE: &str = "dev console";
    /// Post-update: attaches their opacity micromaps to the masked meshes loaded so far, where
    /// the renderer traces with them (Phase 28h).
    pub const OPACITY_MICROMAPS: &str = "opacity micromaps";
    /// Post-update: the engine's consent prompt, over whatever the game drew (Phase 29e).
    pub const PRIVACY_PROMPT: &str = "privacy prompt";
    /// Post-update: the input map's on-screen controls (Phase 100A15), over what gameplay drew
    /// and under the engine's prompts.
    pub const TOUCH_CONTROLS: &str = "touch controls";
    /// Post-update, after [`NAVIGATION`]: queues the navigation mesh's debug lines.
    pub const NAVIGATION_DEBUG: &str = "navigation debug";
    /// Post-update, after transforms: blends the render volumes the camera is inside.
    pub const RENDER_VOLUMES: &str = "render volumes";
    /// Pre-update: reads the network (a server admits clients, a client applies snapshots).
    pub const NET_RECEIVE: &str = "net receive";
    pub const PLATFORM_SERVICES: &str = "platform services";
    pub const RELAY_SESSIONS: &str = "relay sessions";
    /// Pre-update, after receiving: a client moves remote entities to their interpolated pose.
    pub const NET_INTERPOLATE: &str = "net interpolate";
    /// Fixed update, before scripts: a client builds this tick's input command, a server
    /// picks each client's command for the tick.
    pub const NET_INPUT: &str = "net input";
    /// Fixed update, after physics: a server counts the tick.
    pub const NET_TICK: &str = "net tick";
    /// Post-update, after transforms: sends snapshots and acknowledgements.
    pub const NET_SEND: &str = "net send";
    /// Post-update, after transforms: fades a client's prediction corrections on screen.
    pub const NET_SMOOTH: &str = "net smooth";
}

/// Adds the gameplay systems to a schedule. A frame then runs:
///
/// - **pre-update:** input replay, physics frame start;
/// - **fixed update** (per fixed step): interpolation snapshot, scripts' `on_fixed_tick`,
///   fixed-step animation sampling, ragdoll drive, physics step, ragdoll read-back;
/// - **update:** scripts' `on_begin_play` / `on_tick` (reloading changed modules when
///   `hot_reload` is on), engine requests, animation and particles, sockets, UI images,
///   changed textures and models (when `hot_reload` is on);
/// - **post-update:** transform propagation.
///
/// With a frame time equal to the fixed step (as in replays and headless runs), this is
/// exactly one physics step followed by the scripts, as in earlier versions.
pub fn add_game_systems(schedule: &mut Schedule, hot_reload: bool) {
    use labels::*;
    // The renderer's frame half is what a render thread takes (Phase 23), so an exclusive
    // system that reaches the renderer says so: in a debug build one that does not panics with
    // its name. Asking whether the world is drawn at all is `ackee_render::is_headless`, which
    // needs no renderer.
    schedule.guard_resource::<Renderer>();
    schedule.add_system(
        Stage::PostUpdate,
        system(|world: &mut World| {
            draw_physics_debug(world);
            draw_gameplay_debug(world);
        })
        .label(PHYSICS_DEBUG)
        .resource_mut::<Renderer>(),
    );
    schedule.add_system(
        Stage::PostUpdate,
        system(crate::audio::update_spatial_audio)
            .label(SPATIAL_AUDIO)
            .after(TRANSFORMS),
    );
    schedule.add_system(
        Stage::PostUpdate,
        // Synths (Phase 64) are heard from where the listener now is.
        system(crate::synths::update_synths).after(SPATIAL_AUDIO),
    );
    schedule.add_system(
        Stage::PostUpdate,
        // Splines' world curves follow their entities (Phase 78b).
        system(crate::splines::update_spline_paths).after(TRANSFORMS),
    );
    schedule.add_system(
        Stage::PostUpdate,
        // Middleware (Phase 83d) hears from where the listener now is; the debugger's picture
        // (83a) is of the frame's mix, every sound placed.
        system(|world: &mut World| {
            crate::mix_desk::update_middleware(world);
            crate::mix_desk::record_audio_timeline(world);
        })
        .after(SPATIAL_AUDIO),
    );
    schedule.add_system(
        Stage::PostUpdate,
        system(|world: &mut World| {
            attach_opacity_micromaps(world);
            // After the micromaps, which read the models spawned this frame.
            trim_model_cache(world);
        })
        .label(OPACITY_MICROMAPS)
        .resource_mut::<Renderer>(),
    );
    schedule.add_system(
        Stage::PostUpdate,
        system(crate::touch_controls::touch_controls_system)
            .label(TOUCH_CONTROLS)
            .before(PRIVACY_PROMPT),
    );
    schedule.add_system(
        Stage::PostUpdate,
        system(crate::privacy_prompt::privacy_prompt_system).label(PRIVACY_PROMPT),
    );
    schedule.add_system(
        Stage::PostUpdate,
        system(crate::perf_overlay::perf_overlay_system)
            .label(PERF_OVERLAY)
            .after(PRIVACY_PROMPT)
            .resource_mut::<Renderer>(),
    );
    // The drop-down console and its stats (Phase 85c): typed into before anything reads or
    // records input, drawn over the overlay. Neither does anything without a `DevConsole`,
    // which only a development build's window has.
    schedule.add_system(
        Stage::PreUpdate,
        system(crate::dev_console::dev_console_input_system)
            .label(DEV_CONSOLE)
            .before(PLATFORM_SERVICES)
            .before(NET_RECEIVE)
            .before(INPUT_REPLAY),
    );
    schedule.add_system(
        Stage::PostUpdate,
        system(crate::dev_console::dev_console_draw_system)
            .after(PERF_OVERLAY)
            .resource_mut::<Renderer>(),
    );
    schedule.add_system(
        Stage::PostUpdate,
        // The audio console variables, when one changes (Phase 85b).
        system(crate::dev_console::apply_cvar_effects).before(SPATIAL_AUDIO),
    );
    schedule
        .add_system(
            Stage::PreUpdate,
            // The store's callbacks, and last frame's achievements and stats sent (Phase 44b).
            // Typed saves (Phase 87e) the worker finished go to the cloud with them.
            system(|world: &mut World| {
                crate::platform_services::update_platform_services(world);
                crate::typed_saves::update_typed_saves(world);
                crate::cloud_settings::update(world);
            })
            .label(PLATFORM_SERVICES)
            .before(NET_RECEIVE),
        )
        .add_system(
            Stage::PreUpdate,
            // Spawns and despawns replicated entities, which upload and release their meshes
            // and materials.
            system(crate::netplay::net_receive)
                .label(NET_RECEIVE)
                .before(INPUT_REPLAY)
                .resource_mut::<Renderer>(),
        )
        .add_system(
            Stage::PreUpdate,
            system(crate::netplay::net_interpolate)
                .label(NET_INTERPOLATE)
                .after(NET_RECEIVE)
                .before(INPUT_REPLAY),
        )
        .add_system(
            Stage::PreUpdate,
            // A recorded cursor is put back into the pixels of what is drawn.
            system(apply_input_replay)
                .label(INPUT_REPLAY)
                .resource::<Renderer>(),
        )
        .add_system(
            Stage::PreUpdate,
            // Steam Input's controllers into pad slots, before a replay or anything reads them
            // (Phase 60b).
            system(crate::local_players::update_platform_controllers)
                .after(PLATFORM_SERVICES)
                .before(INPUT_REPLAY),
        )
        .add_system(
            Stage::PreUpdate,
            system(update_input_contexts)
                .label(INPUT_CONTEXTS)
                .after(INPUT_REPLAY),
        )
        .add_system(
            Stage::PreUpdate,
            // Local players join, lose and find their pads, and move their contexts (Phase 60a).
            system(crate::local_players::update_local_players).after(INPUT_CONTEXTS),
        )
        .add_system(
            Stage::PostUpdate,
            // What gameplay asked of Steam Input's pads goes to it, before the runner hands
            // the rest to gilrs.
            system(crate::local_players::play_platform_controller_output),
        )
        .add_system(
            Stage::PreUpdate,
            // The world moves back under a camera that strayed (Phase 55c), before anything
            // this frame reads where things are.
            system(crate::world_origin::update_world_origin)
                .after(INPUT_REPLAY)
                .before(PHYSICS_FRAME)
                .resource_mut::<Renderer>(),
        )
        .add_system(
            Stage::PreUpdate,
            system(|world: &mut World| {
                if let Some(physics) = world.resource_mut::<Physics>() {
                    physics.begin_frame();
                }
            })
            .label(PHYSICS_FRAME),
        )
        .add_system(
            Stage::PreUpdate,
            system(crate::terrain_streaming::stream_terrain)
                .label(TERRAIN_STREAMING)
                .after(PHYSICS_FRAME)
                .resource_mut::<Renderer>(),
        )
        .add_system(
            Stage::PreUpdate,
            system(crate::terrain_foliage::update_terrain_foliage)
                .label(TERRAIN_FOLIAGE)
                .after(TERRAIN_STREAMING)
                .resource_mut::<Renderer>(),
        )
        .add_system(
            Stage::PreUpdate,
            // Painted foliage (Phase 77f): made and put up again where its file or the world's
            // origin changed.
            system(crate::painted_foliage::update_painted_foliage)
                .after(TERRAIN_FOLIAGE)
                .resource_mut::<Renderer>(),
        )
        .add_system(
            Stage::FixedUpdate,
            parallel_system(
                SystemAccess::new()
                    .reads::<Transform>()
                    .reads::<ackee_scene::Parent>()
                    .writes::<ackee_scene::hierarchy::Interpolated>(),
                |view: &mut ackee_ecs::SystemWorld<'_>| {
                    ackee_scene::hierarchy::capture_interpolation(view);
                },
            )
            .label(INTERPOLATION),
        )
        .add_system(
            Stage::FixedUpdate,
            parallel_system(
                crate::netplay::net_input_access(),
                |view: &mut ackee_ecs::SystemWorld<'_>| {
                    crate::netplay::net_input(view);
                },
            )
            .label(NET_INPUT)
            // No `.after(INTERPOLATION)`: the two declarations share nothing — interpolation
            // touches components only, this touches resources only — so the order between them
            // is not observable, and dropping the edge lets them run together. Before the
            // property animation and the sequences, which are exclusive: after them it would
            // wait a layer for each, and a sequence's events are gameplay that should see this
            // tick's command as the scripts do.
            .before(PROPERTY_ANIMATION)
            .before(SCRIPTS_FIXED),
        )
        .add_system(
            Stage::FixedUpdate,
            // Exclusive: a track writes any component, through the script host or the engine's
            // registry. After the interpolation has kept last tick's transforms.
            system(crate::property_animation::animate_properties)
                .label(PROPERTY_ANIMATION)
                .after(INTERPOLATION)
                .before(SCRIPTS_FIXED),
        )
        .add_system(
            Stage::FixedUpdate,
            // Exclusive: events call gameplay code, which may do anything.
            system(crate::sequences::play_sequences)
                .label(SEQUENCES)
                .after(PROPERTY_ANIMATION)
                .before(SCRIPTS_FIXED)
                .resource_mut::<Renderer>(),
        )
        .add_system(
            Stage::FixedUpdate,
            system(|world: &mut World| {
                if world.resource::<ScriptHost>().is_some() {
                    ackee_core::profile_scope!("scripts fixed");
                    let _memory = crate::memory_report::SCRIPTS.enter();
                    let step = world
                        .resource::<FixedTime>()
                        .map_or(0.0, FixedTime::step_secs);
                    world.resource_scope::<ScriptHost, _>(|world, host| {
                        host.fixed_update(world, step);
                    });
                }
            })
            .label(SCRIPTS_FIXED)
            // Gameplay may do anything, the renderer included.
            .resource_mut::<Renderer>(),
        )
        .add_system(
            Stage::FixedUpdate,
            system(crate::perception::update_perception)
                .label(PERCEPTION)
                .after(SCRIPTS_FIXED),
        )
        .add_system(
            Stage::FixedUpdate,
            // Exclusive: a tree's tasks are gameplay and engine functions that may touch
            // anything. Before the animation, so a montage a task starts plays this step.
            // State graphs (Phase 87a) step straight after the trees, in entity order.
            system(|world: &mut World| {
                crate::behaviour::update_behaviours(world);
                crate::state_machines::update_state_machines(world);
            })
            .label(BEHAVIOURS)
            .after(PERCEPTION)
            .before(ANIMATION_FIXED)
            .resource_mut::<Renderer>(),
        )
        .add_system(
            Stage::FixedUpdate,
            parallel_system(
                crate::weather::weather_access(),
                |view: &mut ackee_ecs::SystemWorld<'_>| {
                    crate::weather::update_weather(view);
                },
            )
            .label(WEATHER)
            // Before the animation, and through it before the hair, the cloth and the
            // physics: everything that is blown by the wind should be blown by this tick's
            // wind rather than by last tick's.
            .before(ANIMATION_FIXED),
        )
        .add_system(
            Stage::FixedUpdate,
            // Exclusive: it reads entity transforms through the hierarchy, spawns storms and
            // writes the weather and the wind. A handful of volumes and storms a level.
            system(crate::weather_map::update_map)
                .label(WEATHER_MAP)
                .after(WEATHER)
                .before(SURFACE_STATE)
                .before(WIND_FIELD)
                .before(WEATHER_EVENTS)
                .before(ANIMATION_FIXED),
        )
        .add_system(
            Stage::FixedUpdate,
            system(crate::weather_map::apply_forecast).after(WEATHER_MAP),
        )
        .add_system(
            Stage::FixedUpdate,
            parallel_system(
                crate::surface::surface_access(),
                |view: &mut ackee_ecs::SystemWorld<'_>| {
                    crate::surface::update_surface(view);
                },
            )
            .label(SURFACE_STATE)
            .after(WEATHER)
            // Before the terrain colliders, so a tile built this tick is built with the
            // friction this tick's wetness asks for rather than last tick's.
            .before(TERRAIN_COLLIDERS),
        )
        .add_system(
            Stage::FixedUpdate,
            parallel_system(
                crate::surface::surface_tracks_access(),
                |view: &mut ackee_ecs::SystemWorld<'_>| {
                    crate::surface::update_surface_tracks(view);
                },
            )
            .label(SURFACE_TRACKS)
            .after(SURFACE_STATE),
        )
        .add_system(
            Stage::FixedUpdate,
            // Exclusive rather than parallel: the snapshot has to exist before it can be
            // written and a view cannot insert a resource. The work is a walk of the zones,
            // of which a level has a handful.
            system(crate::wind::update_wind_field)
                .label(WIND_FIELD)
                .after(WEATHER)
                // Through the animation, before the hair, the cloth and the particles: what
                // is blown this tick is blown by this tick's field.
                .before(ANIMATION_FIXED),
        )
        .add_system(
            Stage::FixedUpdate,
            // Exclusive rather than parallel: it runs graph handlers, which are gameplay and
            // may touch anything. It is cheap where nothing happened, which is most ticks.
            system(crate::weather::update_weather_events)
                .label(WEATHER_EVENTS)
                .after(WEATHER)
                .before(ANIMATION_FIXED)
                .resource_mut::<Renderer>(),
        )
        .add_system(
            Stage::FixedUpdate,
            // Exclusive: it spawns and despawns entities and uploads a mesh, which is two
            // things a declared access cannot say. After the events, so that a graph handler
            // reacting to `Lightning` has already run by the time the bolt is in the world.
            system(crate::lightning::update_lightning)
                .label(LIGHTNING)
                .after(WEATHER_EVENTS)
                .before(ANIMATION_FIXED)
                .resource_mut::<Renderer>(),
        )
        .add_system(
            Stage::FixedUpdate,
            parallel_system(
                SystemAccess::new()
                    .writes::<ackee_render::animation::Animator>()
                    .resource::<FixedTime>(),
                |view: &mut ackee_ecs::SystemWorld<'_>| {
                    let step = view
                        .resource::<FixedTime>()
                        .map_or(0.0, FixedTime::step_secs);
                    crate::animation::update_animations_fixed(view, step);
                },
            )
            .label(ANIMATION_FIXED),
        )
        .add_system(
            Stage::FixedUpdate,
            system(crate::animation_graph::update_animation_graphs)
                .label(ANIMATION_GRAPHS)
                .after(ANIMATION_FIXED),
        )
        .add_system(
            Stage::FixedUpdate,
            system(crate::faces::update_faces)
                .label(FACES)
                .after(ANIMATION_GRAPHS),
        )
        .add_system(
            Stage::FixedUpdate,
            system(crate::rigs::update_rigs)
                .label(CHARACTER_RIGS)
                .after(FACES)
                .before(RAGDOLL_DRIVE),
        )
        .add_system(
            Stage::FixedUpdate,
            system(ackee_ragdoll::drive_ragdolls)
                .label(RAGDOLL_DRIVE)
                .after(ANIMATION_GRAPHS),
        )
        .add_system(
            Stage::FixedUpdate,
            parallel_system(
                crate::terrain_physics::terrain_collider_access(),
                |view: &mut ackee_ecs::SystemWorld<'_>| {
                    crate::terrain_physics::update_terrain_colliders(view);
                },
            )
            .label(TERRAIN_COLLIDERS)
            .after(RAGDOLL_DRIVE)
            .before(PHYSICS),
        )
        .add_system(Stage::PostUpdate, system(crate::water::update_surfaces))
        .add_system(
            Stage::FixedUpdate,
            system(crate::water::sync_water)
                .label(WATER)
                .after(TERRAIN_COLLIDERS)
                .before(PHYSICS),
        )
        .add_system(
            Stage::FixedUpdate,
            system(crate::water::update_water_ambience).after(WATER),
        )
        .add_system(
            Stage::FixedUpdate,
            // Exclusive: effects change attributes on any entity, and smart objects ask whether
            // their users are still alive. Before gameplay's own fixed update reads them.
            // Abilities (Phase 87b) move on before the effects they applied run down; the
            // match (87d) after them.
            system(|world: &mut World| {
                crate::abilities::update(world);
                crate::gameplay::update_effects(world);
                crate::gameplay::update_smart_objects(world);
                crate::game_rules::update_rules(world);
            })
            .label(GAMEPLAY_FRAMEWORKS),
        )
        .add_system(
            Stage::FixedUpdate,
            // 2D physics (Phase 58b), for a scene that asks for it: after gameplay's
            // frameworks, as 3D physics is.
            system(crate::two_d::step_physics_2d)
                .label(PHYSICS_2D)
                .after(GAMEPLAY_FRAMEWORKS),
        )
        .add_system(
            Stage::FixedUpdate,
            system(|world: &mut World| {
                if world.resource::<Physics>().is_some() {
                    ackee_core::profile_scope!("physics");
                    let _memory = crate::memory_report::PHYSICS.enter();
                    let (events, impacts) = world.resource_scope::<Physics, _>(|world, physics| {
                        let before = PhysicsEventCounts::of(physics);
                        physics.step_fixed(world);
                        let impacts = crate::impact_sounds::impacts(physics, before.forces);
                        (physics_events(physics, before), impacts)
                    });
                    crate::impact_sounds::play(world, &impacts);
                    if !events.is_empty()
                        && let Some(host) = world.resource_mut::<ScriptHost>()
                    {
                        host.publish(events);
                    }
                }
            })
            .label(PHYSICS),
        )
        .add_system(
            Stage::FixedUpdate,
            // Destructibles are made of their pieces before the step that first sees them.
            system(crate::destruction::activate_destructibles)
                .after(GAMEPLAY_FRAMEWORKS)
                .before(PHYSICS)
                .resource_mut::<Renderer>(),
        )
        .add_system(
            Stage::FixedUpdate,
            system(crate::destruction::update_destruction)
                .label(DESTRUCTION)
                .after(PHYSICS)
                .resource_mut::<Renderer>(),
        )
        .add_system(
            Stage::FixedUpdate,
            // Gameplay cameras (Phase 87c): rigs follow where their targets ended up this
            // step. Exclusive: a spring arm asks the physics, and a rig moves a camera.
            system(crate::gameplay_cameras::update_cameras)
                .label(GAMEPLAY_CAMERAS)
                .after(DESTRUCTION),
        )
        .add_system(
            Stage::FixedUpdate,
            // Cinematic cameras (Phase 81b): after the gameplay rigs, so a cinematic camera
            // aims at where its target ended up this step. Exclusive: it moves a camera and
            // reads any entity by path.
            system(crate::cine_cameras::update_cine_cameras)
                .label(CINE_CAMERAS)
                .after(GAMEPLAY_CAMERAS),
        )
        .add_system(
            Stage::FixedUpdate,
            // The take recorder (Phase 81d): where its targets and the camera ended the tick.
            system(crate::take_recorder::record_take)
                .label(TAKE_RECORDER)
                .after(CINE_CAMERAS),
        )
        .add_system(
            Stage::FixedUpdate,
            system(crate::soft_bodies::update_soft_bodies)
                .after(DESTRUCTION)
                .resource_mut::<Renderer>(),
        )
        .add_system(
            Stage::FixedUpdate,
            // Crowds (Phase 63b): made once the renderer can take their textures, then played
            // on by the step.
            system(|world: &mut World| {
                crate::render_extras::activate_vat_crowds(world);
                // Crowds that walk (Phase 67) move their members before they play on.
                crate::crowds::activate_crowds(world);
                crate::crowds::step_crowds(world);
                crate::render_extras::step_vat_crowds(world);
            })
            .label(VAT_CROWDS)
            .after(ANIMATION_FIXED),
        )
        .add_system(
            Stage::PostUpdate,
            system(crate::render_extras::draw_vat_crowds)
                .after(TRANSFORMS)
                .resource_mut::<Renderer>(),
        )
        .add_system(
            Stage::PostUpdate,
            // Impostors for models (Phase 51g), baked once their meshes are in.
            system(crate::impostors::bake_pending).resource_mut::<Renderer>(),
        )
        .add_system(
            Stage::FixedUpdate,
            // Exclusive, and in handle order: audio stays off the parallel tick (Phase 31a),
            // and the rays see this tick's bodies.
            system(crate::sound_occlusion::update_sound_occlusion)
                .label(SOUND_OCCLUSION)
                .after(PHYSICS),
        )
        .add_system(
            Stage::FixedUpdate,
            system(|world: &mut World| {
                let step = world
                    .resource::<FixedTime>()
                    .map_or(0.0, FixedTime::step_secs);
                ackee_ragdoll::read_back_ragdolls(world, step);
            })
            .label(RAGDOLL_READBACK),
        )
        .add_system(
            Stage::FixedUpdate,
            system(crate::hair::update_hair)
                .label(HAIR)
                .after(RAGDOLL_READBACK)
                .resource_mut::<Renderer>(),
        )
        .add_system(
            Stage::FixedUpdate,
            system(crate::cloth::update_cloth)
                .label(CLOTH)
                .after(HAIR)
                .after(RAGDOLL_READBACK)
                .resource_mut::<Renderer>(),
        )
        .add_system(
            Stage::FixedUpdate,
            system(crate::netplay::net_tick)
                .label(NET_TICK)
                .after(RAGDOLL_READBACK),
        )
        .add_system(
            Stage::FixedUpdate,
            system(crate::audio::update_delayed_sounds).label(AUDIO_DELAYED),
        )
        .add_system(
            Stage::FixedUpdate,
            system(crate::audio::update_ambience)
                .label(AMBIENCE)
                .after(AUDIO_DELAYED),
        )
        .add_system(
            Stage::FixedUpdate,
            system(crate::reverb_zones::update_reverb_zones)
                .label(REVERB_ZONES)
                .after(AMBIENCE),
        )
        .add_system(
            Stage::FixedUpdate,
            // Control buses (Phase 83e) move on the fixed tick.
            system(crate::mix_desk::tick_modulation).after(REVERB_ZONES),
        )
        .add_system(
            Stage::Update,
            system(move |world: &mut World| {
                if world.resource::<ScriptHost>().is_some() {
                    ackee_core::profile_scope!("scripts");
                    let _memory = crate::memory_report::SCRIPTS.enter();
                    let dt = world.resource::<Time>().map_or(0.0, Time::delta_secs);
                    world.resource_scope::<ScriptHost, _>(|world, host| {
                        if hot_reload {
                            host.poll_hot_reload(world);
                        }
                        host.update(world, dt);
                    });
                }
            })
            .label(SCRIPTS)
            .resource_mut::<Renderer>(),
        )
        .add_system(
            Stage::Update,
            // A sequence's fade over the frame (Phase 81a), under the captions.
            system(crate::sequences::draw_fade)
                .label(SEQUENCE_FADE)
                .after(SCRIPTS),
        )
        .add_system(
            Stage::Update,
            // Accessibility (Phase 59e): the player's filter and UI scale, and captions drawn
            // after gameplay's own UI.
            system(crate::accessibility::update_accessibility)
                .after(SCRIPTS)
                .after(SEQUENCE_FADE)
                .resource_mut::<Renderer>(),
        )
        .add_system(
            Stage::Update,
            // Tilemaps drawn again when their tiles change or turn a frame, and 2D skeletons
            // posed (Phase 58), after gameplay has changed them this frame.
            system(crate::two_d::update_2d).after(SCRIPTS),
        )
        .add_system(
            Stage::Update,
            // A session over the store's relay that gameplay asked for (Phase 44c).
            system(crate::platform_services::start_relay_sessions)
                .label(RELAY_SESSIONS)
                .after(SCRIPTS),
        )
        .add_system(
            Stage::Update,
            // Streaming volumes ask for their levels' preloads and add and remove them by where
            // the sources are (Phase 43c): after the scripts have moved them.
            system(crate::level_streaming::update_level_streaming)
                .label(LEVEL_STREAMING)
                .after(SCRIPTS),
        )
        .add_system(
            Stage::Update,
            // The streaming grid loads, adds and removes its cells and draws the far ones' HLOD
            // (Phase 77): after the volumes, before the preloads it asks for move along.
            system(crate::world_grid::update_world_grid)
                .label(WORLD_GRID)
                .after(SCRIPTS)
                .after(LEVEL_STREAMING)
                .resource_mut::<Renderer>(),
        )
        .add_system(
            Stage::Update,
            // A scene change preloads its scene and becomes a load once that is done (Phase
            // 43d): after the scripts that ask for it and draw its loading screen.
            system(crate::scene_change::update_scene_change)
                .label(SCENE_CHANGE)
                .after(SCRIPTS),
        )
        .add_system(
            Stage::Update,
            // The preloads gameplay asked for start on the I/O workers, and the ones running move
            // along (Phase 32b): after the scripts that ask, before the requests that spawn.
            system(crate::preload::update_preloads)
                .label(PRELOADS)
                .after(SCRIPTS)
                .after(LEVEL_STREAMING)
                .after(WORLD_GRID)
                .after(SCENE_CHANGE)
                .resource_mut::<Renderer>(),
        )
        .add_system(
            Stage::Update,
            // Prefab spawns, scene loads and despawns upload and release what they draw.
            system(process_requests)
                .label(ENGINE_REQUESTS)
                .after(PRELOADS)
                .resource_mut::<Renderer>(),
        )
        .add_system(
            Stage::Update,
            // Runtime procedural volumes make and drop their cells around the streaming sources
            // (Phase 79d), within each one's budget: after the requests that spawn, so the
            // sources stand where this frame put them.
            system(crate::procedural::update_procedural)
                .label(PROCEDURAL)
                .after(ENGINE_REQUESTS)
                .resource_mut::<Renderer>(),
        )
        .add_system(
            Stage::Update,
            system(|world: &mut World| {
                ackee_net::assign_net_ids(world);
            })
            .label(NET_IDS)
            .after(ENGINE_REQUESTS),
        )
        .add_system(
            Stage::Update,
            parallel_system(
                SystemAccess::new()
                    .writes::<ackee_render::animation::Animator>()
                    .writes::<ackee_render::SkinnedMeshRenderer>()
                    .writes::<ackee_render::animation::SpriteAnimator>()
                    .writes::<ackee_render::Sprite>()
                    .writes::<MorphWeights>()
                    .writes::<ParticleEmitter>()
                    .writes::<ackee_render::SmokeVolume>()
                    .reads::<Transform>()
                    .reads::<ackee_scene::Parent>()
                    // The animation level of detail measures each animator against the active
                    // cameras and staggers it by the frame.
                    .reads::<Camera>()
                    .resource::<Time>()
                    .resource::<ackee_render::animation::AnimationLod>()
                    // The wind the frame's new particles are born into: this tick's field
                    // where the fixed stage has made one, and the bare resource where it has
                    // not (a world that never steps the fixed stage).
                    .resource::<crate::wind::WindField>()
                    .resource::<crate::simulation::Wind>()
                    .commands(),
                |view: &mut ackee_ecs::SystemWorld<'_>| {
                    let seconds = view.resource::<Time>().map_or(0.0, Time::delta_secs);
                    crate::animation::update_animations(view, seconds);
                    crate::animation::update_sprite_animations(view, seconds);
                    update_particles(view, seconds);
                    update_smoke_volumes(view, seconds);
                },
            )
            .label(ANIMATION),
        )
        .add_system(
            Stage::Update,
            // Effects' CPU modules (Phase 76b), after the update that aged and emitted the
            // particles and before anything collides them: each emitter's modules see only that
            // emitter, so the walk splits over threads.
            parallel_system(
                SystemAccess::new()
                    .writes::<ParticleEmitter>()
                    .writes::<crate::effects::CpuModules>()
                    .resource::<Time>(),
                |view: &mut ackee_ecs::SystemWorld<'_>| {
                    let seconds = view.resource::<Time>().map_or(0.0, Time::delta_secs);
                    crate::effects::update_cpu_modules(view, seconds);
                },
            )
            .label(EFFECT_MODULES)
            .after(ANIMATION),
        )
        .add_system(
            Stage::Update,
            // Data channels (Phase 76d): this frame's events burst from their pools.
            system(|world: &mut World| {
                let seconds = world.resource::<Time>().map_or(0.0, Time::delta_secs);
                crate::effects::drain_channels(world, seconds);
            })
            .label(EFFECT_CHANNELS)
            .after(EFFECT_MODULES),
        )
        .add_system(
            Stage::Update,
            // Exclusive: the physics is a resource the parallel particle walk cannot hold
            // (Phase 41c). After the update that moved the particles.
            // The renderer too: the depth hits it read back are applied first (Phase 41c).
            system(collide_particles)
                .label(PARTICLE_COLLISION)
                .after(ANIMATION)
                .after(EFFECT_CHANNELS)
                .resource_mut::<Renderer>(),
        )
        .add_system(
            Stage::Update,
            parallel_system(
                crate::characters::socket_access(),
                |view: &mut ackee_ecs::SystemWorld<'_>| {
                    crate::characters::update_sockets(view);
                },
            )
            .label(SOCKETS)
            .after(ANIMATION),
        )
        .add_system(
            Stage::Update,
            parallel_system(
                SystemAccess::new()
                    .writes::<ackee_render::TrailRenderer>()
                    .reads::<Transform>()
                    .reads::<ackee_scene::Parent>()
                    .resource::<Time>(),
                |view: &mut ackee_ecs::SystemWorld<'_>| {
                    let seconds = view.resource::<Time>().map_or(0.0, Time::delta_secs);
                    update_trails(view, seconds);
                },
            )
            .label(TRAILS)
            .after(SOCKETS),
        )
        .add_system(
            Stage::Update,
            // After gameplay has drawn this frame's UI, so its icons resolve and its images
            // load in the frame that asks for them.
            system(prepare_ui_images)
                .label(UI_IMAGES)
                .after(SCRIPTS)
                .resource_mut::<Renderer>(),
        )
        .add_system(
            Stage::PostUpdate,
            parallel_system(
                crate::netplay::net_smooth_access(),
                |view: &mut ackee_ecs::SystemWorld<'_>| {
                    crate::netplay::net_smooth(view);
                },
            )
            .label(NET_SMOOTH)
            .after(TRANSFORMS),
        )
        // `net send` stays exclusive, and not for want of trying. It replicates whatever
        // component types the `ReplicationRegistry` was built from, which is decided at runtime
        // from the scene and the loaded modules, so there is no static list for a
        // `SystemAccess` to name. Declaring it would need an access meaning "reads every
        // component", and that would buy nothing today: it writes `ClientSession`, as `net
        // smooth` does, so the two conflict however either is declared.
        .add_system(
            Stage::PostUpdate,
            system(crate::netplay::net_send)
                .label(NET_SEND)
                .after(TRANSFORMS),
        )
        // Voice chat: the microphone into packets before they are sent, and the voices heard
        // into their streams, from where the speakers stand now (Phase 61c).
        .add_system(
            Stage::PostUpdate,
            system(crate::voice_chat::update_voice)
                .after(TRANSFORMS)
                .before(NET_SEND),
        );
    if hot_reload {
        schedule.add_system(
            Stage::Update,
            system(reload_changed_render_assets)
                .label(RENDER_ASSET_RELOAD)
                .resource_mut::<Renderer>(),
        );
    }
    schedule.add_system(
        Stage::PostUpdate,
        system(crate::weather::update_sun_and_moon)
            .label(SUN_AND_MOON)
            .before(TRANSFORMS),
    );
    // The year's colours and seasonal emitters (Phase 53e).
    schedule.add_system(
        Stage::PostUpdate,
        system(crate::weather_map::update_seasons)
            .after(SUN_AND_MOON)
            .resource_mut::<Renderer>(),
    );
    // Rainbows, cirrus, the horizon band and lens drops (Phase 53g).
    schedule.add_system(
        Stage::PostUpdate,
        system(crate::weather_map::feed_sky_events).after(SUN_AND_MOON),
    );
    schedule.add_system(
        Stage::PostUpdate,
        system(crate::probe_keyframes::update_probe_keyframes)
            .label(PROBE_KEYFRAMES)
            .after(SUN_AND_MOON)
            .before(TRANSFORMS)
            .resource_mut::<Renderer>(),
    );
    schedule.add_system(
        Stage::PostUpdate,
        system(crate::surface::feed_surface_parameters)
            .label(SURFACE_PARAMETERS)
            .before(TRANSFORMS)
            .resource_mut::<Renderer>(),
    );
    schedule.add_system(
        Stage::PostUpdate,
        system(|world: &mut World| {
            crate::navigation::serve_rebuilds(world);
        })
        .label(NAVIGATION)
        .before(TRANSFORMS),
    );
    schedule.add_system(
        Stage::PostUpdate,
        system(|world: &mut World| {
            crate::navigation::draw_navigation_debug(world);
        })
        .label(NAVIGATION_DEBUG)
        .after(NAVIGATION)
        .resource_mut::<Renderer>(),
    );
    schedule.add_system(
        Stage::PostUpdate,
        system(ackee_scene::hierarchy::propagate_changed_transforms).label(TRANSFORMS),
    );
    schedule.add_system(
        Stage::PostUpdate,
        system(crate::render_volumes::update_render_volumes)
            .label(RENDER_VOLUMES)
            .after(TRANSFORMS)
            .resource_mut::<Renderer>(),
    );
    // A sky blend a volume or gameplay started, a frame's step of it (Phase 50).
    schedule.add_system(
        Stage::PostUpdate,
        system(crate::sky::update_sky)
            .after(RENDER_VOLUMES)
            .resource_mut::<Renderer>(),
    );
    // The night's stars, Milky Way and moon phase from the weather's clock (Phase 50e).
    schedule.add_system(
        Stage::PostUpdate,
        system(crate::sky::update_night_sky)
            .after(SUN_AND_MOON)
            .resource_mut::<Renderer>(),
    );
}

/// Physics debug drawing: while `enabled`, the physics debug lines for `mode` are drawn every
/// frame (on top of the scene with `on_top`). The player toggles it with F3.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PhysicsDebugDraw {
    pub enabled: bool,
    pub mode: ackee_physics::PhysicsDebugMode,
    pub on_top: bool,
}

/// Queues this frame's physics debug lines with the renderer, when [`PhysicsDebugDraw`] is
/// enabled. Returns how many.
pub fn draw_physics_debug(world: &mut World) -> usize {
    let Some(settings) = world
        .resource::<PhysicsDebugDraw>()
        .copied()
        .filter(|s| s.enabled)
    else {
        return 0;
    };
    if ackee_render::is_headless(world) {
        return 0;
    }
    let Some(physics) = world.resource_mut::<Physics>() else {
        return 0;
    };
    let lines = physics.debug_lines(settings.mode);
    let count = lines.len();
    world
        .resource_mut::<Renderer>()
        .expect("checked above")
        .draw_debug_lines(lines.into_iter().map(|line| ackee_render::DebugLine {
            from: line.from,
            to: line.to,
            color: line.color,
            on_top: settings.on_top,
        }));
    count
}

/// Takes the frame's gameplay debug lines (ABI 1.22's `debug_line`) out of their queue: all of
/// them, or none where `[debug] lines` is off. The queue is empty afterwards either way, so a
/// line lasts one frame.
pub fn take_gameplay_debug_lines(world: &mut World) -> Vec<ackee_render::DebugLine> {
    let enabled = world
        .resource::<ackee_scene::DebugLineSettings>()
        .is_none_or(|settings| settings.enabled);
    let Some(queue) = world.resource_mut::<ackee_scene::DebugLines>() else {
        return Vec::new();
    };
    let lines = std::mem::take(&mut queue.lines);
    if !enabled {
        return Vec::new();
    }
    lines
        .into_iter()
        .map(|line| ackee_render::DebugLine {
            from: Vec3::from_array(line.from),
            to: Vec3::from_array(line.to),
            color: line.color,
            on_top: line.on_top,
        })
        .collect()
}

/// Queues this frame's gameplay debug lines with the renderer, beside the physics ones. Unlike
/// those they are drawn in a headless run too: gameplay asked for them, and a run in either
/// language draws the same ones. Returns how many.
pub fn draw_gameplay_debug(world: &mut World) -> usize {
    let lines = take_gameplay_debug_lines(world);
    let count = lines.len();
    if count > 0
        && let Some(renderer) = world.resource_mut::<Renderer>()
    {
        renderer.draw_debug_lines(lines);
    }
    count
}

/// The component name physics events are published under.
pub const PHYSICS_EVENTS: &str = "physics";

/// How many events physics had collected before a step, so the step's own can be told apart.
#[derive(Clone, Copy)]
struct PhysicsEventCounts {
    contacts: usize,
    forces: usize,
    broken: usize,
}

impl PhysicsEventCounts {
    fn of(physics: &Physics) -> Self {
        Self {
            contacts: physics.events().len(),
            forces: physics.force_events().len(),
            broken: physics.broken_joints().len(),
        }
    }
}

/// A step's physics events as registry events, on both entities involved (component
/// [`PHYSICS_EVENTS`]):
///
/// - `CollisionBegin(other)` / `CollisionEnd(other)` for solid contacts;
/// - `TriggerEnter(other)` / `TriggerExit(other)` when either collider is a sensor;
/// - `ContactForce(other, magnitude, force)` for colliders with a `force_event_threshold`
///   (`force` pushes the receiving entity);
/// - `JointBroken(other)` on the entity whose joint broke (other is 0 for the world).
fn physics_events(
    physics: &Physics,
    before: PhysicsEventCounts,
) -> Vec<ackee_script_host::ScriptEvent> {
    use ackee_reflect::PropertyValue;
    let event =
        |entity: Entity, name: &str, args: Vec<PropertyValue>| ackee_script_host::ScriptEvent {
            entity,
            component: PHYSICS_EVENTS.to_owned(),
            name: name.to_owned(),
            args,
        };
    let other = |entity: Entity| PropertyValue::Entity(entity.to_bits());
    let mut events = Vec::new();
    for contact in &physics.events()[before.contacts..] {
        let name = match (contact.sensor, contact.started) {
            (false, true) => "CollisionBegin",
            (false, false) => "CollisionEnd",
            (true, true) => "TriggerEnter",
            (true, false) => "TriggerExit",
        };
        events.push(event(contact.a, name, vec![other(contact.b)]));
        events.push(event(contact.b, name, vec![other(contact.a)]));
    }
    for force in &physics.force_events()[before.forces..] {
        // Forces only an impact threshold reported are for the impact sounds (Phase 40f).
        if !force.asked {
            continue;
        }
        let magnitude = PropertyValue::F32(force.total_force_magnitude);
        let on_a = force.total_force.to_array();
        let on_b = (-force.total_force).to_array();
        events.push(event(
            force.a,
            "ContactForce",
            vec![other(force.b), magnitude.clone(), PropertyValue::Vec3(on_a)],
        ));
        events.push(event(
            force.b,
            "ContactForce",
            vec![other(force.a), magnitude, PropertyValue::Vec3(on_b)],
        ));
    }
    for broken in &physics.broken_joints()[before.broken..] {
        let other = PropertyValue::Entity(broken.other.map_or(0, Entity::to_bits));
        events.push(event(broken.entity, "JointBroken", vec![other]));
    }
    events
}

/// A schedule with just the gameplay systems (for hosts that drive frames themselves,
/// such as the editor's play mode).
pub fn game_schedule(hot_reload: bool) -> Schedule {
    let mut schedule = Schedule::new();
    add_game_systems(&mut schedule, hot_reload);
    schedule
}

/// The scene's environment settings, as last applied.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SceneEnvironment(pub EnvironmentDesc);

impl GamePlugin {
    /// Adds the resources gameplay needs: physics, audio, globals, requests, status text,
    /// asset locations, the input map and a script host (unless one exists).
    pub fn insert_resources(&self, world: &mut World) {
        let mut physics = Physics::default();
        physics.set_collision_layers(world, self.physics_layers.clone());
        world.insert_resource(physics);
        if let Some(fixed) = world.resource_mut::<FixedTime>() {
            fixed.set_step(self.net.tick_step());
        }
        world.insert_resource(self.net.clone());
        if world.resource::<ackee_net::NetRole>().is_none() {
            world.insert_resource(ackee_net::NetRole::Standalone);
        }
        world.insert_resource(ackee_net::NetEntityMap::default());
        world.insert_resource(if self.audio_output {
            Audio::new()
        } else {
            Audio::silent()
        });
        world.insert_resource(crate::audio::DelayedSounds::default());
        world.insert_resource(crate::audio::Ambience::default());
        world.insert_resource(crate::reverb_zones::BusReverbs::default());
        world.insert_resource(crate::sound_occlusion::OcclusionConfig::default());
        world.insert_resource(Globals::default());
        world.insert_resource(EngineRequests::default());
        world.insert_resource(save_peeker(self.assets.clone()));
        // Where ABI 1.49's `save_delete` finds the slots it deletes.
        world.insert_resource(ackee_scene::SaveDir(self.assets.save_dir.clone()));
        let mut settings = load_player_settings(&self.assets);
        crate::cloud_settings::start(world, &self.assets.save_dir, &mut settings);
        apply_privacy(&settings);
        world.insert_resource(settings);
        // The player's own volumes (an options menu's sliders), as the last run left them.
        crate::audio::apply_saved_bus_volumes(world);
        world.insert_resource(StatusText::default());
        world.insert_resource(SceneEnvironment::default());
        world.insert_resource(GameRandom(Rng::new(1)));
        world.insert_resource(crate::sound_containers::SoundRandom::for_seed(1));
        world.insert_resource(UiCanvas::default());
        world.insert_resource(ackee_render::ui::UiTextures::default());
        // Fonts gameplay loads are relative to the asset directory; the runner adds the
        // project's fallback chain (`[ui] fonts`) after this.
        if world.resource::<ackee_render::text::UiFonts>().is_none() {
            world.insert_resource(ackee_render::text::UiFonts::new(self.assets.root.clone()));
        } else if let Some(fonts) = world.resource_mut::<ackee_render::text::UiFonts>() {
            fonts.set_root(self.assets.root.clone());
        }
        world.insert_resource(ackee_scene::DebugLines::default());
        if world.resource::<ackee_scene::DebugLineSettings>().is_none() {
            world.insert_resource(ackee_scene::DebugLineSettings::default());
        }
        if world.resource::<ackee_platform::KeyboardLayout>().is_none() {
            world.insert_resource(ackee_platform::KeyboardLayout::default());
        }
        if world.resource::<ackee_platform::TextCapture>().is_none() {
            world.insert_resource(ackee_platform::TextCapture::default());
        }
        world.insert_resource(self.assets.clone());
        world.insert_resource(crate::engine_components::engine_components());
        let map = match &self.input_map {
            Some(path) => InputMap::load(path).unwrap_or_else(|e| {
                ackee_core::log::error!(%e, "using an empty input map");
                InputMap::default()
            }),
            None => InputMap::default(),
        };
        let mut map = map;
        // The player's own bindings (Phase 54d), as the last run left them.
        let bindings = bindings_path(&self.assets);
        if bindings.exists() {
            match ackee_platform::InputOverrides::load(&bindings) {
                Ok(overrides) => map.set_overrides(overrides),
                Err(error) => ackee_core::log::warn!(%error, "unreadable bindings"),
            }
        }
        world.insert_resource(map);
        // Its on-screen controls, for a touch device (Phase 100A15).
        crate::touch_controls::install(world);
        crate::character_api::ensure_script_host(world);
    }
}

/// Applies recorded input for the current frame, if an [`InputReplay`] is present.
pub fn apply_input_replay(world: &mut World) {
    let frame = world
        .resource::<Time>()
        .map_or(0, Time::frame)
        .saturating_sub(1);
    if let Some(replay) = world.remove_resource::<InputReplay>() {
        // A recorded cursor is in UI units and has to be put back into pixels, which needs a
        // window's size. A headless run has no window; what it renders into stands in.
        let rendered = world.resource::<Renderer>().map(Renderer::size);
        if let Some(input) = world.resource_mut::<Input>() {
            if let (None, Some((width, height))) = (input.window_size(), rendered) {
                input.set_window_size(ackee_core::math::Vec2::new(width as f32, height as f32));
            }
            // Nor does a simulation, which renders nothing: the size a replay is written for.
            if input.window_size().is_none() && !replay.0.touches.is_empty() {
                input.set_window_size(ackee_core::math::Vec2::new(1280.0, 720.0));
            }
            replay.0.apply(frame, input);
        }
        // The frame's fingers, now that they are down: on the on-screen controls, where the
        // screen puts them, and as gestures (Phase 100A14).
        crate::touch_controls::lay_out(world);
        let delta = world
            .resource::<Time>()
            .map_or(0.0, |t| t.delta().as_secs_f64());
        if let Some(input) = world.resource_mut::<Input>() {
            input.advance_touch(delta);
        }
        // A replay presses what the player pressed: with the bindings it was recorded with, and
        // the map's own where it was recorded with none.
        let bindings = replay.0.bindings.clone().unwrap_or_default();
        if let Some(map) = world.resource_mut::<InputMap>()
            && *map.overrides() != bindings
        {
            map.set_overrides(bindings);
            map.take_bindings_changed();
        }
        world.insert_resource(replay);
    }
}

/// How deep sub-emitters go: an emitter's sub-emitter's sub-emitter, and no further.
const SUB_EMITTER_DEPTH: u32 = 3;

/// An emitter for `desc`, its texture loaded and its sub-emitters read from their
/// `*.particles.ron` files (Phase 41c). A sub-emitter file that does not load is logged and
/// left out.
pub(crate) fn build_emitter(
    world: &mut World,
    asset_root: &Path,
    desc: ackee_scene::format::ParticlesDesc,
    seed: u64,
    depth: u32,
) -> ParticleEmitter {
    let texture = desc
        .texture
        .as_ref()
        .and_then(|file| load_texture(world, &asset_root.join(file)));
    let subs = if depth < SUB_EMITTER_DEPTH {
        desc.sub_emitters
            .iter()
            .filter_map(|sub| {
                let path = asset_root.join(&sub.particles);
                let loaded = ackee_vfs::read_to_string(&path)
                    .map_err(|e| e.to_string())
                    .and_then(|text| {
                        ron::from_str::<ackee_scene::format::ParticlesDesc>(&text).map_err(|e| e.to_string())
                    });
                match loaded {
                    Ok(child) => {
                        let texture = child
                            .texture
                            .as_ref()
                            .and_then(|file| load_texture(world, &asset_root.join(file)));
                        let mesh = child
                            .mesh
                            .as_ref()
                            .and_then(|m| particle_mesh(world, asset_root, m));
                        let trail_texture = child
                            .trail
                            .as_ref()
                            .and_then(|t| t.texture.as_ref())
                            .and_then(|file| load_texture(world, &asset_root.join(file)));
                        Some((sub.clone(), child, texture, (mesh, trail_texture)))
                    }
                    Err(error) => {
                        ackee_core::log::error!(%error, path = %path.display(), "sub-emitter not loaded");
                        None
                    }
                }
            })
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let mesh = desc
        .mesh
        .as_ref()
        .and_then(|m| particle_mesh(world, asset_root, m));
    let trail_texture = desc
        .trail
        .as_ref()
        .and_then(|t| t.texture.as_ref())
        .and_then(|file| load_texture(world, &asset_root.join(file)));
    let mut emitter = ParticleEmitter::new(desc, texture, seed);
    emitter.mesh = mesh;
    emitter.trail_texture = trail_texture;
    let child_descs: Vec<ackee_scene::format::ParticlesDesc> =
        subs.iter().map(|(_, d, ..)| d.clone()).collect();
    let child_meshes: Vec<_> = subs.iter().map(|(.., mesh)| *mesh).collect();
    emitter.set_sub_emitters(
        subs.into_iter()
            .map(|(sub, desc, texture, _)| (sub, desc, texture))
            .collect(),
    );
    for ((_, child), (mesh, trail_texture)) in emitter.children.iter_mut().zip(child_meshes) {
        child.mesh = mesh;
        child.trail_texture = trail_texture;
    }
    // A sub-emitter's own sub-emitters, built the same way one level down.
    for ((_, child), desc) in emitter.children.iter_mut().zip(child_descs) {
        if !desc.sub_emitters.is_empty() {
            let built = build_emitter(world, asset_root, desc, 0, depth + 1);
            child.children = built.children;
        }
    }
    emitter
}

/// Particles that collide with the physics scene (Phase 41c): each emitter's last segments,
/// tested against the colliders on the layers its collision names, after the frame's update.
/// Exclusive, as the physics is a resource the parallel particle walk cannot hold.
///
/// First, the depth hits the renderer has read back since the last frame (the Full tier's
/// depth collision) go to the emitters they came from, which bounce, stick or kill those
/// particles as a physics hit would.
pub fn collide_particles(world: &mut World) {
    let depth_hits = world
        .resource_mut::<Renderer>()
        .map(Renderer::take_particle_depth_hits)
        .unwrap_or_default();
    // In entity order, each entity's hits together (they come sorted).
    for chunk in depth_hits.chunk_by(|a, b| a.0 == b.0) {
        let hits: Vec<ackee_render::ParticleDepthHit> = chunk.iter().map(|(_, h)| *h).collect();
        if let Some(emitter) = world.get_mut::<ParticleEmitter>(chunk[0].0) {
            emitter.apply_depth_hits(&hits);
        }
    }
    let colliding: Vec<Entity> = world
        .query_ref::<(Entity, &ParticleEmitter)>()
        .filter(|(_, emitter)| emitter.collides())
        .map(|(entity, _)| entity)
        .collect();
    if colliding.is_empty() || world.resource::<Physics>().is_none() {
        return;
    }
    world.resource_scope::<Physics, _>(|world, physics| {
        let mask = |collision: &ackee_scene::format::ParticleCollisionDesc| {
            if collision.layers.is_empty() {
                return ackee_physics::LayerMask::ALL;
            }
            let bits = collision
                .layers
                .iter()
                .filter_map(|name| physics.collision_layers().index(name))
                .fold(0u32, |bits, i| bits | (1 << i));
            ackee_physics::LayerMask(bits)
        };
        let hit = |collision: &ackee_scene::format::ParticleCollisionDesc, from: Vec3, to: Vec3| {
            let along = to - from;
            let length = along.length();
            if length <= 1.0e-6 {
                return None;
            }
            physics
                .raycast_layers(from, along, length, None, mask(collision))
                .map(|hit| ackee_render::ParticleHit {
                    point: hit.point,
                    normal: hit.normal,
                })
        };
        for entity in colliding {
            if let Some(emitter) = world.get_mut::<ParticleEmitter>(entity) {
                emitter.collide(&hit);
            }
        }
    });
}

/// Advances particle emitters and removes finished ones marked `despawn_when_done`.
/// Rows per chunk when the emitter walk is split; an emitter's update is proportional to its
/// live particles, so these are smaller than the animators'.
const EMITTER_CHUNK: usize = 64;

pub fn update_particles(
    world: &mut (impl WorldView + ackee_scene::hierarchy::Hierarchy),
    delta: f32,
) {
    let mut finished = Vec::new();
    // The wind every emitter's next particles are born into, sampled where the emitter stands
    // so that a vent's smoke goes up the vent's own draught. An emitter whose `wind` is zero
    // never looks at it, which is every emitter written before there was weather.
    let field = crate::wind::field_snapshot(world);
    // Emitters in hierarchies emit from their world transform. Composing one reads the
    // transforms of the parents, which the query never yields, so it runs in its own pass.
    let in_hierarchy: Vec<Entity> = world
        .query_filtered::<Entity, (
            ackee_ecs::With<ParticleEmitter>,
            ackee_ecs::With<ackee_scene::Parent>,
        )>()
        .collect();
    let parented: HashMap<Entity, Transform> = in_hierarchy
        .into_iter()
        .filter_map(|e| Some((e, ackee_scene::hierarchy::world_transform(world, e)?)))
        .collect();
    // Each emitter carries its own seeded generator, so splitting the walk changes nothing
    // about what it emits. Chunks report their own finished entities and are concatenated in
    // chunk order, which is the order a serial walk would have found them in.
    let per_chunk = world
        .query::<(Entity, &Transform, &mut ParticleEmitter)>()
        .par_map(EMITTER_CHUNK, |chunk| {
            let mut done = Vec::new();
            for (entity, transform, emitter) in chunk {
                let place = parented.get(&entity).unwrap_or(transform);
                emitter.set_wind(field.at(place.translation));
                emitter.update(delta, place);
                if emitter.desc.despawn_when_done && emitter.is_finished() {
                    done.push(entity);
                }
            }
            done
        });
    for entity in per_chunk.into_iter().flatten() {
        finished.push(entity);
    }
    // Despawning is structural, so it is queued: the stage applies it once every system has
    // finished, still within this stage and still before anything renders.
    for entity in finished {
        world.commands().push(move |world: &mut World| {
            if world.resource::<ScriptHost>().is_some() {
                world.resource_scope::<ScriptHost, _>(|world, host| host.despawn(world, entity));
            } else {
                despawn_entity(world, entity);
            }
        });
    }
}

/// Ages every smoke cloud ([`ackee_render::SmokeVolume`]) by `delta` seconds in the wind where
/// it stands, and despawns the ones that have thinned away and say so.
pub fn update_smoke_volumes(
    world: &mut (impl WorldView + ackee_scene::hierarchy::Hierarchy),
    delta: f32,
) {
    let field = crate::wind::field_snapshot(world);
    let mut finished = Vec::new();
    for (entity, transform, smoke) in
        world.query::<(Entity, &Transform, &mut ackee_render::SmokeVolume)>()
    {
        smoke.advance(delta, field.at(transform.translation + smoke.drift));
        if smoke.desc.despawn_when_done && smoke.finished() {
            finished.push(entity);
        }
    }
    for entity in finished {
        world.commands().push(move |world: &mut World| {
            if world.resource::<ScriptHost>().is_some() {
                world.resource_scope::<ScriptHost, _>(|world, host| host.despawn(world, entity));
            } else {
                despawn_entity(world, entity);
            }
        });
    }
}

/// Moves every entity trail's head to where its entity now is, in the world (Phase 41e): a
/// sword's tip under a hand's socket as much as a car on its own.
pub fn update_trails(world: &mut (impl WorldView + ackee_scene::hierarchy::Hierarchy), delta: f32) {
    let heads: Vec<(Entity, Vec3)> = world
        .query_filtered::<Entity, ackee_ecs::With<ackee_render::TrailRenderer>>()
        .collect::<Vec<_>>()
        .into_iter()
        .filter_map(|e| {
            Some((
                e,
                ackee_scene::hierarchy::world_transform(world, e)?.translation,
            ))
        })
        .collect();
    for (entity, head) in heads {
        if let Some(trail) = world.get_mut::<ackee_render::TrailRenderer>(entity) {
            trail.update(delta, head);
        }
    }
}

/// Turns rich text's `[icon=Action]` into the glyph of the button the action is bound to on
/// the device the player last touched (Phase 59b).
pub fn resolve_ui_icons(world: &mut World) {
    let has_icons = world.resource::<UiCanvas>().is_some_and(|canvas| {
        canvas.commands.iter().any(|c| {
            matches!(c, ackee_scene::ui::UiCommand::RichText { text, .. } if text.contains("[icon="))
        })
    });
    if !has_icons {
        return;
    }
    let device = world
        .resource::<Input>()
        .map(|input| input.last_device())
        .unwrap_or_default();
    let glyph = |action: &str| -> Option<(String, String)> {
        // A pad Steam Input reads has Steam's glyph for the action (Phase 60b).
        if device == ackee_platform::InputDevice::Gamepad
            && let Some(path) = world
                .resource::<Input>()
                .and_then(Input::active_platform_actions)
                .and_then(|actions| actions.glyphs.get(action))
        {
            return Some((path.clone(), action.to_owned()));
        }
        let map = world.resource::<InputMap>()?;
        let bindings = map.action_bindings(None, action);
        let on_device = |b: &&ackee_platform::Binding| match device {
            ackee_platform::InputDevice::Gamepad => matches!(
                b,
                ackee_platform::Binding::PadButton(_) | ackee_platform::Binding::PadAxis { .. }
            ),
            ackee_platform::InputDevice::KeyboardMouse => !matches!(
                b,
                ackee_platform::Binding::PadButton(_)
                    | ackee_platform::Binding::PadAxis { .. }
                    | ackee_platform::Binding::Gesture(_)
            ),
            ackee_platform::InputDevice::Touch => {
                matches!(b, ackee_platform::Binding::Gesture(_))
            }
        };
        let binding = bindings.iter().find(on_device).or(bindings.first())?;
        Some(ackee_scene::rich_text::glyph_for(&binding.name()))
    };
    let resolved: Vec<Option<String>> = world
        .resource::<UiCanvas>()
        .map(|canvas| {
            canvas
                .commands
                .iter()
                .map(|c| match c {
                    ackee_scene::ui::UiCommand::RichText { text, .. }
                        if text.contains("[icon=") =>
                    {
                        Some(ackee_scene::rich_text::resolve_icons(text, glyph))
                    }
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    if let Some(canvas) = world.resource_mut::<UiCanvas>() {
        for (command, new) in canvas.commands.iter_mut().zip(resolved) {
            if let (ackee_scene::ui::UiCommand::RichText { text, .. }, Some(new)) = (command, new) {
                *text = new;
            }
        }
    }
}

/// Loads the textures that this frame's UI images use.
pub fn prepare_ui_images(world: &mut World) {
    resolve_ui_icons(world);
    let Some(canvas) = world.resource::<UiCanvas>() else {
        return;
    };
    let paths: Vec<String> = canvas
        .commands
        .iter()
        .flat_map(|command| command.image_paths())
        .collect();
    if paths.is_empty() || ackee_render::is_headless(world) {
        return;
    }
    let root = world
        .resource::<GameAssets>()
        .map(|a| a.root.clone())
        .unwrap_or_default();
    for path in paths {
        let known = world
            .resource::<ackee_render::ui::UiTextures>()
            .is_some_and(|t| t.0.contains_key(&path));
        if !known && let Some(handle) = load_texture(world, &root.join(&path)) {
            if world.resource::<ackee_render::ui::UiTextures>().is_none() {
                world.insert_resource(ackee_render::ui::UiTextures::default());
            }
            world
                .resource_mut::<ackee_render::ui::UiTextures>()
                .expect("inserted above")
                .0
                .insert(path, handle);
        }
    }
}

/// Clears the UI commands drawn this frame and records the screen size in UI units.
pub fn end_ui_frame(world: &mut World) {
    // What a screen reader is given of the frame, while one listens (Phase 59e).
    #[cfg(not(target_arch = "wasm32"))]
    crate::screen_reader::keep_frame(world);
    let size = world.resource::<Renderer>().map(Renderer::size);
    // World canvases are drawn afresh each frame too (Phase 59c).
    for (_, canvas) in world.query::<(ackee_ecs::Entity, &mut ackee_scene::ui::WorldCanvas)>() {
        canvas.commands.clear();
    }
    if let Some(canvas) = world.resource_mut::<UiCanvas>() {
        canvas.commands.clear();
        canvas.accessible.clear();
        if let Some((width, height)) = size {
            let height_units = ackee_scene::ui::UI_HEIGHT / canvas.scale();
            canvas.size = [
                height_units * width as f32 / height.max(1) as f32,
                height_units,
            ];
        }
    }
}

/// What gameplay uses to look inside a save slot without loading it (ABI 1.12).
///
/// A save is a scene file, so this reads its `globals`; the name `@version` reads the
/// `save_version` it was written with (0 before Phase 39a). A slot menu asks every frame it is
/// open, so what a file held is remembered until the file changes. A damaged slot answers
/// from its backup, as loading it would.
fn save_peeker(assets: GameAssets) -> ackee_scene::SavePeek {
    type Seen = HashMap<PathBuf, (SystemTime, u32, std::collections::BTreeMap<String, f64>)>;
    let seen: std::sync::Mutex<Seen> = std::sync::Mutex::new(HashMap::new());
    ackee_scene::SavePeek(Box::new(move |slot, name| {
        let path = assets.save_path(slot);
        let modified = std::fs::metadata(&path)
            .or_else(|_| std::fs::metadata(ackee_scene::save_slot::backup_path(&path)))
            .ok()?
            .modified()
            .ok()?;
        let mut seen = seen.lock().ok()?;
        if seen.get(&path).is_none_or(|(at, _, _)| *at != modified) {
            let loaded = ackee_scene::save_slot::load(&path).ok()?;
            let version = loaded.version.unwrap_or(0);
            seen.insert(path.clone(), (modified, version, loaded.scene.globals));
        }
        let (_, version, globals) = seen.get(&path)?;
        if name == "@version" {
            return Some(f64::from(*version));
        }
        Some(globals.get(name).copied().unwrap_or(0.0))
    }))
}

/// Where player 0's bindings are kept, beside the settings.
fn bindings_path(assets: &GameAssets) -> PathBuf {
    assets.save_dir.join(ackee_platform::override_file_name(0))
}

/// Moves the input contexts' triggers on by the frame (Phase 54d), and writes the player's
/// bindings when gameplay changed them. Real time: a hold is as long paused as not.
pub fn update_input_contexts(world: &mut World) {
    // A world without input (a headless test, a tool) has no contexts to move on.
    if !world.contains_resource::<InputMap>() {
        return;
    }
    let seconds = world.resource::<Time>().map_or(0.0, Time::real_delta_secs);
    let replaying = world.resource::<InputReplay>().is_some();
    let path = world.resource::<GameAssets>().map(bindings_path);
    world.resource_scope::<InputMap, _>(|world, map| {
        if let Some(input) = world.resource::<Input>() {
            map.update_contexts(input, seconds);
        }
        // A replay's bindings are its own, not the player's to keep.
        if map.take_bindings_changed()
            && !replaying
            && let Some(path) = path
        {
            match map.overrides().save(&path) {
                Ok(()) => ackee_core::log::info!(path = %path.display(), "bindings saved"),
                Err(error) => ackee_core::log::error!(%error, "cannot save bindings"),
            }
        }
    });
}

/// Where a game's player settings are kept: beside its saves, and not one of them.
fn player_settings_path(assets: &GameAssets) -> PathBuf {
    assets.save_dir.join("player_settings.ron")
}

/// Settings that belong to the machine and not to the player: the graphics settings made by
/// name (`scalability.*`), the GPU backend for the next start, and whatever a game keeps under
/// `device.`. They live in `device_settings.ron` beside `player_settings.ron`, so a store's
/// cloud, syncing `player_settings.ron` alone, carries progress and preferences between a
/// desktop and a handheld and leaves each its own resolution, upscaler and ray tracing.
/// Gameplay reads and writes them like any other setting; only the file differs.
pub fn is_device_setting(name: &str) -> bool {
    name.starts_with(DEVICE_SETTING_PREFIX)
        || name.starts_with(SCALABILITY_PREFIX)
        || name == ackee_render::backend::BACKEND_SETTING
}

/// What a game keeps a per-machine setting under (see [`is_device_setting`]).
pub const DEVICE_SETTING_PREFIX: &str = "device.";

/// Where the per-machine settings are kept, beside `player_settings.ron`.
fn device_settings_path(path: &std::path::Path) -> PathBuf {
    path.with_file_name("device_settings.ron")
}

/// The settings as the files have them, or none: a first run has no file.
///
/// A file that reads whole is copied to `<file>.bak` beside it, once a run, so the last start
/// that worked is always kept. A file that is there but does not parse (cut short by something
/// other than the engine, whose own writes are whole or absent: see [`write_settings_file`])
/// gives way to that backup, and is written over with it at the end of the first frame. Only
/// with both unreadable does the game start from defaults: for a game that keeps its progress
/// here, defaults are a wiped save, and a store's cloud would carry the wipe to the player's
/// other machines.
fn load_player_settings(assets: &GameAssets) -> ackee_scene::PlayerSettings {
    read_player_settings(&player_settings_path(assets))
}

/// `path` with `suffix` after its whole name: `player_settings.ron.tmp`, `.bak`.
fn player_settings_sibling(path: &std::path::Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    path.with_file_name(name)
}

/// One settings file, read: `None` where there is no file (a first run, or a player who
/// deleted it to start again: the backup stays out of it). The settings are dirty where they
/// came from the backup, to be written back over the damaged file.
fn read_settings_file(path: &std::path::Path) -> Option<ackee_scene::PlayerSettings> {
    let parse = |file: &std::path::Path| -> Option<Result<ackee_scene::PlayerSettings, String>> {
        let text = std::fs::read_to_string(file).ok()?;
        Some(ackee_scene::PlayerSettings::parse(&text))
    };
    let backup = player_settings_sibling(path, ".bak");
    match parse(path)? {
        Ok(settings) => {
            if let Err(error) = std::fs::copy(path, &backup) {
                ackee_core::log::warn!(path = %backup.display(), %error, "cannot back up settings");
            }
            Some(settings)
        }
        Err(error) => {
            ackee_core::log::warn!(path = %path.display(), %error, "unreadable settings");
            match parse(&backup) {
                Some(Ok(mut settings)) => {
                    ackee_core::log::warn!(path = %backup.display(), "settings restored from the backup");
                    settings.dirty = true;
                    Some(settings)
                }
                // Defaults; the file that could not be read stays until something is set.
                _ => Some(ackee_scene::PlayerSettings::default()),
            }
        }
    }
}

/// What [`load_player_settings`] does, by the path of `player_settings.ron`: that file and
/// `device_settings.ron` beside it, as one set of settings.
///
/// Once a machine has a `device_settings.ron`, it is the only word on the device settings:
/// whatever `player_settings.ron` holds under those names came from another machine. Without
/// one (a first start, or a file from before the two were split), the device settings in
/// `player_settings.ron` are taken this once, and the next write moves them out.
fn read_player_settings(path: &std::path::Path) -> ackee_scene::PlayerSettings {
    let mut settings = read_settings_file(path).unwrap_or_default();
    let strays = settings.values.keys().any(|name| is_device_setting(name));
    if let Some(device) = read_settings_file(&device_settings_path(path)) {
        settings.values.retain(|name, _| !is_device_setting(name));
        settings.dirty |= device.dirty;
        settings.values.extend(
            device
                .values
                .into_iter()
                .filter(|(name, _)| is_device_setting(name)),
        );
    }
    settings.dirty |= strays;
    settings
}

/// Writes the settings: the player's to `player_settings.ron` at `path`, the machine's
/// ([`is_device_setting`]) to `device_settings.ron` beside it, which is written only when what
/// it holds changed (a game that keeps its progress in settings writes them every move).
fn write_player_settings(
    path: &std::path::Path,
    settings: &ackee_scene::PlayerSettings,
) -> std::io::Result<()> {
    let (device, player): (
        std::collections::BTreeMap<_, _>,
        std::collections::BTreeMap<_, _>,
    ) = settings
        .values
        .iter()
        .map(|(name, value)| (name.clone(), *value))
        .partition(|(name, _)| is_device_setting(name));
    let text = |values| {
        ackee_scene::PlayerSettings {
            values,
            dirty: false,
        }
        .to_text()
    };
    write_settings_file(path, &text(player))?;
    let device_path = device_settings_path(path);
    let on_disk = std::fs::read_to_string(&device_path).ok();
    if device.is_empty() && on_disk.is_none() {
        return Ok(());
    }
    let device = text(device);
    if on_disk.as_deref() != Some(device.as_str()) {
        write_settings_file(&device_path, &device)?;
    }
    Ok(())
}

/// Writes a settings file through `<file>.tmp`, flushed to disk and renamed over the file, so
/// a crash or a power cut while writing leaves the old file whole (and a stale `.tmp`, which
/// nothing reads and the next write goes over). Written in place, a cut left half a file,
/// which the next start took for none and wrote defaults over.
pub(crate) fn write_settings_file(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temp = player_settings_sibling(path, ".tmp");
    {
        let mut file = std::fs::File::create(&temp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
    }
    std::fs::rename(&temp, path)?;
    // The rename lasts through a power cut once the directory is flushed, where the platform
    // can (Unix).
    #[cfg(unix)]
    if let Some(dir) = path.parent()
        && let Ok(dir) = std::fs::File::open(dir)
    {
        let _ = dir.sync_all();
    }
    Ok(())
}

/// Tells the crash reporter what the player agreed to share (Phase 29c). The consent is kept
/// in the player's settings, where a game's options screen sets it by name, so it is read
/// when they load and again whenever gameplay changes them.
fn apply_privacy(settings: &ackee_scene::PlayerSettings) {
    let crash = settings
        .values
        .get(ackee_report::CRASH_CONSENT_SETTING)
        .copied();
    ackee_report::set_crash_consent(ackee_report::Consent::from_setting(crash));
    let telemetry = settings
        .values
        .get(ackee_report::TELEMETRY_CONSENT_SETTING)
        .copied();
    ackee_report::set_telemetry_consent(ackee_report::Consent::from_setting(telemetry));
}

/// The save slot a phone's or tablet's game is kept in as it leaves the screen (Phase 100A7):
/// a game that iOS ended in the background loads it to go on where the player was.
pub const BACKGROUND_SLOT: &str = "background";

/// Writes everything the system ending the app now would lose: the game in
/// [`BACKGROUND_SLOT`], the player's settings, and saves still being written.
pub fn save_for_background(world: &mut World) {
    let Some(assets) = world.resource::<GameAssets>().cloned() else {
        return;
    };
    save_player_settings(world, &assets);
    crate::cloud_settings::send(world);
    let path = assets.save_path(BACKGROUND_SLOT);
    let version = world
        .resource::<SaveSettings>()
        .map_or(0, |settings| settings.version);
    match ackee_scene::save_slot::write(&path, &capture_scene(world), version) {
        Ok(()) => ackee_core::log::info!(path = %path.display(), "saved for the background"),
        Err(error) => ackee_core::log::error!(%error, "cannot save for the background"),
    }
    crate::typed_saves::flush_typed_saves(world);
}

/// Writes the player settings if gameplay changed them this frame.
fn save_player_settings(world: &mut World, assets: &GameAssets) {
    let Some(settings) = world
        .resource_mut::<ackee_scene::PlayerSettings>()
        .filter(|settings| settings.dirty)
    else {
        return;
    };
    settings.dirty = false;
    apply_privacy(settings);
    let path = player_settings_path(assets);
    let written = write_player_settings(&path, settings).map_err(|e| e.to_string());
    match written {
        Ok(()) => ackee_core::log::info!(path = %path.display(), "player settings saved"),
        Err(error) => ackee_core::log::error!(%error, "cannot save player settings"),
    }
}

/// The prefab files gameplay's spawns have parsed, each kept until its file changes
/// ([`ackee_scene::format::PrefabCache`]).
#[derive(Debug, Default)]
struct PrefabTemplates(ackee_scene::format::PrefabCache);

/// Applies [`EngineRequests`] made by gameplay code this frame.
pub fn process_requests(world: &mut World) {
    // The data layers gameplay switched this frame (ABI 1.51), first: what comes back joins
    // the world before the frame's prefabs and loads.
    crate::data_layers::apply_switches(world);
    // A network replay gameplay started or stopped (ABI 1.51).
    crate::netplay::apply_replay_request(world);
    // And the server it joins, hosts or leaves (ABI 1.57), before any scene it asked for: one
    // that leaves a server may load its menu in the same frame.
    crate::netplay::apply_net_request(world);
    let Some(requests) = world.resource_mut::<EngineRequests>().map(std::mem::take) else {
        return;
    };
    let Some(assets) = world.resource::<GameAssets>().cloned() else {
        return;
    };

    for (entity, count) in requests.particle_bursts {
        if let Some(emitter) = world.get_mut::<ParticleEmitter>(entity) {
            emitter.burst(count);
        }
    }
    for (path, volume) in requests.sounds {
        if let Some(audio) = world.resource_mut::<Audio>() {
            audio.play(assets.root.join(path), volume);
        }
    }
    // After the one-shots, so that a frame's sound record reads in the order the report prints
    // it: the one-shot lines, then the loop and bus lines.
    crate::audio::apply_requests(world, &assets.root, requests.audio);
    for request in requests.sky {
        let result = match request {
            ackee_scene::SkyRequest::Set(path) => crate::sky::sky_set(world, path.as_deref()),
            ackee_scene::SkyRequest::Blend(path, seconds) => {
                crate::sky::sky_blend(world, path.as_deref(), seconds)
            }
            ackee_scene::SkyRequest::Rotation(degrees) => {
                crate::sky::sky_rotation(world, degrees);
                Ok(())
            }
            ackee_scene::SkyRequest::Exposure(ev) => {
                crate::sky::sky_exposure(world, ev);
                Ok(())
            }
            ackee_scene::SkyRequest::ImageWeight(weight) => {
                crate::sky::sky_image_weight(world, weight);
                Ok(())
            }
            ackee_scene::SkyRequest::Night {
                milky_way,
                moon_phase,
            } => {
                crate::sky::sky_night(world, milky_way, moon_phase);
                Ok(())
            }
        };
        if let Err(error) = result {
            ackee_core::log::error!(%error, "cannot change the sky");
        }
    }
    // Gameplay's own rebase (ABI 1.38), after everything it asked for this frame.
    if let Some(target) = requests.world_origin {
        crate::world_origin::rebase_to(world, target);
    }
    // The prefab files as parsed, kept between spawns: a game spawning the same prefab hundreds
    // of times (a swarm, a burst of particles) reads and parses each file once, not each time.
    let mut templates = world
        .remove_resource::<PrefabTemplates>()
        .unwrap_or_default();
    for prefab in requests.prefabs {
        // The fields gameplay asked to set as the prefab's components are added (ABI 1.51's
        // `prefab_spawn_with`), taken whether or not the prefab spawns.
        let overrides = ackee_script_host::PrefabOverrides::take(world, prefab.entity);
        // A prefab still preloading is waited for rather than decoded a second time, so what
        // this frame spawns never depends on how fast the disk was (Phase 32b).
        crate::preload::wait_for(world, &prefab.path);
        let desc = EntityDesc {
            prefab: Some(prefab.path.clone()),
            transform: TransformDesc::from_transform(&prefab.transform),
            ..Default::default()
        };
        let single = SceneFile {
            entities: vec![desc],
            ..Default::default()
        };
        match single.resolve_prefabs_cached(&assets.root, &mut templates.0) {
            Ok(resolved) => {
                if world.is_alive(prefab.entity) {
                    attach_entity_tree(world, prefab.entity, &resolved.entities[0], &assets.root);
                    set_spawned_fields(world, prefab.entity, &prefab.path, overrides);
                    let _ = world.insert(prefab.entity, PrefabSource(prefab.path.clone()));
                    // A networked spawn's owner, now that the prefab's `Replicated` exists.
                    if let Some(ackee_net::SpawnOwner(owner)) =
                        world.remove::<ackee_net::SpawnOwner>(prefab.entity)
                    {
                        match world.get_mut::<ackee_net::Replicated>(prefab.entity) {
                            Some(replicated) => replicated.owner = owner,
                            None => ackee_core::log::warn!(
                                prefab = %prefab.path,
                                "net_spawn: the prefab is not replicated, so it has no owner"
                            ),
                        }
                    }
                }
            }
            Err(error) => ackee_core::log::error!(%error, "cannot spawn prefab"),
        }
    }
    world.insert_resource(templates);
    finish_entity_refs(world);
    if let Some(text) = requests.status_text
        && world.resource::<StatusText>().is_none_or(|s| s.0 != text)
    {
        ackee_core::log::info!(status = %text, "status");
        world.insert_resource(StatusText(text));
    }
    save_player_settings(world, &assets);
    if let Some(slot) = requests.save {
        let path = assets.save_path(&slot);
        let version = world
            .resource::<SaveSettings>()
            .map_or(0, |settings| settings.version);
        match ackee_scene::save_slot::write(&path, &capture_scene(world), version) {
            Ok(()) => {
                ackee_core::log::info!(path = %path.display(), "game saved");
                // And to the player's cloud storage, where the store has one (Phase 44b).
                crate::platform_services::upload_save(world, &path);
            }
            Err(error) => ackee_core::log::error!(%error, "save failed"),
        }
    }
    // Another scene file in this one's place (ABI 1.16), which from then on is the scene a
    // reload puts back. A reload asked for in the same frame is of the scene that is leaving,
    // and there is nothing left of that to put back: the new file is what is read, once.
    let mut assets = assets;
    let replaced = requests.load_scene.is_some();
    // A scene change is a loading moment: whatever is preloading finishes first, so the scene
    // that spawns finds in the cache everything that was asked for ahead of it.
    if requests.reload || replaced || requests.load.is_some() {
        crate::preload::finish_preloads(world);
    }
    if let Some(path) = &requests.load_scene {
        let path = assets.root.join(path);
        if ackee_vfs::is_file(&path) {
            note_scene(&path, &assets.root);
            warm_level_pipelines(world, &path);
            assets.scene = path;
            if let Some(kept) = world.resource_mut::<GameAssets>() {
                kept.scene = assets.scene.clone();
            }
        } else {
            ackee_core::log::error!(path = %path.display(), "cannot load scene: no such file");
        }
    }
    // The startup scene, as its file has it. After a save asked for in the same frame, which
    // is of the scene as it was, and before a load, which replaces it again.
    if requests.reload || replaced {
        match SceneFile::load(&assets.scene) {
            Ok(scene) => {
                // Clearing a scene clears its globals with it. The ones the scene file names
                // come back at the file's values; the rest are gameplay's own, and the only
                // word the code that asked for the reload can leave for the code that wakes
                // up in the fresh scene, so they are carried over.
                let carried: Vec<(String, f64)> = world
                    .resource::<Globals>()
                    .map(|globals| {
                        globals
                            .0
                            .iter()
                            .filter(|(name, _)| !scene.globals.contains_key(*name))
                            .map(|(name, value)| (name.clone(), *value))
                            .collect()
                    })
                    .unwrap_or_default();
                let started = std::time::Instant::now();
                clear_scene(world);
                let spawned = spawn_scene(world, &scene, &assets.root);
                // A networked server's clients go with it, and a client is where it was sent.
                crate::netplay::scene_replaced(world, spawned.is_ok());
                match spawned {
                    Ok(_) => {
                        ackee_core::log::info!(path = %assets.scene.display(), "scene reloaded");
                        ackee_report::telemetry_scene_loaded(
                            &scene_label(&assets.scene, &assets.root),
                            started.elapsed(),
                        );
                    }
                    Err(error) => ackee_core::log::error!(%error, "reload failed"),
                }
                free_unused_render_assets(world);
                crate::preload::release_scene_preloads(world);
                if let Some(globals) = world.resource_mut::<Globals>() {
                    globals.0.extend(carried);
                }
            }
            Err(error) => ackee_core::log::error!(%error, "reload failed"),
        }
        // The scene watcher knows the startup scene by the time its file was written, and a
        // loaded scene is another file with another time: left alone, the watcher took the
        // next mission for an edit and reloaded it cold half a second in, without the globals
        // the game had left for it. What it watches now is the file that is loaded.
        if let Some(watch) = world.resource_mut::<AssetWatch>() {
            watch.scene_modified = modified(&assets.scene);
        }
    }
    if let Some(slot) = requests.load {
        let path = assets.save_path(&slot);
        match ackee_scene::save_slot::load(&path) {
            Ok(loaded) => {
                if let Some(why) = &loaded.fell_back {
                    // An error, so the editor's Problems panel lists it.
                    ackee_core::log::error!(slot = %slot, %why, "the save slot was damaged; loaded its backup");
                }
                let scene = loaded.scene;
                let started = std::time::Instant::now();
                clear_scene(world);
                // A save sets every module resource, the persistent ones too (Phase 87d).
                crate::data_systems::reset_resources(world, true);
                world.remove_resource::<crate::data_systems::PersistentResourcesSet>();
                let spawned = spawn_scene(world, &scene, &assets.root);
                crate::netplay::scene_replaced(world, spawned.is_ok());
                if let Err(error) = spawned {
                    ackee_core::log::error!(%error, "load failed");
                } else {
                    ackee_core::log::info!(path = %path.display(), "game loaded");
                    // A save lives in the player's save directory: named as one, not by path.
                    ackee_report::telemetry_scene_loaded("(a saved game)", started.elapsed());
                }
                free_unused_render_assets(world);
                crate::preload::release_scene_preloads(world);
            }
            Err(error) => ackee_core::log::error!(%error, "load failed"),
        }
    }
    // Scenes added and removed this frame (Phase 43a), after any load: a scene added in the
    // frame a new scene loads is added to the new one.
    crate::added_scenes::apply(world, &assets.root);
}

/// A scene as crash reports and telemetry name it: by its path in the assets, never the
/// absolute path, which on a player's machine can name them.
fn scene_label(scene: &Path, asset_root: &Path) -> String {
    let shown = scene
        .strip_prefix(asset_root)
        .ok()
        .or_else(|| scene.file_name().map(Path::new))
        .unwrap_or(scene);
    shown.to_string_lossy().replace('\\', "/")
}

/// Tells a crash report which scene is being played.
fn note_scene(scene: &Path, asset_root: &Path) {
    ackee_report::set_scene(Some(&scene_label(scene, asset_root)));
}

/// Builds the pipelines the level's last test run recorded (`<scene>.pipelines.ron`, Phase
/// 100A13) before it plays, so its first frames compile none, and starts counting the ones a
/// frame still has to build from here.
pub fn warm_level_pipelines(world: &mut World, scene: &Path) {
    let Some(renderer) = world.resource_mut::<ackee_render::Renderer>() else {
        return;
    };
    let list = ackee_render::PipelineWarmList::path_for_scene(scene);
    if ackee_vfs::is_file(&list) {
        match ackee_render::PipelineWarmList::load(&list) {
            Ok(list) => {
                let built = renderer.warm_pipelines(&list);
                ackee_core::log::info!(built, "warmed the level's pipelines");
            }
            Err(error) => ackee_core::log::warn!(%error, "the level's pipeline list is unreadable"),
        }
    }
    renderer.mark_loaded();
}

/// Adds what this run's renderer built on demand to the level's pipeline list
/// (`<scene>.pipelines.ron`), which the next run warms at load (`--record-pipelines`).
/// Returns the file and how many pipelines frames built after the level loaded.
pub fn record_level_pipelines(world: &World, scene: &Path) -> Result<(PathBuf, u32), String> {
    let renderer = world
        .resource::<ackee_render::Renderer>()
        .ok_or("no renderer to record pipelines from")?;
    let path = ackee_render::PipelineWarmList::path_for_scene(scene);
    let mut list = if path.is_file() {
        ackee_render::PipelineWarmList::load(&path)?
    } else {
        ackee_render::PipelineWarmList::default()
    };
    list.merge(&renderer.pipeline_warm_list());
    list.save(&path)?;
    Ok((path, renderer.pipelines_built_since_load()))
}

/// Loads a scene file (resolving prefabs relative to it) and spawns it.
pub fn load_scene_file(world: &mut World, path: &Path) -> Result<Vec<Entity>, String> {
    let scene = SceneFile::load(path).map_err(|e| e.to_string())?;
    let root = path.parent().unwrap_or(Path::new("."));
    spawn_scene(world, &scene, root)
}

/// Spawns every entity of a scene and merges its globals.
pub fn spawn_scene(
    world: &mut World,
    scene: &SceneFile,
    asset_root: &Path,
) -> Result<Vec<Entity>, String> {
    let _memory = crate::memory_report::ASSETS.enter();
    let scene = scene
        .resolve_prefabs(asset_root)
        .map_err(|e| e.to_string())?;
    // Long views (Phase 77): the streaming grid holds its cells' entities back, and the data
    // layers that are off theirs.
    crate::data_layers::install(world, ackee_scene::far_field::partition_settings(&scene));
    let mut scene = crate::world_grid::install(world, scene, asset_root);
    crate::data_layers::withhold(world, &mut scene, 0);
    restore_scalability(world);
    refit_render_cache(world);
    if world.resource::<Globals>().is_none() {
        world.insert_resource(Globals::default());
    }
    world
        .resource_mut::<Globals>()
        .expect("inserted above")
        .0
        .extend(scene.globals.clone());
    let navigation = scene.environment.navigation.clone();
    let rules = scene.environment.rules.clone();
    // The game's strings (Phase 59d), the first time a scene spawns.
    crate::strings::install(world, asset_root);
    // And its captions and the player's accessibility settings (Phase 59e).
    crate::accessibility::install(world, asset_root);
    // Where the world's origin is (Phase 55c): where a save left it, or at the origin.
    crate::world_origin::install(world, scene.environment.floating_origin, scene.world_origin);
    apply_environment_in(world, scene.environment, asset_root);
    // Reserve the scene's runtime ids first, so entities spawned before the ones that
    // carry them don't take them.
    if world.resource::<EntityMap>().is_none() {
        world.insert_resource(EntityMap::default());
    }
    let map = world.resource_mut::<EntityMap>().expect("inserted above");
    for desc in &scene.entities {
        desc.visit(&mut |e| {
            if let Some(id) = e.id {
                map.reserve(id);
            }
        });
    }
    let entities = scene
        .entities
        .iter()
        .map(|desc| {
            let entity = world.spawn();
            attach_entity_tree(world, entity, desc, asset_root);
            entity
        })
        .collect();
    finish_entity_refs(world);
    // Module resources the scene or save sets (Phase 26), once its entities can be named. A
    // persistent one keeps its value over a scene change; only the first scene of a run, or a
    // save, sets it (Phase 87d).
    let resources = crate::data_systems::scene_resources(world, &scene.resources);
    crate::data_systems::apply_resources(world, &resources);
    world.insert_resource(crate::data_systems::PersistentResourcesSet);
    // A save lists the scenes added to it; their entities came back with it (Phase 43a).
    if !scene.added_scenes.is_empty() {
        world.insert_resource(ackee_scene::AddedScenes::from_descs(&scene.added_scenes));
    }
    // Its sub-levels that come with it (Phase 43b), as added scenes, here rather than at the end
    // of the frame so the first frame's gameplay finds them.
    let arriving: Vec<&str> = scene
        .sub_levels
        .iter()
        .filter(|level| level.loaded)
        .map(|level| level.path.as_str())
        .collect();
    if !arriving.is_empty() {
        for path in arriving {
            crate::added_scenes::add_scene(world, path);
        }
        crate::added_scenes::apply(world, asset_root);
    }
    // The match (Phase 87d): the scene's rules, unless one goes on from the scene before, and
    // the players its pawns name.
    if let Some(rules) = &rules {
        crate::game_rules::start_scene_rules(world, rules, asset_root);
    }
    crate::game_rules::join_pawn_players(world);
    // Navigation last: it is collected from the colliders the entities just brought. The
    // cooked file is the loaded scene's, when there is a loaded scene to name it.
    let nav_file = world
        .resource::<GameAssets>()
        .map(|assets| crate::navigation::nav_file_for(&assets.scene));
    crate::navigation::build_navigation(world, navigation.as_ref(), nav_file.as_deref());
    Ok(entities)
}

/// Entity references in scene properties whose target wasn't spawned yet when the
/// property was set. [`resolve_entity_refs`] sets them once it is.
#[derive(Debug, Clone, Default)]
pub struct PendingEntityRefs(pub Vec<PendingEntityRef>);

#[derive(Debug, Clone, PartialEq)]
pub struct PendingEntityRef {
    pub entity: Entity,
    /// Qualified component type.
    pub component: String,
    pub property: String,
    pub literal: PropertyLiteral,
    /// The id namespace of the scene the reference was written in (Phase 43a): 0 for the
    /// main scene, an added scene's for its own references.
    pub namespace: u64,
}

/// Sets the pending entity references whose targets now exist. Returns how many remain.
pub fn resolve_entity_refs(world: &mut World) -> usize {
    let Some(pending) = world
        .resource_mut::<PendingEntityRefs>()
        .map(std::mem::take)
    else {
        return 0;
    };
    if pending.0.is_empty() || world.resource::<ScriptHost>().is_none() {
        let remaining = pending.0.len();
        world.insert_resource(pending);
        return remaining;
    }
    let remaining = world.resource_scope::<ScriptHost, _>(|world, host| {
        pending
            .0
            .into_iter()
            .filter(|p| {
                if !world.is_alive(p.entity) {
                    return false;
                }
                let Some((_, ty)) = host
                    .property_types(&p.component)
                    .into_iter()
                    .find(|(n, _)| *n == p.property)
                else {
                    return false;
                };
                let Some(value) = p.literal.to_value_resolving(&ty, &|id| {
                    let id = ackee_scene::ids::namespaced(id, p.namespace);
                    ackee_scene::ids::entity_for_id(world, id).map(Entity::to_bits)
                }) else {
                    return true;
                };
                if let Err(error) = host.set_property(world, p.entity, &p.component, &p.property, value) {
                    ackee_core::log::error!(%error, property = %p.property, "cannot set an entity reference");
                }
                false
            })
            .collect::<Vec<_>>()
    });
    let count = remaining.len();
    world.insert_resource(PendingEntityRefs(remaining));
    count
}

/// Resolves pending entity references and drops (with a warning) those pointing at
/// entities that don't exist.
pub fn finish_entity_refs(world: &mut World) {
    if resolve_entity_refs(world) == 0 {
        return;
    }
    if let Some(pending) = world
        .resource_mut::<PendingEntityRefs>()
        .map(std::mem::take)
    {
        for p in pending.0 {
            ackee_core::log::warn!(
                component = %p.component,
                property = %p.property,
                "entity reference to an entity that isn't in the scene"
            );
        }
    }
}

/// Like [`attach_entity`], then spawns the description's children (recursively) and
/// parents them to `entity`, keeping their transforms local.
pub fn attach_entity_tree(world: &mut World, entity: Entity, desc: &EntityDesc, asset_root: &Path) {
    attach_entity(world, entity, desc, asset_root);
    for child_desc in &desc.children {
        let child = world.spawn();
        attach_entity_tree(world, child, child_desc, asset_root);
        if let Err(error) = ackee_scene::hierarchy::set_parent(world, child, Some(entity), false) {
            ackee_core::log::error!(%error, "cannot parent a scene child");
        }
    }
}

/// Applies the sky (its path relative to [`GameAssets::root`]), post-processing and gravity
/// settings, and remembers them for saves.
pub fn apply_environment(world: &mut World, environment: EnvironmentDesc) {
    let root = world
        .resource::<GameAssets>()
        .map(|a| a.root.clone())
        .unwrap_or_default();
    apply_environment_in(world, environment, &root);
}

/// [`apply_environment`] with the sky path relative to `asset_root`.
fn apply_environment_in(world: &mut World, environment: EnvironmentDesc, asset_root: &Path) {
    // 2D physics and lighting (Phase 58).
    crate::two_d::apply_environment(world, &environment);
    // The game's own post effects (Phase 63c), in place of the last scene's.
    crate::render_extras::apply_post_effects(world, asset_root, &environment.post_effects);
    apply_sky(
        world,
        environment.skybox.as_deref(),
        environment.sky_intensity,
        asset_root,
    );
    let base = ackee_scene::volume::RenderSettings::from_environment(&environment);
    // The grade is built while the renderer is borrowed and applied after, because loading a
    // lookup table needs the asset root and setting one needs the renderer.
    let mut grade = None;
    if let Some(renderer) = world.resource_mut::<Renderer>() {
        let settings = post_settings_from(&base);
        if renderer.post_settings() != settings {
            renderer.set_post_settings(settings);
        }
        // The scene's own global material parameters, before any volume or script has a say.
        for (name, value) in &base.parameters {
            renderer.set_material_parameter(name, *value);
        }
        grade = Some(grading_from(&base.grading, asset_root));
        let probes = ackee_render::ProbeSettings {
            enabled: environment.dynamic_gi,
            ..renderer.probe_settings()
        };
        if renderer.probe_settings() != probes {
            renderer.set_probe_settings(probes);
        }
        let virtual_geometry = ackee_render::VirtualSettings {
            error: environment.virtual_geometry.error,
            software_raster: environment.virtual_geometry.software_raster,
            raster: match environment.virtual_geometry.raster {
                VirtualRasterDesc::Auto => ackee_render::VirtualRasterPath::Auto,
                VirtualRasterDesc::Vertex => ackee_render::VirtualRasterPath::Vertex,
                VirtualRasterDesc::Mesh => ackee_render::VirtualRasterPath::Mesh,
                VirtualRasterDesc::MeshAmplified => ackee_render::VirtualRasterPath::MeshAmplified,
            },
            streaming: ackee_render::StreamingSettings {
                // The budget is written in mebibytes, which is how a person thinks about
                // memory; the streamer counts pages, which is how it spends it.
                page_budget: (u64::from(environment.virtual_geometry.page_budget_mib) * 1024 * 1024
                    / ackee_render::PAGE_BYTES) as u32,
                max_pending_reads: environment.virtual_geometry.max_pending_reads,
            },
        };
        if renderer.virtual_geometry_settings() != virtual_geometry {
            renderer.set_virtual_geometry(virtual_geometry);
        }
    }
    if let Some(physics) = world.resource_mut::<Physics>() {
        physics.set_gravity(Vec3::from(environment.gravity));
    }
    if let (Some(grade), Some(renderer)) = (grade, world.resource_mut::<Renderer>()) {
        renderer.set_grading(grade);
    }
    world.insert_resource(GameRandom(Rng::new(u64::from(environment.seed))));
    world.insert_resource(crate::sound_containers::SoundRandom::for_seed(u64::from(
        environment.seed,
    )));
    // Before the entities spawn, because a groom and a garment each decide which simulation
    // moves them when they are installed and never change their minds afterwards: a simulation
    // that swapped engines mid-scene would be a head of hair, or a cape, that jumped.
    // The project's tags and the effect and table libraries, before the entities that use them.
    crate::gameplay::install(world, asset_root);
    world.insert_resource(crate::hair::HairMode {
        wanted: environment.hair,
    });
    world.insert_resource(crate::cloth::ClothMode {
        wanted: environment.cloth,
    });
    // The weather the scene starts in. Only where the scene says so: a scene that says nothing
    // leaves whatever gameplay has already set, which is how a wind that is blowing survives a
    // load into the next level.
    if let Some(wind) = environment.wind {
        crate::simulation::set_wind(world, Vec3::from(wind));
    }
    // And the weather, which owns the wind from here on. A scene without the section has no
    // weather at all, and says so by taking away any the previous scene left: the resource's
    // absence is what keeps the report, the sun and the render settings exactly as they were
    // before there was weather.
    match &environment.weather {
        Some(weather) => {
            crate::weather::insert_weather(world, weather, environment.seed, asset_root);
            crate::surface::insert_surface_grid(world);
        }
        None => {
            world.remove_resource::<crate::weather::Weather>();
            world.remove_resource::<crate::surface::SurfaceGrid>();
        }
    }
    world.insert_resource(SceneEnvironment(environment));
    // And *not* `ActiveRenderSettings`. Seeding it here with `base` used to look like a
    // helpful head start and was the opposite: `update_render_volumes` skips its work when the
    // settings it blended equal the ones already in force, so a scene with no volumes -- which
    // blends to exactly `base` -- pushed nothing at all. Everything the load path above sets
    // itself was fine; everything only the volume path sets, which is the fog and the shadow
    // settings, silently never reached the renderer. The first `PostUpdate` applies them now.
    world.remove_resource::<crate::render_volumes::ActiveRenderSettings>();
}

/// The renderer's grade for the settings in force, with the lookup table loaded.
///
/// A table that will not load is a warning and a neutral grade rather than a failure: a
/// missing `.cube` should not stop a scene from rendering.
pub(crate) fn grading_from(
    grading: &ackee_scene::format::GradingDesc,
    asset_root: &Path,
) -> ackee_render::ColorGrading {
    use ackee_scene::format::TonemapperDesc;
    let lut = grading.lut.as_deref().and_then(|file| {
        match ackee_asset::lut::load_lut(&asset_root.join(file)) {
            Ok(lut) => Some(lut),
            Err(error) => {
                ackee_core::log::error!(%error, "cannot load a colour lookup table");
                None
            }
        }
    });
    ackee_render::ColorGrading {
        tonemapper: match grading.tonemapper {
            TonemapperDesc::Aces => ackee_render::Tonemapper::Aces,
            TonemapperDesc::AgX => ackee_render::Tonemapper::AgX,
            TonemapperDesc::Neutral => ackee_render::Tonemapper::Neutral,
            TonemapperDesc::Clamp => ackee_render::Tonemapper::Clamp,
        },
        temperature: grading.temperature,
        tint: grading.tint,
        lift_gamma_gain: ackee_render::LiftGammaGain {
            lift: grading.lift,
            gamma: grading.gamma,
            gain: grading.gain,
        },
        saturation: grading.saturation,
        contrast: grading.contrast,
        smh: ackee_render::ShadowsMidtonesHighlights {
            shadows: grading.shadows,
            midtones: grading.midtones,
            highlights: grading.highlights,
            ..Default::default()
        },
        film: ackee_render::FilmEffects {
            vignette: grading.vignette,
            chromatic_aberration: grading.chromatic_aberration,
            grain: grading.grain,
            ..Default::default()
        },
        lut,
        dither: grading.dither,
        // The player's colour-vision filter is the renderer's to add.
        vision: ackee_render::color_vision::IDENTITY,
    }
}

/// The renderer's post-processing settings for the scene-wide settings in force.
/// A model's levels of detail, from the `lods` beside it. `None` where it has none, or where
/// it has one level, which is the same thing said twice.
///
/// A level's `material` file dresses that level's mesh (each one a share of a cached render
/// material, given back by [`despawn_entity`]). A model whose settings say `lod_primitives`
/// has every level's further primitives too, each wearing its own glTF material, and the
/// model's own `parts` (the entity's [`MeshParts`]) at the level that is the model itself.
fn load_lods(
    cache: &mut RenderAssetCache,
    renderer: &mut Renderer,
    asset_root: &Path,
    model: &Path,
    base: ackee_core::Handle<ackee_render::GpuMesh>,
    parts: &MeshParts,
    skip_first: bool,
) -> Option<ackee_render::MeshLods> {
    let settings =
        ackee_scene::format::ModelSettings::load_for_cached(model, &mut cache.model_settings)
            .ok()?;
    if settings.lods.len() < 2 || settings.virtual_geometry {
        return None;
    }
    // Under `mesh_quality` the entity was loaded from the second level, which is then the
    // first: its mesh is the entity's own, and so are its further primitives.
    let skip = usize::from(skip_first);
    if settings.lods.len() - skip < 2 {
        return None;
    }
    let mut levels = Vec::with_capacity(settings.lods.len());
    let mut level_parts = Vec::new();
    for (index, level) in settings.lods.iter().enumerate().skip(skip) {
        let level_model = match index == skip && skip_first {
            true => None,
            false => level.model.as_ref().map(|path| asset_root.join(path)),
        };
        let mesh = match &level_model {
            None => base,
            Some(path) => match cache.model_meshes.get(path) {
                Some(handle) => *handle,
                None => {
                    let data = load_model(cache, path)?.primitives[0].mesh.clone();
                    let handle = renderer.upload_mesh(&data);
                    cache.model_meshes.insert(path.clone(), handle);
                    handle
                }
            },
        };
        // A level's own material file, else -- where every level is the whole model -- the
        // material its own file gives its first primitive, else the entity's.
        let material = match (&level.material, settings.lod_primitives, &level_model) {
            (Some(file), ..) => {
                let scene = SceneMaterial {
                    asset: Some(file.clone()),
                    ..Default::default()
                };
                Some(shared_material(
                    cache,
                    renderer,
                    asset_root,
                    Some(&scene),
                    Some(level_model.as_deref().unwrap_or(model)),
                    ModelMaterial::First,
                ))
            }
            (None, true, Some(path)) => Some(shared_material(
                cache,
                renderer,
                asset_root,
                None,
                Some(path),
                ModelMaterial::First,
            )),
            _ => None,
        };
        if settings.lod_primitives {
            level_parts.push(match &level_model {
                None => parts.parts.clone(),
                Some(path) => {
                    // The level's first primitive is the mesh above; its further ones go up
                    // beside it, each wearing the level's own material for it.
                    cache
                        .primitive_meshes
                        .entry(path.clone())
                        .or_insert_with(|| vec![mesh]);
                    mesh_parts(cache, renderer, asset_root, path, None).parts
                }
            });
        }
        levels.push(ackee_render::LodLevel {
            mesh,
            material,
            screen_size: level.screen_size,
        });
    }
    Some(ackee_render::MeshLods {
        levels,
        fade_band: match settings.lod_fade {
            0.0 => ackee_scene::format::DEFAULT_LOD_FADE,
            fade => fade,
        },
        level_parts,
    })
}

/// The levels of detail a character file names, for a skinned renderer.
///
/// A level replaces the **primary** mesh only: a character's further primitives are drawn from
/// its [`MeshParts`] at every level, because they carry their own materials and the renderer
/// picks one level for the whole entity. That is why a multi-primitive character only gets
/// levels when the level's model has the same primitives as the original -- a coarse body
/// beside the original's eyes and teeth is the model somebody made, and a level with a
/// different count is one where the primitives no longer line up and the eyes would be drawn
/// twice. Such a level is skipped, with one line saying so.
///
/// The primitives beyond the first are not swapped: doing that needs a level per part, which is
/// what the LOD file beside a baked character is for in a later milestone.
fn character_lods(
    cache: &mut RenderAssetCache,
    renderer: &mut Renderer,
    asset_root: &Path,
    character: &Character,
    parts: &MeshParts,
) -> Option<ackee_render::MeshLods> {
    let whole = character.asset.lod_primitives;
    if character.asset.lods.is_empty() {
        return None;
    }
    let base_path = asset_root.join(&character.model);
    let base_primitives = load_model(cache, &base_path)?.primitives.len();
    let base_mesh = *cache.primitive_meshes.get(&base_path)?.first()?;
    let mut levels = vec![ackee_render::LodLevel {
        mesh: base_mesh,
        material: None,
        screen_size: 1.0,
    }];
    let mut skipped = 0usize;
    let mut level_parts = vec![parts.parts.clone()];
    for lod in &character.asset.lods {
        let path = asset_root.join(&lod.model);
        let Some(model) = load_model(cache, &path) else {
            skipped += 1;
            continue;
        };
        // A whole level brings its own further primitives, so it need not have the model's.
        if !whole && model.primitives.len() != base_primitives {
            skipped += 1;
            continue;
        }
        let data = model.primitives[0].mesh.clone();
        let morph_names = model.morph_names.clone();
        let mesh = match cache.model_meshes.get(&path) {
            Some(handle) => *handle,
            None => {
                let handle = renderer.upload_mesh_with_morphs(&data, &morph_names);
                cache.model_meshes.insert(path.clone(), handle);
                handle
            }
        };
        // A whole level wears its own first primitive's material too, dressed by the
        // character's materials as the model's is.
        let mut material = None;
        if whole {
            // The level's first primitive is the mesh above; its further ones go up beside
            // it, dressed by the character's materials as the model's are.
            cache
                .primitive_meshes
                .entry(path.clone())
                .or_insert_with(|| vec![mesh]);
            level_parts.push(mesh_parts(cache, renderer, asset_root, &path, Some(character)).parts);
            let scene = first_character_material(cache, &path, Some(character));
            let slot = first_slot(cache, &path, Some(character));
            material = Some(shared_material(
                cache,
                renderer,
                asset_root,
                scene.as_ref(),
                Some(&path),
                slot,
            ));
        }
        levels.push(ackee_render::LodLevel {
            mesh,
            material,
            screen_size: lod.screen_height,
        });
    }
    if skipped > 0 {
        ackee_core::log::warn!(
            character = %character.model,
            skipped,
            "level(s) of detail whose model does not have the character's primitives; \
             the character draws at full detail at those distances",
        );
    }
    (levels.len() > 1).then_some(ackee_render::MeshLods {
        levels,
        fade_band: ackee_scene::format::DEFAULT_LOD_FADE,
        level_parts: match whole {
            true => level_parts,
            false => Vec::new(),
        },
    })
}

/// A decal's image, or nothing with a line in the log: a missing decal is a mark that does
/// not appear, and that should not take the scene down with it.
fn load_decal_image(path: &Path) -> Option<ackee_asset::ImageData> {
    match ackee_asset::load_image(path) {
        Ok(image) => Some(image),
        Err(error) => {
            ackee_core::log::error!(%error, path = %path.display(), "cannot load a decal image");
            None
        }
    }
}

/// The renderer's fog from a scene's or a profile's.
pub(crate) fn fog_from(fog: &ackee_scene::format::FogDesc) -> ackee_render::fog::FogSettings {
    ackee_render::fog::FogSettings {
        density: fog.density,
        height: fog.height,
        falloff: fog.falloff,
        albedo: fog.albedo,
        anisotropy: fog.anisotropy,
    }
}

/// The renderer's atmosphere from a scene's `sky_atmosphere` section.
pub(crate) fn atmosphere_from(
    sky: &ackee_scene::format::AtmosphereDesc,
) -> ackee_render::atmosphere::AtmosphereSettings {
    ackee_render::atmosphere::AtmosphereSettings {
        air: ackee_asset::atmosphere::Atmosphere {
            rayleigh_scattering: sky.rayleigh,
            rayleigh_height: sky.rayleigh_height,
            mie_scattering: sky.mie,
            mie_absorption: sky.mie_absorption,
            mie_height: sky.mie_height,
            mie_anisotropy: sky.mie_anisotropy,
            ozone_absorption: sky.ozone,
            ozone_centre: sky.ozone_centre,
            ozone_width: sky.ozone_width,
            ground_albedo: sky.ground_albedo,
            planet_radius: sky.planet_radius,
            atmosphere_height: sky.atmosphere_height,
        },
        altitude_km: sky.altitude,
        sun_angular_diameter: sky.sun_angular_diameter,
        limb_darkening: sky.limb_darkening,
        moon_angular_diameter: sky.moon_angular_diameter,
        brightness: sky.brightness.max(0.0),
    }
}

/// The renderer's shadow settings from a scene's or a profile's.
pub(crate) fn shadow_settings_from(
    shadows: &ackee_scene::format::ShadowsDesc,
) -> ackee_render::shadows::ShadowSettings {
    ackee_render::shadows::ShadowSettings {
        distance: shadows.distance,
        cascades: shadows.cascades,
        resolution: shadows.resolution,
        soft: shadows.soft,
        contact: shadows.contact,
    }
}

/// The renderer's quality mode for the scene's.
pub(crate) fn upscaler_quality_from(
    quality: ackee_scene::format::UpscalerQualityDesc,
) -> ackee_render::UpscalerQuality {
    use ackee_scene::format::UpscalerQualityDesc as Desc;
    match quality {
        Desc::Native => ackee_render::UpscalerQuality::Native,
        Desc::Quality => ackee_render::UpscalerQuality::Quality,
        Desc::Balanced => ackee_render::UpscalerQuality::Balanced,
        Desc::Performance => ackee_render::UpscalerQuality::Performance,
        Desc::UltraPerformance => ackee_render::UpscalerQuality::UltraPerformance,
    }
}

pub(crate) fn post_settings_from(
    settings: &ackee_scene::volume::RenderSettings,
) -> ackee_render::PostSettings {
    ackee_render::PostSettings {
        exposure: match settings.exposure_mode {
            None => ackee_render::Exposure::Manual(settings.exposure),
            Some(ExposureModeDesc::Physical) => ackee_render::Exposure::Physical,
            Some(ExposureModeDesc::Auto(auto)) => {
                ackee_render::Exposure::Auto(ackee_render::AutoExposure {
                    min_ev: auto.min_ev,
                    max_ev: auto.max_ev,
                    speed_up: auto.speed_up,
                    speed_down: auto.speed_down,
                    compensation: auto.compensation,
                })
            }
        },
        bloom_threshold: settings.bloom_threshold,
        bloom_intensity: settings.bloom_intensity,
        tonemapping: settings.tonemapping,
        anti_aliasing: match settings.anti_aliasing {
            AntiAliasingDesc::None => ackee_render::AntiAliasing::None,
            AntiAliasingDesc::Fxaa => ackee_render::AntiAliasing::Fxaa,
            AntiAliasingDesc::Taa => ackee_render::AntiAliasing::Taa,
            AntiAliasingDesc::Fsr => ackee_render::AntiAliasing::Fsr,
            AntiAliasingDesc::Dlss => ackee_render::AntiAliasing::Dlss,
        },
        upscaler_quality: upscaler_quality_from(settings.upscaler_quality),
        sharpness: settings.sharpness,
        ray_reconstruction: settings.ray_reconstruction,
        ambient_occlusion: settings
            .ambient_occlusion
            .map(|ao| ackee_render::AmbientOcclusion {
                radius: ao.radius,
                intensity: ao.intensity,
            }),
        reflections: settings.reflections.map(|r| ackee_render::Reflections {
            mode: match r.mode {
                ReflectionModeDesc::Auto => ackee_render::ReflectionMode::Auto,
                ReflectionModeDesc::ScreenSpace => ackee_render::ReflectionMode::ScreenSpace,
                ReflectionModeDesc::RayTraced => ackee_render::ReflectionMode::RayTraced,
            },
            resolution: match r.resolution {
                ReflectionResolutionDesc::Half => ackee_render::ReflectionResolution::Half,
                ReflectionResolutionDesc::Full => ackee_render::ReflectionResolution::Full,
            },
            distance: r.distance,
            max_roughness: r.max_roughness,
            ..Default::default()
        }),
        depth_of_field: settings
            .depth_of_field
            .map(|dof| ackee_render::DepthOfField {
                max_radius: dof.max_radius,
                samples: dof.samples,
            }),
        motion_blur: settings.motion_blur.map(|blur| ackee_render::MotionBlur {
            shutter: blur.shutter,
            samples: blur.samples,
            max_pixels: blur.max_pixels,
        }),
    }
}

/// The sky image the renderer's environment came from (relative to the asset root), so it only
/// loads again when the scene names another.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoadedSky(pub Option<String>);

/// Loads the scene's sky into the renderer for the skybox and image-based lighting, or
/// removes it.
fn apply_sky(world: &mut World, skybox: Option<&str>, intensity: f32, asset_root: &Path) {
    let headless = ackee_render::is_headless(world);
    let loaded = world.resource::<LoadedSky>().and_then(|l| l.0.as_deref());
    if loaded != skybox || world.resource::<crate::sky::CurrentSky>().is_none() {
        // Nothing draws it in a headless world, so only what it does to the sun light is read
        // there; which sky it is still counts (Phase 50).
        let entry = match skybox {
            Some(path) if headless => ackee_asset::load_sky_light(asset_root.join(path))
                .map(|light| crate::sky::SkyEntry {
                    path: Some(path.to_owned()),
                    sky: None,
                    light,
                })
                .map_err(|e| e.to_string()),
            Some(path) => crate::sky::load(asset_root, path).map(|sky| crate::sky::SkyEntry {
                path: Some(path.to_owned()),
                light: sky.light,
                sky: Some(sky),
            }),
            None => Ok(crate::sky::SkyEntry::default()),
        };
        let entry = entry.unwrap_or_else(|error| {
            ackee_core::log::error!(%error, "cannot load the sky");
            crate::sky::SkyEntry {
                path: skybox.map(str::to_owned),
                ..Default::default()
            }
        });
        world.remove_resource::<crate::sky::SkyBlend>();
        // The scene's own sky, which the environment applying it already says it is.
        crate::sky::install(world, entry, false);
    }
    if let Some(renderer) = world.resource_mut::<Renderer>() {
        renderer.set_environment_intensity(intensity);
    }
}

/// A baked light probe volume on an entity: the file it was loaded from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LightProbes {
    pub path: PathBuf,
    /// The volume is baked by the hour ([`crate::probe_keyframes`]), so `path` names no file
    /// on disk and the keyframes beside it are what loads and reloads.
    pub keyframed: bool,
}

impl ackee_ecs::Component for LightProbes {}

/// The light probe file in the renderer and its modification time, so it loads again only when
/// another file is named or the file was baked again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedLightProbes {
    pub path: PathBuf,
    pub modified: Option<SystemTime>,
}

/// Loads a baked light probe volume into the renderer (one volume at a time: the last one
/// loaded). `force` loads it even when the same file is already loaded. A missing file leaves
/// the scene without probes and logs a hint to bake.
pub fn load_light_probes(world: &mut World, path: &Path, force: bool) {
    if ackee_render::is_headless(world) {
        return;
    }
    let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    let loaded = LoadedLightProbes {
        path: path.to_owned(),
        modified,
    };
    if !force && world.resource::<LoadedLightProbes>() == Some(&loaded) {
        return;
    }
    let volume = match ackee_asset::load_light_probes(path) {
        Ok(volume) => Some(volume),
        Err(error) => {
            ackee_core::log::warn!(%error, "no baked light probes; bake the lighting (`ackee bake`)");
            None
        }
    };
    world
        .resource_mut::<Renderer>()
        .expect("checked above")
        .set_light_probes(volume.as_ref());
    world.insert_resource(loaded);
}

/// Reloads the light probe volumes of the entities that have one (after a bake).
pub fn reload_light_probes(world: &mut World) {
    crate::probe_keyframes::reload_probe_keyframes(world);
    let paths: Vec<PathBuf> = world
        .query_ref::<&LightProbes>()
        .filter(|p| !p.keyframed)
        .map(|p| p.path.clone())
        .collect();
    for path in paths {
        load_light_probes(world, &path, true);
    }
}

/// Despawns every scene entity (without running `on_end_play`).
pub fn clear_scene(world: &mut World) {
    let entities: Vec<Entity> = world
        .query_ref::<(Entity, &SceneEntity)>()
        .map(|(e, _)| e)
        .collect();
    for entity in entities {
        despawn_entity(world, entity);
    }
    if let Some(map) = world.resource_mut::<EntityMap>() {
        map.clear();
    }
    if let Some(pending) = world.resource_mut::<PendingEntityRefs>() {
        pending.0.clear();
    }
    if let Some(physics) = world.resource_mut::<Physics>() {
        physics.clear();
    }
    if let Some(globals) = world.resource_mut::<Globals>() {
        globals.0.clear();
    }
    // So do the module resources' values, but for the persistent ones (Phase 87d on Phase 26).
    crate::data_systems::reset_resources(world, false);
    // The scenes added to it go with it (Phase 43a).
    world.remove_resource::<ackee_scene::AddedScenes>();
    world.remove_resource::<crate::level_streaming::LevelStreaming>();
    // A scene change is over once its scene is in (Phase 43d).
    world.remove_resource::<crate::scene_change::SceneChange>();
}

/// The scalability settings the player chose in an earlier run (`scalability.<name>` in
/// `player_settings.ron`, written by the named graphics settings), given to the renderer before
/// the first scene loads anything, so a 4 GB card's Low preset is in force from the title on.
/// Once a run.
fn restore_scalability(world: &mut World) {
    #[derive(Debug, Clone, Copy)]
    struct Restored;
    if world.resource::<Restored>().is_some() {
        return;
    }
    world.insert_resource(Restored);
    let Some(values) = world
        .resource::<ackee_scene::PlayerSettings>()
        .map(|settings| settings.values.clone())
    else {
        return;
    };
    let Some(renderer) = world.resource_mut::<Renderer>() else {
        return;
    };
    let mut scalability = renderer.scalability();
    let mut any = false;
    for (name, value) in values {
        let Some(name) = name.strip_prefix(SCALABILITY_PREFIX) else {
            continue;
        };
        let value = value as f32;
        any = true;
        match name {
            "texture_quality" => scalability.texture_quality = value as u32,
            "mesh_quality" => scalability.mesh_quality = value as u32,
            "lod_bias" => scalability.lod_bias = value,
            "foliage_density" => scalability.foliage_density = value,
            "foliage_distance" => scalability.foliage_distance = value,
            "shadow_resolution" => scalability.shadow_resolution = value as u32,
            "shadow_distance" => scalability.shadow_distance = value,
            "shadow_cascades" => scalability.shadow_cascades = value as u32,
            "light_budget" => scalability.light_budget = value as u32,
            "fog_beams" => scalability.fog_beams = value as u32,
            "shadow_filter" => scalability.shadow_filter = value as u32,
            "texture_budget_mb" => scalability.texture_budget_mb = value as u32,
            "particle_density" => scalability.particle_density = value,
            "terrain_detail" => scalability.terrain_detail = value,
            _ => {}
        }
    }
    // A texture budget handed to the run by name (`ACKEE_GRAPHICS`, a parity row's `graphics`)
    // decides what the first scene uploads, so it is in force before that scene loads, as a
    // player's own is (Phase 28i).
    if let Some(&(_, value)) = crate::render_volumes::startup_graphics()
        .iter()
        .find(|(name, _)| name == "texture_budget_mb")
    {
        scalability.texture_budget_mb = value.max(0.0) as u32;
        any = true;
    }
    // And how far out terrains keep their finer levels, which a run is handed the same way.
    if let Some(&(_, value)) = crate::render_volumes::startup_graphics()
        .iter()
        .find(|(name, _)| name == "terrain_detail")
    {
        scalability.terrain_detail = value;
        any = true;
    }
    if any {
        renderer.set_scalability(scalability);
    }
}

/// What a scalability setting is kept under in the player's settings.
pub const SCALABILITY_PREFIX: &str = "scalability.";

/// Lets go of what the cache holds under a `texture_quality` or `mesh_quality` other than the
/// renderer's now ([`ackee_render::Scalability`], ADR 0071), so the scene about to load uploads
/// its textures at the new size and its models from the levels the new setting keeps.
///
/// Textures and meshes nothing uses any more are freed. Called as a scene starts loading,
/// which is when a game's graphics preset is promised to take hold.
/// Gives material textures the project's `[texture_groups]` (Phase 75c): each one loaded
/// after this takes its group's size, level bias and streaming priority for the preset in
/// force (the four `texture_quality` levels, `ultra` to `low`). A texture in no group loads
/// exactly as it did before groups. Textures already loaded keep what they were loaded with
/// until the next scene load under another preset reloads them.
pub fn configure_texture_groups(
    world: &mut World,
    groups: &ackee_project::texture_groups::TextureGroupsSection,
) {
    if world.resource::<RenderAssetCache>().is_none() {
        world.insert_resource(RenderAssetCache::default());
    }
    let cache = world
        .resource_mut::<RenderAssetCache>()
        .expect("inserted above");
    cache.texture_groups = std::sync::Arc::new(groups.clone());
}

fn refit_render_cache(world: &mut World) {
    let Some(quality) = world.resource::<Renderer>().map(|renderer| {
        let scalability = renderer.scalability();
        (
            scalability.texture_quality,
            scalability.mesh_quality,
            // Whether textures stream (`texture_budget_mb`, Phase 28i): one uploaded whole
            // stays whole and one that streams keeps streaming, so turning the budget on or
            // off reloads them, as a new `texture_quality` does.
            renderer.texture_streaming_active(),
        )
    }) else {
        return;
    };
    if world.resource::<RenderAssetCache>().is_none() {
        world.insert_resource(RenderAssetCache::default());
    }
    let cache = world
        .resource_mut::<RenderAssetCache>()
        .expect("inserted above");
    let Some(before) = cache.loaded_quality.replace(quality) else {
        return;
    };
    let mut evicted: Vec<Handle<GpuTexture>> = Vec::new();
    if before.0 != quality.0 || before.2 != quality.2 {
        evicted.extend(cache.material_textures.drain().map(|(_, handle)| handle));
        evicted.extend(cache.model_textures.drain().map(|(_, handle)| handle));
        cache.content_textures.clear();
    }
    let mut evicted_meshes: Vec<Handle<GpuMesh>> = Vec::new();
    if before.1 != quality.1 {
        evicted_meshes.extend(cache.meshes.drain().map(|(_, handle)| handle));
        evicted_meshes.extend(cache.model_meshes.drain().map(|(_, handle)| handle));
        evicted_meshes.extend(cache.primitive_meshes.drain().flat_map(|(_, parts)| parts));
    }
    if evicted.is_empty() && evicted_meshes.is_empty() {
        return;
    }
    let renderer = world.resource::<Renderer>().expect("read above");
    let meshes_in_use = renderer.meshes_in_use(world);
    let renderer = world.resource_mut::<Renderer>().expect("read above");
    let in_use = renderer.textures_in_use();
    evicted.sort_unstable_by_key(|handle| handle.to_bits());
    evicted.dedup();
    for texture in evicted {
        if !in_use.contains(&texture) {
            renderer.remove_texture(texture);
        }
    }
    evicted_meshes.sort_unstable_by_key(|handle| handle.to_bits());
    evicted_meshes.dedup();
    for mesh in evicted_meshes {
        if !meshes_in_use.contains(&mesh) {
            renderer.remove_mesh(mesh);
        }
    }
}

/// Frees what the cache holds that nothing in the world draws any more: meshes no entity or
/// foliage set uses, and material textures no live material names.
///
/// Called once a scene has replaced another -- a mission loaded, a save loaded, the scene hot
/// reloaded -- after the new scene has spawned, so what both scenes use stays loaded and what
/// only the old one used goes. Without it every mission a campaign played stayed in GPU
/// memory until the game quit. Sprite and UI images, skeletons, virtual meshes and parsed
/// files stay cached.
pub fn free_unused_render_assets(world: &mut World) {
    let Some(renderer) = world.resource::<Renderer>() else {
        return;
    };
    if world.resource::<RenderAssetCache>().is_none() {
        return;
    }
    let mut keep = renderer.meshes_in_use(world);
    let textures_in_use = renderer.textures_in_use();
    let cache = world
        .resource_mut::<RenderAssetCache>()
        .expect("checked above");
    // A model's primitives stay or go together: one still drawn keeps the file's list, and
    // with it every handle in the list, whichever other map names them too.
    let kept_parts: Vec<Handle<GpuMesh>> = cache
        .primitive_meshes
        .values()
        .filter(|parts| parts.iter().any(|mesh| keep.contains(mesh)))
        .flatten()
        .copied()
        .collect();
    keep.extend(kept_parts);
    let mut meshes = Vec::new();
    cache.primitive_meshes.retain(|_, parts| {
        if parts.iter().any(|mesh| keep.contains(mesh)) {
            return true;
        }
        meshes.extend(parts.iter().copied());
        false
    });
    let mut unused_mesh = |mesh: &Handle<GpuMesh>| {
        let unused = !keep.contains(mesh);
        if unused {
            meshes.push(*mesh);
        }
        unused
    };
    cache.meshes.retain(|_, mesh| !unused_mesh(mesh));
    cache.model_meshes.retain(|_, mesh| !unused_mesh(mesh));
    let mut textures = Vec::new();
    let mut unused_texture = |texture: &Handle<GpuTexture>| {
        let unused = !textures_in_use.contains(texture);
        if unused {
            textures.push(*texture);
        }
        unused
    };
    cache
        .material_textures
        .retain(|_, texture| !unused_texture(texture));
    cache
        .model_textures
        .retain(|_, texture| !unused_texture(texture));
    cache.content_textures.retain(|_, uploads| {
        uploads.retain(|(_, texture)| textures_in_use.contains(texture));
        !uploads.is_empty()
    });
    meshes.sort_unstable_by_key(|handle| handle.to_bits());
    meshes.dedup();
    textures.sort_unstable_by_key(|handle| handle.to_bits());
    textures.dedup();
    if meshes.is_empty() && textures.is_empty() {
        return;
    }
    let renderer = world.resource_mut::<Renderer>().expect("checked above");
    let freed_meshes = meshes
        .into_iter()
        .filter(|&mesh| renderer.remove_mesh(mesh))
        .count();
    let freed_textures = textures
        .into_iter()
        .filter(|&texture| renderer.remove_texture(texture))
        .count();
    ackee_core::log::info!(
        meshes = freed_meshes,
        textures = freed_textures,
        "freed what the last scene alone used"
    );
}

/// The level of detail a model is loaded from under the renderer's `mesh_quality`, where that
/// is not the model itself: its second level, for a model with levels, at `mesh_quality` 2, or
/// at 1 where its finest level is heavier than [`HEAVY_MESH_TRIANGLES`].
///
/// [`HEAVY_MESH_TRIANGLES`]: ackee_render::scalability::HEAVY_MESH_TRIANGLES
fn quality_level(
    cache: &mut RenderAssetCache,
    asset_root: &Path,
    mesh: &MeshDesc,
    mesh_quality: u32,
) -> Option<String> {
    let MeshDesc::Gltf(path) = mesh else {
        return None;
    };
    if mesh_quality == 0 {
        return None;
    }
    let model = asset_root.join(path);
    let settings =
        ackee_scene::format::ModelSettings::load_for_cached(&model, &mut cache.model_settings)
            .ok()?;
    if settings.lods.len() < 2 || settings.virtual_geometry {
        return None;
    }
    let next = settings.lods[1].model.clone()?;
    if mesh_quality == 1 {
        let triangles: usize = load_model(cache, &model)?
            .primitives
            .iter()
            .map(|primitive| primitive.mesh.indices.len() / 3)
            .sum();
        if triangles <= ackee_render::scalability::HEAVY_MESH_TRIANGLES {
            return None;
        }
    }
    Some(next)
}

/// Despawns an entity and its descendants (without running `on_end_play`) and frees their
/// GPU materials.
pub fn despawn_entity(world: &mut World, entity: Entity) -> bool {
    if !world.is_alive(entity) {
        return false;
    }
    let family = ackee_scene::hierarchy::with_descendants(world, entity);
    ackee_scene::hierarchy::detach(world, entity);
    for &member in family.iter().rev() {
        release_entity(world, member);
        world.despawn(member);
    }
    true
}

/// Gives back what the engine holds for one entity about to be despawned: its materials, its
/// terrain and foliage, its groom, a light probe volume, its place in the scene's id map. Not
/// its children, and not the entity itself.
///
/// [`despawn_entity`] runs it for each entity it despawns, and the script host for each one a
/// script despawns ([`ackee_script_host::ScriptHost::set_despawn_cleanup`]), so every way an
/// entity leaves frees the same things.
pub fn release_entity(world: &mut World, member: Entity) {
    // Remove observers first (Phase 66b), while everything the entity holds is still there.
    world.notify_despawn(member);
    // A crowd's agents are entities of their own (Phase 67a), and go with it.
    crate::crowds::release_agents(world, member);
    // An entity with material parameters of its own (Phase 74c) wears its shared materials
    // again, so they are given back below, and its copies are freed.
    crate::entity_materials::release(world, member);
    {
        if world.get::<LightProbes>(member).is_some() {
            world.remove_resource::<LoadedLightProbes>();
            world.remove_resource::<crate::probe_keyframes::ProbeKeyframes>();
            if let Some(renderer) = world.resource_mut::<Renderer>() {
                renderer.set_light_probes(None);
            }
        }
        if let Some(terrain) = world.get::<TerrainRenderer>(member).copied()
            && let Some(renderer) = world.resource_mut::<Renderer>()
        {
            renderer.destroy_terrain(terrain.terrain);
        }
        if let Some(foliage) = world.get::<ackee_render::FoliageRenderer>(member).copied()
            && let Some(renderer) = world.resource_mut::<Renderer>()
        {
            renderer.destroy_foliage(foliage.foliage);
        }
        if let Some(foliage) = world.get_mut::<crate::terrain_foliage::TerrainFoliage>(member) {
            let materials = std::mem::take(&mut foliage.materials);
            let impostors = std::mem::take(&mut foliage.impostors);
            for material in materials {
                release_material(world, material);
            }
            if let Some(renderer) = world.resource_mut::<Renderer>() {
                for impostor in impostors {
                    renderer.destroy_impostor(impostor);
                }
            }
        }
        // A crowd's impostor and the posed mesh it was baked from (Phase 67c).
        if let Some((impostor, posed)) = world
            .get_mut::<crate::render_extras::VatCrowd>(member)
            .and_then(|crowd| crowd.impostor.take())
            && let Some(renderer) = world.resource_mut::<Renderer>()
        {
            renderer.destroy_impostor(impostor);
            renderer.remove_mesh(posed);
        }
        // A model's impostor (Phase 51g), shared by every entity drawing that model alike: the
        // last of them gives it back.
        crate::impostors::release(world, member);
        let material = world
            .get::<MeshRenderer>(member)
            .map(|r| r.material)
            .or_else(|| world.get::<SkinnedMeshRenderer>(member).map(|r| r.material));
        if let Some(material) = material {
            release_material(world, material);
        }
        // A character's further primitives each hold a material of their own.
        let parts: Vec<Handle<Material>> = world
            .get::<MeshParts>(member)
            .map(|parts| parts.parts.iter().map(|part| part.material).collect())
            .unwrap_or_default();
        for material in parts {
            release_material(world, material);
        }
        // So do levels of detail with a material file of their own, and the further
        // primitives of levels that carry them (the first level's are the entity's parts,
        // given back above).
        let levels: Vec<Handle<Material>> = world
            .get::<ackee_render::MeshLods>(member)
            .map(|lods| {
                let own = lods.levels.iter().filter_map(|level| level.material);
                let parts = lods
                    .level_parts
                    .iter()
                    .zip(&lods.levels)
                    .zip(lod_is_model(&lods.levels))
                    .filter(|(_, is_model)| !is_model)
                    .flat_map(|((parts, _), _)| parts.iter().map(|part| part.material));
                own.chain(parts).collect()
            })
            .unwrap_or_default();
        for material in levels {
            release_material(world, material);
        }
        // A groom's buffers, with its last wearer. Hair rides on children of the character it
        // belongs to, and `with_descendants` above has those children in this list.
        if let Some(path) = world
            .get::<crate::hair::HairSimulation>(member)
            .map(|hair| hair.path().to_owned())
        {
            release_groom(world, &path);
        }
        if let Some(SceneId(id)) = world.get::<SceneId>(member).copied()
            && let Some(map) = world.resource_mut::<EntityMap>()
        {
            map.remove(id);
        }
    }
}

/// Which levels of detail are the model itself rather than a file of their own: the levels
/// whose mesh is the first level's, whose further primitives are the entity's own parts.
fn lod_is_model(levels: &[ackee_render::LodLevel]) -> Vec<bool> {
    let first = levels.first().map(|level| level.mesh);
    levels
        .iter()
        .map(|level| Some(level.mesh) == first)
        .collect()
}

/// Drops an entity's use of a material, freeing it with its last user. Materials the game
/// plugin didn't create (by gameplay or tool code) are freed right away.
///
/// The cache is taken out of the world rather than borrowed from it, because the count and the
/// renderer are needed at once; it goes back before this returns. Callers that already hold the
/// cache out of the world must use [`release_shared_material`] instead and hand it theirs --
/// releasing against a cache that is not there frees every handle, whatever its share count.
fn release_material(world: &mut World, material: Handle<Material>) {
    let mut cache = world.remove_resource::<RenderAssetCache>();
    release_shared_material(cache.as_mut(), world.resource_mut::<Renderer>(), material);
    if let Some(cache) = cache {
        world.insert_resource(cache);
    }
}

/// Drops one use of a material against the cache that counts its users, freeing it in the
/// renderer with the last of them.
///
/// `cache` of `None` means "this material is not shared", which frees it at once; that is the
/// answer for a material gameplay or tool code created, and the wrong answer for one
/// [`shared_material`] handed out. `renderer` of `None` keeps the count and frees nothing,
/// which is what a caller passes for a handle the entity is still wearing.
fn release_shared_material(
    cache: Option<&mut RenderAssetCache>,
    renderer: Option<&mut Renderer>,
    material: Handle<Material>,
) {
    let mut free = true;
    if let Some(cache) = cache
        && let Some((key, shared)) = cache
            .materials
            .iter_mut()
            .find(|(_, shared)| shared.handle == material)
    {
        shared.users -= 1;
        free = shared.users == 0;
        if free {
            let key = key.clone();
            cache.materials.remove(&key);
        }
    }
    if free && let Some(renderer) = renderer {
        renderer.remove_material(material);
    }
}

/// Sets the fields gameplay gave a spawned prefab (ABI 1.51's `prefab_spawn_with`) on the
/// components [`attach_entity_tree`] has just added, before any of them begins to play. A
/// component the prefab has not got is skipped, and logged.
fn set_spawned_fields(
    world: &mut World,
    entity: Entity,
    path: &str,
    overrides: Vec<ackee_script_host::FieldOverride>,
) {
    if overrides.is_empty() || world.resource::<ScriptHost>().is_none() {
        return;
    }
    world.resource_scope::<ScriptHost, _>(|world, host| {
        for o in overrides {
            if let Err(error) = host.set_property(world, entity, &o.component, &o.field, o.value) {
                ackee_core::log::warn!(
                    prefab = %path,
                    component = %o.component,
                    field = %o.field,
                    %error,
                    "prefab_spawn_with: the field was not set"
                );
            }
        }
    });
}

/// Adds the components described by a (prefab-resolved) entity description. Children in
/// the description are not spawned; see [`attach_entity_tree`].
pub fn attach_entity(world: &mut World, entity: Entity, desc: &EntityDesc, asset_root: &Path) {
    let transform = desc.transform.to_transform();
    let _ = world.insert(entity, transform);
    let _ = world.insert(
        entity,
        SceneEntity {
            source: desc.without_children(),
        },
    );
    ackee_scene::ids::assign_scene_id(world, entity, desc.id);
    if let Some(name) = &desc.name {
        let _ = world.insert(entity, Name(name.clone()));
    }
    if let Some(camera) = desc.camera {
        let _ = world.insert(
            entity,
            Camera {
                fov_y_radians: camera.fov_degrees.to_radians(),
                near: camera.near,
                far: camera.far,
                clear_color: camera.clear_color.map(f64::from),
                active: true,
                physical: camera.physical.map(|p| ackee_render::PhysicalCamera {
                    aperture: p.aperture,
                    shutter: p.shutter,
                    iso: p.iso,
                    focal_length: p.focal_length,
                    sensor_height: p.sensor_height,
                    focus_distance: p.focus_distance,
                    exposure_compensation: p.exposure_compensation,
                }),
                pipeline: camera.pipeline.map(|pipeline| match pipeline {
                    ackee_scene::format::CameraPipeline::Forward => {
                        ackee_render::RenderPipeline::Forward
                    }
                    ackee_scene::format::CameraPipeline::Deferred => {
                        ackee_render::RenderPipeline::Deferred
                    }
                }),
            },
        );
    }
    if let Some(light) = desc.directional_light {
        let _ = world.insert(
            entity,
            DirectionalLight {
                color: light.color,
                intensity: light.intensity,
                ambient: light.ambient,
                shadows: light.shadows,
                temperature: light.temperature,
                angular_diameter: light.angular_diameter,
                sun: light.sun,
                moon: light.moon,
            },
        );
    }
    if let Some(light) = desc.point_light {
        let _ = world.insert(
            entity,
            PointLight {
                color: light.color,
                intensity: light.intensity,
                range: light.range,
                shadows: light.shadows,
                temperature: light.temperature,
                radius: light.radius,
            },
        );
    }
    if let Some(light) = &desc.spot_light {
        // The photometric profile, cooked to a small table the shader multiplies by.
        let profile = light
            .profile
            .as_deref()
            .and_then(|file| load_photometric_profile(world, &asset_root.join(file)));
        let _ = world.insert(
            entity,
            SpotLight {
                color: light.color,
                intensity: light.intensity,
                range: light.range,
                inner_angle: light.inner_degrees.to_radians(),
                outer_angle: light.outer_degrees.to_radians(),
                shadows: light.shadows,
                temperature: light.temperature,
                radius: light.radius,
                profile,
                volumetric: light.volumetric.max(0.0),
            },
        );
    }
    if let Some(light) = desc.rect_light {
        let _ = world.insert(
            entity,
            ackee_render::RectLight {
                color: light.color,
                intensity: light.intensity,
                size: light.size,
                range: light.range,
                two_sided: light.two_sided,
                temperature: light.temperature,
            },
        );
    }
    if let Some(light) = desc.disc_light {
        let _ = world.insert(
            entity,
            ackee_render::DiscLight {
                color: light.color,
                intensity: light.intensity,
                radius: light.radius,
                range: light.range,
                two_sided: light.two_sided,
                temperature: light.temperature,
            },
        );
    }
    if let Some(probes) = &desc.light_probes {
        let path = asset_root.join(&probes.file);
        let _ = world.insert(
            entity,
            LightProbes {
                path: path.clone(),
                keyframed: !probes.times.is_empty(),
            },
        );
        if probes.times.is_empty() {
            load_light_probes(world, &path, false);
        } else {
            // A volume baked by the hour: every keyframe is loaded and the clock chooses
            // between them (see [`crate::probe_keyframes`]). `path` is never written by such
            // a bake and is kept only as the name the keyframes are spelled from.
            crate::probe_keyframes::load_probe_keyframes(world, asset_root, probes);
        }
    }
    if let Some(probe) = &desc.reflection_probe {
        let _ = world.insert(
            entity,
            ackee_render::ReflectionProbe {
                half_extents: Vec3::from(probe.size) * 0.5,
                blend: probe.blend,
            },
        );
        // Its cube captured at bake time, for the Downlevel tier (Phase 50f).
        if let Some(path) = &probe.captured {
            crate::reflection_capture::load_captured(world, entity, asset_root, path);
        }
    }
    if let Some(decal) = &desc.decal {
        // The images go into the renderer's own atlas, which is what a per-fragment decal loop
        // can read: there is no binding a texture per decal when the loop is inside a shader
        // that has already bound its material.
        let layer = decal.image.as_ref().and_then(|path| {
            let albedo = load_decal_image(&asset_root.join(path))?;
            let normal = decal
                .normal
                .as_ref()
                .and_then(|path| load_decal_image(&asset_root.join(path)));
            world
                .resource_mut::<ackee_render::Renderer>()?
                .decal_image(&albedo, normal.as_ref())
        });
        let _ = world.insert(
            entity,
            ackee_render::Decal {
                desc: ackee_render::decals::DecalDesc {
                    base_color: decal.base_color,
                    roughness: decal.roughness,
                    metallic: decal.metallic,
                    normal_strength: decal.normal_strength,
                    color_blend: decal.color_blend,
                    surface_blend: decal.surface_blend,
                    angle_fade: decal.angle_fade,
                    edge_fade: decal.edge_fade,
                    image: layer,
                },
            },
        );
    }
    if let Some(volume) = &desc.fog_volume {
        let _ = world.insert(
            entity,
            ackee_render::FogVolume {
                shape: volume.shape,
                blend: volume.blend,
                fog: fog_from(&volume.fog),
            },
        );
    }
    if let Some(smoke) = &desc.smoke_volume {
        let _ = world.insert(entity, ackee_render::SmokeVolume::new(*smoke));
    }
    if let Some(zone) = &desc.wind_zone {
        let _ = world.insert(entity, crate::wind::WindZone::from_desc(zone));
    }
    if let Some(link) = &desc.nav_link {
        let _ = world.insert(entity, crate::navigation::NavLink(link.clone()));
    }
    if let Some(area) = &desc.nav_area {
        let _ = world.insert(entity, crate::navigation::NavArea(area.clone()));
    }
    if let Some(zone) = &desc.reverb_zone {
        let _ = world.insert(entity, crate::reverb_zones::ReverbZone::from_desc(zone));
    }
    // Agents (Phase 45): memory, a tree, senses, and what senses find.
    if let Some(board) = &desc.blackboard {
        let _ = world.insert(entity, crate::blackboard::Blackboard::from_desc(board));
    }
    if let Some(behaviour) = &desc.behaviour {
        let _ = world.insert(
            entity,
            crate::behaviour::Behaviour::new(behaviour.tree.clone(), behaviour.running),
        );
    }
    // A state graph (Phase 87a) and a camera rig (87c).
    if let Some(machine) = &desc.state_machine {
        let _ = world.insert(
            entity,
            crate::state_machines::StateMachine::new(machine.machine.clone(), machine.running),
        );
    }
    if let Some(rig) = &desc.camera_rig {
        let _ = world.insert(entity, crate::gameplay_cameras::CameraRig::new(rig.clone()));
    }
    // A cinematic camera rig (Phase 81b).
    if let Some(rig) = &desc.cine_camera {
        let _ = world.insert(entity, crate::cine_cameras::CineCamera::new(rig.clone()));
    }
    if let Some(perception) = &desc.perception {
        let _ = world.insert(
            entity,
            crate::perception::Perceiver::new(perception.clone()),
        );
    }
    if let Some(perceivable) = &desc.perceivable {
        let _ = world.insert(
            entity,
            crate::perception::Perceivable::from_desc(perceivable),
        );
    }
    // A vehicle on its chassis (Phase 46a): the physics solves it from its next step.
    if let Some(vehicle) = &desc.vehicle {
        let _ = world.insert(entity, ackee_physics::Vehicle::new(vehicle.clone()));
    }
    // Painted foliage (Phase 77f), drawn once there is a renderer.
    if let Some(painted) = &desc.painted_foliage {
        let _ = world.insert(
            entity,
            crate::painted_foliage::PendingPaintedFoliage(painted.file.clone()),
        );
    }
    // The data layer it belongs to (Phase 77d).
    if let Some(layer) = &desc.data_layer {
        let _ = world.insert(entity, crate::data_layers::DataLayerMember(layer.clone()));
    }
    if let Some(volume) = &desc.streaming_volume {
        let _ = world.insert(
            entity,
            crate::level_streaming::StreamingVolume::from_desc(volume),
        );
    }
    // A spline's curve, for gameplay that follows it (Phase 78b, ABI 1.51); the bent mesh and
    // the instances the editor baked from it are the entity's mesh and children as before.
    if let Some(spline) = &desc.spline {
        match crate::splines::spline_curve(spline) {
            Ok(curve) => {
                let _ = world.insert(entity, crate::splines::SplinePath::new(curve));
            }
            Err(error) => {
                ackee_core::log::warn!(%error, "a spline section's curve is not kept");
            }
        }
    }
    // A runtime point-graph volume (Phase 79d); a stored one's output is its children.
    if let Some(procedural) = desc.procedural.as_ref().filter(|p| p.runtime) {
        match crate::procedural::ProceduralVolume::load(procedural, asset_root) {
            Ok(volume) => {
                let _ = world.insert(entity, volume);
            }
            Err(error) => {
                ackee_core::log::error!(%error, graph = %procedural.graph, "cannot read a procedural volume's graph");
            }
        }
    }
    // Rooms and portals, which the renderer culls with (ADR 0064).
    if let Some(room) = &desc.room {
        let _ = world.insert(entity, ackee_render::Room::from_desc(room));
    }
    if let Some(portal) = &desc.portal {
        let _ = world.insert(entity, ackee_render::Portal::from_desc(portal));
    }
    if let Some(mirror) = &desc.planar_reflection {
        let _ = world.insert(entity, ackee_render::PlanarReflection::from_desc(mirror));
    }
    if let Some(sky) = &desc.sky_atmosphere {
        // The night is drawn from it too (Phase 50e), in a system of its own.
        world.insert_resource(crate::sky::SceneAtmosphere(*sky));
        if let Some(renderer) = world.resource_mut::<ackee_render::Renderer>() {
            renderer.set_atmosphere(Some(atmosphere_from(sky)));
        }
    }
    if let Some(volume) = &desc.render_volume {
        let profile = match &volume.profile {
            Some(path) => match ackee_scene::volume::RenderProfile::load(&asset_root.join(path)) {
                Ok(profile) => profile,
                Err(error) => {
                    ackee_core::log::error!(%error, "cannot load a render profile");
                    Default::default()
                }
            },
            None => Default::default(),
        };
        let _ = world.insert(
            entity,
            ackee_render::RenderVolume {
                profile: profile.over(&volume.overrides),
                shape: volume.shape,
                blend: volume.blend,
                priority: volume.priority,
            },
        );
    }
    if let Some(terrain) = &desc.terrain {
        let felled = &terrain.felled;
        let terrain = ackee_terrain::Terrain {
            asset: asset_root.join(&terrain.asset),
            world_size: terrain.world_size,
            height_scale: terrain.height_scale,
            layer: terrain.layer.clone(),
            friction: terrain.friction,
            layer_friction: terrain.layer_friction.clone(),
            load_radius: terrain.load_radius,
            tile_budget: terrain.tile_budget,
        };
        // A terrain made from a layer stack whose tiles are not built yet (a committed
        // generator graph, Phase 51j) is built beside its manifest first; a cooked one has its
        // tiles in the pack.
        if let Err(error) = ackee_terragen::build::build_tiles(
            &terrain.asset,
            terrain.world_size,
            terrain.height_scale,
            ackee_terragen::build::Hashes::Check,
        ) {
            ackee_core::log::error!(%error, "cannot build the terrain from its stack");
        }
        // The manifest now; tiles stream in around the sources (headless servers too, for
        // physics).
        match ackee_terrain::TerrainManifest::load(&terrain.asset) {
            Ok(manifest) => {
                attach_terrain_renderer(world, entity, &terrain, &manifest, asset_root);
                // Foliage layers load on headless worlds too: their trees collide.
                let mut foliage =
                    crate::terrain_foliage::load_foliage_layers(&manifest, asset_root);
                let corner = world
                    .get::<Transform>(entity)
                    .map_or(Vec3::ZERO, |t| t.translation);
                let layout = terrain.layout(&manifest);
                let ground = ground_map(world, &manifest, asset_root).map(|map| {
                    let at = layout.tile_corner_in(corner, 0, 0);
                    let size = layout.tile_size();
                    ackee_render::FoliageGround {
                        map,
                        corner: [at.x, at.z],
                        size: [size * layout.tiles.0 as f32, size * layout.tiles.1 as f32],
                    }
                });
                crate::terrain_foliage::create_foliage_renderer(
                    world,
                    entity,
                    (&mut foliage, ground),
                    asset_root,
                    |world, mesh| foliage_lod(world, asset_root, mesh),
                );
                let mut trees = ackee_terrain::TerrainTrees::new(foliage.trees.clone());
                crate::terrain_trees::lay_down(&mut trees, felled);
                let _ = world.insert(entity, trees);
                let _ = world.insert(entity, foliage);
                if let Some(generated) = ackee_terragen::runtime::load(&terrain.asset, &manifest) {
                    let _ = world.insert(entity, generated);
                }
                let layout = terrain.layout(&manifest);
                let settings = ackee_terrain::StreamingSettings {
                    // Every loaded tile fits on the GPU.
                    tile_budget: (terrain.tile_budget as usize)
                        .min(ackee_render::terrain::MAX_TERRAIN_SLOTS as usize),
                    ..Default::default()
                };
                let streamer =
                    ackee_terrain::TerrainStreamer::new(&terrain.asset, manifest, layout, settings);
                let _ = world.insert(entity, crate::terrain_streaming::TerrainStream(streamer));
            }
            Err(error) => ackee_core::log::warn!(%error, "cannot load the terrain"),
        }
        let _ = world.insert(entity, terrain);
    }
    if let Some(source) = desc.streaming_source {
        let _ = world.insert(
            entity,
            ackee_terrain::StreamingSource {
                collider_radius: source.collider_radius,
            },
        );
    }
    // A soft body (Phase 62c) is its own physics: no rigid body or collider of its own.
    if let Some(settings) = &desc.soft_body {
        let _ = world.insert(
            entity,
            crate::soft_bodies::PendingSoftBody(settings.clone(), desc.mesh.clone()),
        );
    }
    // Rendering extras (Phase 63): a flare on a light, a crowd from a baked mesh.
    if let Some(section) = &desc.lens_flare {
        match crate::render_extras::load_flare(asset_root, section) {
            Ok(flare) => {
                let _ = world.insert(entity, flare);
            }
            Err(error) => ackee_core::log::warn!(%error, "a lens flare is left out"),
        }
    }
    if let Some(crowd) = &desc.vat_crowd {
        let _ = world.insert(
            entity,
            crate::render_extras::PendingVatCrowd(crowd.clone(), desc.material.clone()),
        );
    }
    // Its model as an impostor in the distance (Phase 51g), baked once the mesh is here.
    if let Some(impostor) = desc.impostor {
        let _ = world.insert(entity, crate::impostors::PendingImpostor(impostor));
        // The model it is of, which a bake through the tool jobs reads (Phase 57f).
        if let Some(model) = desc.mesh.as_ref().and_then(mesh_desc_path) {
            let _ = world.insert(
                entity,
                crate::impostors::ImpostorModel(asset_root.join(model)),
            );
        }
    }
    if let Some(body) = desc.rigid_body.filter(|_| desc.soft_body.is_none()) {
        let _ = world.insert(entity, RigidBody(body));
    }
    // A destructible's body is made of its pieces' colliders (Phase 62b): the entity's own
    // collider is what they copy.
    if let Some(section) = &desc.destructible {
        let _ = world.insert(
            entity,
            crate::destruction::PendingDestructible(section.clone(), desc.collider.clone()),
        );
    }
    if let Some(collider) = desc
        .collider
        .as_ref()
        .filter(|_| desc.destructible.is_none() && desc.soft_body.is_none())
    {
        let mut collider = collider.clone();
        if let Some(file) = &collider.material
            && let Some(material) = physics_material(world, &asset_root.join(file))
        {
            collider.apply_material(&material);
        }
        if let Some(mesh) = collider.shape.mesh() {
            let hull = matches!(collider.shape, ShapeDesc::ConvexHull { .. });
            if let Some(geometry) = collision_geometry(world, &asset_root.join(mesh), hull) {
                let _ = world.insert(entity, ColliderMesh(geometry));
            }
        }
        let _ = world.insert(entity, Collider(collider));
    }
    // Water (Phase 52): a body of water, what floats on it and who swims in it.
    if let Some(water) = &desc.water_body {
        match crate::water::load_body(asset_root, water) {
            Ok(body) => {
                let _ = world.insert(entity, body);
            }
            Err(error) => ackee_core::log::error!(%error, "cannot load a water body"),
        }
    }
    if let Some(buoyancy) = &desc.buoyancy {
        // The collider's box, or a metre cube.
        let half = match desc.collider.as_ref().map(|c| &c.shape) {
            Some(ShapeDesc::Cuboid { half_extents }) => Vec3::from_array(*half_extents),
            Some(ShapeDesc::Ball { radius }) => Vec3::splat(*radius),
            Some(ShapeDesc::Capsule {
                radius,
                half_height,
            }) => Vec3::new(*radius, half_height + radius, *radius),
            _ => Vec3::splat(0.5),
        };
        let _ = world.insert(entity, crate::water::floating(buoyancy, half));
    }
    if let Some(swimmer) = &desc.swimmer {
        let _ = world.insert(entity, crate::water::swimmer(swimmer));
    }
    if let Some(volume) = &desc.weather_volume {
        let _ = world.insert(entity, crate::weather_map::WeatherVolume(volume.clone()));
    }
    if let Some(motor) = &desc.wind_motor {
        let _ = world.insert(entity, crate::wind::WindMotor(*motor));
    }
    if let Some(cell) = &desc.storm_cell {
        let _ = world.insert(
            entity,
            crate::weather_map::StormCellMarker {
                desc: *cell,
                storm: None,
            },
        );
    }
    // Gameplay frameworks (Phase 54): tags, attributes and the effects on them, smart objects.
    crate::gameplay::spawn_sections(world, entity, desc);
    // 2D (Phase 58): tilemaps, 2D physics, 2D lights, nine-slices and 2D skeletons.
    crate::two_d::spawn_sections(world, entity, desc, asset_root, &mut |world, path| {
        load_texture(world, path)
    });
    if let Some(joint) = &desc.joint {
        // `joint.other` is a scene id; physics finds the entity once it exists.
        let _ = world.insert(entity, Joint::new(joint.clone()));
    }
    if let Some(controller) = desc.character_controller {
        let _ = world.insert(
            entity,
            CharacterController {
                desc: controller,
                grounded: false,
            },
        );
    }
    if let Some(replicated) = &desc.replicated {
        let _ = world.insert(entity, ackee_net::Replicated::from_desc(replicated));
    }
    if let Some(socket) = &desc.socket {
        let _ = world.insert(entity, Socket::from_desc(socket));
    }
    // The character, if the entity is one: its model stands in for a `mesh` the entity does
    // not have, so a scene that names a character names nothing else.
    let character = desc
        .character
        .as_ref()
        .and_then(|character| load_character(world, character, asset_root));
    let mesh = desc
        .mesh
        .clone()
        .or_else(|| character.as_ref().map(|c| MeshDesc::Gltf(c.model.clone())));
    if let Some(mesh) = &mesh {
        attach_mesh(world, entity, mesh, desc, asset_root, character.as_ref());
    }
    if let Some(character) = character {
        let _ = world.insert(entity, character);
    }
    // The grooms the character and the entity name, after the character is on the entity and
    // after the animator is, so a groom's joint is looked up against the skeleton it will be
    // posed with. Cloth follows for the same reason: its particles are skinned against that
    // skeleton and its capsules come from the ragdoll the mesh path has just attached.
    crate::hair::attach_hair(world, entity, desc, asset_root);
    crate::cloth::attach_cloth(world, entity, desc, asset_root);
    if let Some(camera) = desc.camera_2d {
        let _ = world.insert(
            entity,
            Camera2d {
                height: camera.height,
                clear_color: camera.clear_color.map(f64::from),
                active: true,
            },
        );
    }
    if let Some(sprite) = &desc.sprite {
        // An image the cook packed into an atlas is drawn as its region of the page (58d).
        let source = sprite
            .texture
            .as_ref()
            .map(|file| crate::atlases::sprite_source(world, asset_root, file));
        let texture = source
            .as_ref()
            .and_then(|source| load_texture(world, &source.path));
        let mut animator =
            SpriteAnimator::new(sprite.sheet, sprite.frame, sprite.animations.clone())
                .with_region(source.map_or(crate::atlases::WHOLE, |s| s.region));
        if let Some(name) = &sprite.play
            && !animator.play(name)
        {
            ackee_core::log::warn!(animation = %name, entity = ?desc.name, "unknown sprite animation");
        }
        // A normal map lights the sprite per pixel under 2D lights (58c).
        let normal_map = sprite
            .normal_map
            .as_ref()
            .and_then(|file| load_normal_map(world, &asset_root.join(file)));
        let _ = world.insert(
            entity,
            Sprite {
                texture,
                color: sprite.color,
                size: sprite.size,
                anchor: sprite.anchor,
                layer: sprite.layer,
                flip_x: sprite.flip_x,
                flip_y: sprite.flip_y,
                uv_rect: animator.uv_rect(),
                normal_map,
            },
        );
        let _ = world.insert(entity, animator);
    }
    if let Some(particles) = &desc.particles {
        let seed = world.resource::<SceneEnvironment>().map_or(1, |e| e.0.seed);
        let seed = (u64::from(seed) << 32) | u64::from(entity.index());
        let emitter = build_emitter(world, asset_root, particles.clone(), seed, 0);
        let _ = world.insert(entity, emitter);
    }
    // An effect (Phase 76): seeded as `particles` above would be, so a converted emitter runs
    // bit for bit as it did.
    if let Some(effect) = &desc.effect {
        let seed = world.resource::<SceneEnvironment>().map_or(1, |e| e.0.seed);
        let seed = (u64::from(seed) << 32) | u64::from(entity.index());
        crate::effects::attach_effect(world, entity, asset_root, effect, seed);
    }
    if let Some(animation) = &desc.property_animation {
        let path = asset_root.join(&animation.clip);
        match ackee_scene::format::PropertyClip::load(&path) {
            Ok(clip) => {
                let mut animator = crate::property_animation::PropertyAnimator::new(clip, &path);
                animator.playing = animation.playing;
                animator.speed = animation.speed;
                let _ = world.insert(entity, animator);
            }
            Err(error) => ackee_core::log::error!(%error, "property clip not loaded"),
        }
    }
    if let Some(trail) = &desc.trail {
        let texture = trail
            .texture
            .as_ref()
            .and_then(|file| load_texture(world, &asset_root.join(file)));
        let _ = world.insert(
            entity,
            ackee_render::TrailRenderer::new(trail.clone(), texture),
        );
    }
    // An added scene's references are to its own entities, in its namespace (Phase 43a).
    let namespace = world
        .resource::<ackee_scene::ids::SpawningNamespace>()
        .map_or(0, |s| s.namespace);
    if !desc.components.is_empty() && world.resource::<ScriptHost>().is_some() {
        let mut pending = Vec::new();
        world.resource_scope::<ScriptHost, _>(|world, host| {
            for component in &desc.components {
                let result = host.resolve_type(&component.type_name).and_then(|name| {
                    host.add_script(world, entity, &name)?;
                    let types = host.property_types(&name);
                    for (property, literal) in &component.properties {
                        let Some((_, ty)) = types.iter().find(|(n, _)| n == property) else {
                            ackee_core::log::warn!(component = %name, property, "unknown property in scene");
                            continue;
                        };
                        let resolved = literal.to_value_resolving(ty, &|id| {
                            let id = ackee_scene::ids::namespaced(id, namespace);
                            ackee_scene::ids::entity_for_id(world, id).map(Entity::to_bits)
                        });
                        match resolved {
                            Some(value) => host.set_property(world, entity, &name, property, value)?,
                            // The target may come later in the scene.
                            None if ty.contains_entities() && literal.to_value(&strip_entities(ty)).is_some() => {
                                pending.push(PendingEntityRef {
                                    entity,
                                    component: name.clone(),
                                    property: property.clone(),
                                    literal: literal.clone(),
                                    namespace,
                                });
                            }
                            None => ackee_core::log::warn!(component = %name, property, "property has the wrong type"),
                        }
                    }
                    Ok(())
                });
                if let Err(error) = result {
                    ackee_core::log::error!(%error, entity = ?desc.name, "cannot add component");
                }
            }
        });
        if !pending.is_empty() {
            if world.resource::<PendingEntityRefs>().is_none() {
                world.insert_resource(PendingEntityRefs::default());
            }
            world
                .resource_mut::<PendingEntityRefs>()
                .expect("inserted above")
                .0
                .extend(pending);
        }
    }
}

/// The character a scene entity is, parsed once per file and shared. `None` (logged) when the
/// file can't be read: an entity whose character is missing is better as an entity with
/// nothing on it than as a scene that refuses to load.
fn load_character(world: &mut World, desc: &CharacterDesc, asset_root: &Path) -> Option<Character> {
    if world.resource::<RenderAssetCache>().is_none() {
        world.insert_resource(RenderAssetCache::default());
    }
    let cache = world
        .resource_mut::<RenderAssetCache>()
        .expect("inserted above");
    let path = asset_root.join(&desc.asset);
    let asset = match cache.characters.get(&path) {
        Some(asset) => asset.clone(),
        None => match CharacterAsset::load(&path) {
            Ok(asset) => {
                let asset = std::sync::Arc::new(asset);
                cache.characters.insert(path.clone(), asset.clone());
                cache.watch(&path);
                asset
            }
            Err(error) => {
                ackee_core::log::error!(%error, "cannot load a character");
                return None;
            }
        },
    };
    Some(Character {
        model: asset.model.clone(),
        asset_root: asset_root.to_owned(),
        // The scene's outfit over the character file's own.
        variant: desc.variant.clone().or_else(|| asset.variant.clone()),
        asset,
    })
}

/// Puts a character entity into another `KHR_materials_variants` variant: the outfit changes,
/// nothing else does.
///
/// Every primitive whose material the variant names is given the material for the variant,
/// through the same sharing the spawn used -- two guards in the same outfit still draw with
/// one material. Slot 0 follows the variant only where the entity has no `material` of its
/// own, which is the rule the spawn goes by too.
///
/// Returns whether anything happened: false for an entity that is not a character and for a
/// variant the model has not got, true otherwise -- including in a world with no renderer,
/// where the entity records the variant it is wearing and there are no materials to rebuild.
///
/// Which outfit a character has on is simulation, not drawing, so a `--simulate` run answers
/// this call exactly as a windowed one does and both end with the same [`Character`]. The
/// model is read through the engine's own asset cache, which exists without a renderer, so the
/// name is checked against the model's real variants either way. Nothing gives a world a renderer
/// after it has started -- a headless run never has one and a windowed one has it before the
/// first scene loads -- so there is no "later shown" case to apply the materials at.
pub fn set_character_variant(world: &mut World, entity: Entity, name: &str) -> bool {
    let Some(character) = world.get::<Character>(entity).cloned() else {
        return false;
    };
    if character.variant.as_deref() == Some(name) {
        return true;
    }
    let asset_root = character.asset_root.clone();
    let model = asset_root.join(&character.model);
    if world.resource::<RenderAssetCache>().is_none() {
        world.insert_resource(RenderAssetCache::default());
    }
    // Taken out rather than borrowed: the materials below need the cache and the renderer at
    // once. It goes back before this function returns down any path -- a cache dropped would
    // cost every entity in the scene its shared meshes.
    let mut cache = world
        .remove_resource::<RenderAssetCache>()
        .expect("inserted above");
    let variant = load_model(&mut cache, &model).and_then(|data| data.variant_index(name));
    let Some(variant) = variant else {
        world.insert_resource(cache);
        return false;
    };
    if !ackee_render::is_headless(world) {
        wear_variant_materials(world, &mut cache, entity, &character, &model, variant);
    }
    world.insert_resource(cache);

    if let Some(character) = world.get_mut::<Character>(entity) {
        character.variant = Some(name.to_owned());
    }
    if let Some(scene) = world.get_mut::<SceneEntity>(entity)
        && let Some(desc) = &mut scene.source.character
    {
        desc.variant = Some(name.to_owned());
    }
    true
}

/// Rebuilds a character entity's materials for the variant it has just put on.
///
/// Only called where there is a renderer to build them with; the variant itself is recorded by
/// [`set_character_variant`] either way.
fn wear_variant_materials(
    world: &mut World,
    cache: &mut RenderAssetCache,
    entity: Entity,
    character: &Character,
    model: &Path,
    variant: usize,
) {
    let asset_root = character.asset_root.clone();
    let scene_material = world
        .get::<SceneEntity>(entity)
        .and_then(|scene| scene.source.material.clone());
    let renderer = world
        .resource_mut::<Renderer>()
        .expect("only called with a renderer");
    let Some(data) = load_model(cache, model) else {
        return;
    };
    let first = data.primitives[0].material;
    let slots: Vec<(ModelMaterial, Option<String>)> = data
        .primitives
        .iter()
        .map(|primitive| {
            let slot = primitive.material_for(Some(variant));
            let material_name = slot.and_then(|i| data.materials.get(i)?.name.clone());
            (ModelMaterial::of_slot(first, slot), material_name)
        })
        .collect();
    let mut materials: Vec<Handle<Material>> = Vec::with_capacity(slots.len());
    for (index, (slot, material_name)) in slots.iter().enumerate() {
        // Slot 0 keeps whatever the entity dressed it in; the rest take the character's
        // material file for their glTF material's name, if it names one.
        let scene = match index {
            0 => scene_material
                .clone()
                .or_else(|| first_character_material(cache, model, Some(character))),
            _ => material_name
                .as_deref()
                .and_then(|name| character.asset.materials.get(name).cloned())
                .map(|asset| SceneMaterial {
                    asset: Some(asset),
                    ..Default::default()
                }),
        };
        materials.push(shared_material(
            cache,
            renderer,
            &asset_root,
            scene.as_ref(),
            Some(model),
            *slot,
        ));
    }

    let mut previous = Vec::with_capacity(materials.len());
    if let Some(renderer) = world.get_mut::<SkinnedMeshRenderer>(entity) {
        previous.push(std::mem::replace(&mut renderer.material, materials[0]));
    } else if let Some(renderer) = world.get_mut::<MeshRenderer>(entity) {
        previous.push(std::mem::replace(&mut renderer.material, materials[0]));
    }
    if let Some(parts) = world.get_mut::<MeshParts>(entity) {
        for (part, &material) in parts.parts.iter_mut().zip(materials.iter().skip(1)) {
            previous.push(std::mem::replace(&mut part.material, material));
        }
    }
    // Acquired above, released here, and released against the cache this function was handed:
    // the cache is out of the world for the whole call, so `release_material` would find none,
    // count nothing and free every previous handle -- including the body's, the head's, the
    // eyes' and the teeth's, which the variant did not change and which `shared_material` gave
    // straight back. A slot whose material is no longer in the renderer is dropped from the
    // frame, so that freed the whole figure the moment the outfit changed.
    //
    // A handle she is still wearing is counted down and never freed: the unchanged slots took
    // the same handle again above, so their count is back where it started and the renderer
    // must not be told about it at all.
    for material in previous {
        let renderer = match materials.contains(&material) {
            true => None,
            false => world.resource_mut::<Renderer>(),
        };
        release_shared_material(Some(cache), renderer, material);
    }
}

/// Physics materials and collision geometry loaded for colliders, shared by the entities
/// that use them. Unlike [`RenderAssetCache`], it exists without a renderer (headless
/// simulation).
#[derive(Debug, Default)]
struct PhysicsAssetCache {
    materials: HashMap<PathBuf, PhysicsMaterialDesc>,
    /// By file, and whether it is the convex hull rather than the triangles.
    geometry: HashMap<(PathBuf, bool), std::sync::Arc<MeshGeometry>>,
}

/// A physics material file, loaded once. `None` (logged) when it can't be read.
fn physics_material(world: &mut World, path: &Path) -> Option<PhysicsMaterialDesc> {
    if world.resource::<PhysicsAssetCache>().is_none() {
        world.insert_resource(PhysicsAssetCache::default());
    }
    let cache = world
        .resource_mut::<PhysicsAssetCache>()
        .expect("inserted above");
    if let Some(material) = cache.materials.get(path) {
        return Some(*material);
    }
    match PhysicsMaterialDesc::load(path) {
        Ok(material) => {
            cache.materials.insert(path.to_owned(), material);
            Some(material)
        }
        Err(error) => {
            ackee_core::log::error!(%error, "cannot load a physics material");
            None
        }
    }
}

/// A collider's geometry from a glTF file's first primitive: its triangles, or the corners of
/// its convex hull (from the hull cooked next to the model when there is one). Loaded once per
/// file; `None` (logged) when the file can't be read or has no hull.
fn collision_geometry(
    world: &mut World,
    path: &Path,
    hull: bool,
) -> Option<std::sync::Arc<MeshGeometry>> {
    if world.resource::<PhysicsAssetCache>().is_none() {
        world.insert_resource(PhysicsAssetCache::default());
    }
    let cache = world
        .resource_mut::<PhysicsAssetCache>()
        .expect("inserted above");
    let key = (path.to_owned(), hull);
    if let Some(geometry) = cache.geometry.get(&key) {
        return Some(geometry.clone());
    }
    let cooked = hull
        .then(|| ackee_vfs::read_packed(ackee_asset::cooked::hull_name(path)))
        .flatten();
    let geometry = match cooked {
        Some(bytes) => bytes
            .map_err(|e| e.to_string())
            .and_then(|bytes| ackee_asset::cooked::decode_hull(&bytes))
            .map(|points| MeshGeometry {
                vertices: points.into_iter().map(Vec3::from).collect(),
                indices: Vec::new(),
            }),
        // The triangles only: a collider has no use for the model's image files.
        None => ackee_asset::load_gltf_deferred(path)
            .map_err(|e| e.to_string())
            .and_then(|(model, _)| collision_mesh(&model, hull)),
    };
    match geometry {
        Ok(geometry) => {
            let geometry = std::sync::Arc::new(geometry);
            cache.geometry.insert(key, geometry.clone());
            Some(geometry)
        }
        Err(error) => {
            ackee_core::log::error!(%error, path = %path.display(), "cannot build a collider's geometry");
            None
        }
    }
}

/// The triangles of a model's first primitive, or the corners of their convex hull.
pub fn collision_mesh(model: &ModelData, hull: bool) -> Result<MeshGeometry, String> {
    let mesh = &model
        .primitives
        .first()
        .ok_or("the model has no meshes")?
        .mesh;
    let vertices: Vec<Vec3> = mesh.positions.iter().map(|&p| Vec3::from(p)).collect();
    if hull {
        let corners = ackee_physics::convex_hull(&vertices);
        if corners.is_empty() {
            return Err("the mesh is flat, so it has no convex hull".into());
        }
        return Ok(MeshGeometry {
            vertices: corners,
            indices: Vec::new(),
        });
    }
    let indices = if mesh.indices.is_empty() {
        (0..vertices.len() as u32 / 3)
            .map(|t| [t * 3, t * 3 + 1, t * 3 + 2])
            .collect()
    } else {
        mesh.indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|&[a, b, c]| [a, b, c])
            .collect()
    };
    Ok(MeshGeometry { vertices, indices })
}

type SharedAnimation = (
    std::sync::Arc<ackee_asset::animation::Skeleton>,
    std::sync::Arc<Vec<ackee_asset::animation::AnimationClip>>,
);

/// Uploaded model images by a fingerprint of what they hold and their colour space: each upload
/// with the file and image index it was first read from.
type ContentTextures = HashMap<(u64, ColorSpace), Vec<((PathBuf, usize), Handle<GpuTexture>)>>;

/// Uploaded meshes and textures, shared by entities that use the same asset.
#[derive(Debug, Default)]
struct RenderAssetCache {
    meshes: HashMap<String, Handle<GpuMesh>>,
    /// Image files used by sprites and the UI (one level).
    textures: HashMap<PathBuf, Handle<GpuTexture>>,
    /// Normal maps of sprites and tile sets (Phase 58c): linear, one level.
    normal_maps: HashMap<PathBuf, Handle<GpuTexture>>,
    /// Terrains' ground maps ([`ground_map`]): linear, one level, whole.
    ground_maps: HashMap<PathBuf, Handle<GpuTexture>>,
    /// Image files used by materials (mipmapped), by color space.
    material_textures: HashMap<(PathBuf, ColorSpace), Handle<GpuTexture>>,
    /// Images embedded in glTF files that materials use: file, image index, color space.
    model_textures: HashMap<(PathBuf, usize, ColorSpace), Handle<GpuTexture>>,
    /// The same textures by what they hold: a fingerprint of the image and its colour space,
    /// and the uploads with that fingerprint by the file and image they were first read from.
    /// Two models carrying the same picture -- a kit's shared atlas exported into every piece,
    /// a level of detail beside its model -- share one GPU texture rather than one each.
    content_textures: ContentTextures,
    /// The layouts of the UDIM sets loaded as material textures (Phase 75d), by pattern path:
    /// what a material that uses one takes its texture transform from.
    udim_layouts: HashMap<PathBuf, ackee_asset::udim::UdimLayout>,
    /// The project's `[texture_groups]` (Phase 75c): what each group's material textures are
    /// loaded under in each preset ([`configure_texture_groups`]).
    texture_groups: std::sync::Arc<ackee_project::texture_groups::TextureGroupsSection>,
    /// The renderer's `texture_quality` and `mesh_quality` when what is cached here was
    /// loaded ([`ackee_render::Scalability`], ADR 0071). A scene loaded under others has what
    /// they decide evicted first ([`refit_render_cache`]).
    loaded_quality: Option<(u32, u32, bool)>,
    /// GPU materials shared by the entities that use them, by [`material_key`].
    materials: HashMap<String, SharedMaterial>,
    /// Loaded `*.material.ron` files.
    material_files: HashMap<PathBuf, SceneMaterial>,
    /// Models' `*.model.ron` settings, asked for by every spawn of a model with levels of
    /// detail, each kept until its file changes.
    model_settings: ackee_scene::format::ParsedFiles<ackee_scene::format::ModelSettings>,
    /// Meshes loaded from glTF files: the first primitive, which is the one a level of
    /// detail and a foliage layer mean by "the model".
    model_meshes: HashMap<PathBuf, Handle<GpuMesh>>,
    /// Every primitive of a glTF file, in the model's order, for the files that were spawned
    /// whole. What `MeshParts` draw, and what hot reload has to replace: a character whose
    /// clothes changed on disk should not come back with the old trousers.
    primitive_meshes: HashMap<PathBuf, Vec<Handle<GpuMesh>>>,
    /// Parsed `*.character.ron` files, shared by the entities that are that character.
    characters: HashMap<PathBuf, std::sync::Arc<CharacterAsset>>,
    /// Grooms of strand hair, uploaded once per file: a crowd of one character wears one
    /// groom between them. Reference counted like the materials beside them, because a groom
    /// is the only render asset an entity holds that nothing else would ever free.
    grooms: HashMap<PathBuf, SharedGroom>,
    /// Cluster DAGs loaded from `*.ackgeo` files, by the model they belong to.
    virtual_meshes: HashMap<PathBuf, Handle<ackee_render::VirtualMesh>>,
    /// Opacity micromaps by model (Phase 28h): the cooked side-car's, or baked at load where
    /// there is none or it is stale; `None` where the model has no masked primitive.
    micromaps: HashMap<PathBuf, Option<std::sync::Arc<ackee_geometry::micromap::MicromapFile>>>,
    /// Meshes whose micromap has been attached, or which were found to need none.
    micromapped: std::collections::HashSet<Handle<GpuMesh>>,
    /// Imported models, their images left in their files where the file keeps them apart
    /// ([`ackee_asset::load_gltf_deferred`]): the triangles, materials and skeletons stay, the
    /// texels are read as material textures ([`model_texture`]).
    models: HashMap<PathBuf, ModelData>,
    /// For each model in `models`, the file of each image its import left unread (ADR 0161).
    /// Such an image is a material texture of its own file -- read once, under its texture
    /// group, however many models and levels of detail name it, and not kept once the GPU has
    /// it -- and the model's own image at that index is an empty placeholder.
    image_files: HashMap<PathBuf, Vec<Option<PathBuf>>>,
    /// The frame each model in `models` was last asked for ([`trim_model_cache`]), and the
    /// frames counted so far. A model a preload decoded is [`u64::MAX`] until a spawn asks.
    model_used: HashMap<PathBuf, u64>,
    model_frame: u64,
    /// Material textures a preload decoded (Phase 32b) and no material has uploaded yet, by
    /// file, the colour space their slot reads them in and whether they were decoded for the
    /// Downlevel tier. Taken by the first material that wants one; dropped with the preload.
    preloaded_textures:
        HashMap<(PathBuf, ColorSpace, bool), crate::texture_settings::LoadedTexture>,
    /// Sprite, particle and UI images a preload decoded and nothing has uploaded yet.
    preloaded_images: HashMap<PathBuf, ackee_asset::ImageData>,
    /// Skeletons and clips of skinned glTF models, shared by their animators.
    skinned: HashMap<PathBuf, SharedAnimation>,
    /// Compiled `*.animgraph.ron` files, shared by the entities that play them. Compiling is
    /// the expensive half of loading a graph and it depends on nothing but the file, so a
    /// crowd of a hundred of one character compiles once.
    animation_graphs: HashMap<PathBuf, std::sync::Arc<ackee_graph::Program>>,
    /// Loaded `*.facecap.ron` performances, shared by the faces playing them.
    face_performances: HashMap<PathBuf, std::sync::Arc<ackee_anim::face::FacePerformance>>,
    /// Modification times of loaded files, for hot reload.
    watched: HashMap<PathBuf, Option<SystemTime>>,
    /// Compiled material graphs and the ones registered with the renderer (Phase 74).
    material_graphs: crate::material_graphs::GraphCache,
}

/// A registered material graph's parameters, in block order (Phase 74c): what names the
/// blocks of the materials drawn with it. `None` before the graph is registered.
pub(crate) fn graph_layout(
    world: &World,
    id: ackee_render::GraphId,
) -> Option<Vec<ackee_material::program::Parameter>> {
    world
        .resource::<RenderAssetCache>()?
        .material_graphs
        .layout(id)
        .map(<[_]>::to_vec)
}

/// Textures and meshes by the file each was read from.
pub type RenderAssets = (
    Vec<(String, Handle<GpuTexture>)>,
    Vec<(String, Handle<GpuMesh>)>,
);

/// What the render asset cache holds on the CPU, in bytes (ADR 0161): what the memory report's
/// `cache` says.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RenderCacheMemory {
    /// Imported models kept for the next spawn of each: how many, the bytes of their meshes
    /// and the bytes of the images they hold. An image a model names in a file of its own is
    /// read as a material texture and not kept, so for loose glTFs that keep their images
    /// apart the last is 0.
    pub models: u64,
    pub model_mesh_bytes: u64,
    pub model_image_bytes: u64,
    /// Textures and images a preload decoded that no material or sprite has uploaded yet.
    pub preloaded_bytes: u64,
}

/// What the world's render asset cache holds on the CPU now ([`RenderCacheMemory`]).
pub fn render_cache_memory(world: &World) -> RenderCacheMemory {
    let Some(cache) = world.resource::<RenderAssetCache>() else {
        return RenderCacheMemory::default();
    };
    RenderCacheMemory {
        models: cache.models.len() as u64,
        model_mesh_bytes: cache.models.values().map(ModelData::mesh_bytes).sum(),
        model_image_bytes: cache.models.values().map(ModelData::image_bytes).sum(),
        preloaded_bytes: cache
            .preloaded_textures
            .values()
            .map(|texture| texture.data.heap_bytes())
            .sum::<u64>()
            + cache
                .preloaded_images
                .values()
                .map(|image| image.rgba8.len() as u64)
                .sum::<u64>(),
    }
}

/// The textures and meshes the world's scenes uploaded, each once, by the file it was read
/// from (`file#index` for one of a model's images or primitives): what the memory profiler's
/// tables by asset are made of (Phase 47b). Empty before anything was drawn.
pub fn render_assets(world: &World) -> RenderAssets {
    let Some(cache) = world.resource::<RenderAssetCache>() else {
        return (Vec::new(), Vec::new());
    };
    let name = |path: &Path| path.to_string_lossy().replace('\\', "/");
    let mut textures: Vec<(String, Handle<GpuTexture>)> = Vec::new();
    textures.extend(cache.textures.iter().map(|(p, h)| (name(p), *h)));
    textures.extend(
        cache
            .material_textures
            .iter()
            .map(|((p, _), h)| (name(p), *h)),
    );
    textures.extend(
        cache
            .model_textures
            .iter()
            .map(|((p, index, _), h)| (format!("{}#{index}", name(p)), *h)),
    );
    let mut meshes: Vec<(String, Handle<GpuMesh>)> = Vec::new();
    meshes.extend(cache.model_meshes.iter().map(|(p, h)| (name(p), *h)));
    for (path, parts) in &cache.primitive_meshes {
        meshes.extend(
            parts
                .iter()
                .enumerate()
                .map(|(index, h)| (format!("{}#{index}", name(path)), *h)),
        );
    }
    meshes.extend(cache.meshes.iter().map(|(key, h)| (key.clone(), *h)));
    // One row per upload, under the first name in order.
    textures.sort_by(|a, b| a.0.cmp(&b.0));
    meshes.sort_by(|a, b| a.0.cmp(&b.0));
    let mut seen = std::collections::HashSet::new();
    textures.retain(|(_, h)| seen.insert(*h));
    let mut seen = std::collections::HashSet::new();
    meshes.retain(|(_, h)| seen.insert(*h));
    (textures, meshes)
}

/// A GPU material and what it was built from, so it can be rebuilt when its file changes.
#[derive(Debug)]
struct SharedMaterial {
    handle: Handle<Material>,
    /// Entities drawing with it; the material is freed when the last one despawns.
    users: usize,
    /// The material file, if the parameters came from one.
    file: Option<PathBuf>,
    /// The glTF file the mesh came from (its maps and, without scene parameters, its
    /// material).
    model: Option<PathBuf>,
    /// Which of that model's materials it was built from.
    slot: ModelMaterial,
    asset_root: PathBuf,
}

/// An uploaded groom and the rest guides both simulations start from.
///
/// The guides are kept beside the handle rather than asked of the renderer, so a headless
/// world -- which has no renderer and still simulates -- reads the same points a windowed one
/// uploaded. `handle` is `None` on such a world.
#[derive(Debug)]
struct SharedGroom {
    handle: Option<Handle<ackee_render::GpuGroom>>,
    guides: std::sync::Arc<[Vec3]>,
    /// Entities wearing it; the groom's buffers are given back with the last one.
    users: usize,
}

/// What a wearer is handed for its groom: the uploaded buffers, where there are any, and the
/// rest guides both simulations start from.
pub(crate) type SharedGroomAsset = (
    Option<Handle<ackee_render::GpuGroom>>,
    std::sync::Arc<[Vec3]>,
);

/// An uploaded groom from the cache, counting the caller as a user of it.
pub(crate) fn cached_groom(world: &mut World, path: &Path) -> Option<SharedGroomAsset> {
    let shared = world
        .resource_mut::<RenderAssetCache>()?
        .grooms
        .get_mut(path)?;
    shared.users += 1;
    Some((shared.handle, shared.guides.clone()))
}

/// Keeps an uploaded groom for the next entity that wears it.
pub(crate) fn cache_groom(
    world: &mut World,
    path: &Path,
    handle: Option<Handle<ackee_render::GpuGroom>>,
    guides: std::sync::Arc<[Vec3]>,
) {
    if world.resource::<RenderAssetCache>().is_none() {
        world.insert_resource(RenderAssetCache::default());
    }
    if let Some(cache) = world.resource_mut::<RenderAssetCache>() {
        cache.watch(path);
        cache.grooms.insert(
            path.to_owned(),
            SharedGroom {
                handle,
                guides,
                users: 1,
            },
        );
    }
}

/// Drops an entity's use of a groom, giving its buffers back with the last user.
fn release_groom(world: &mut World, path: &Path) {
    let mut free = None;
    if let Some(cache) = world.resource_mut::<RenderAssetCache>()
        && let Some(shared) = cache.grooms.get_mut(path)
    {
        shared.users = shared.users.saturating_sub(1);
        if shared.users == 0 {
            free = Some(shared.handle);
            cache.grooms.remove(path);
        }
    }
    if let (Some(Some(handle)), Some(renderer)) = (free, world.resource_mut::<Renderer>()) {
        renderer.destroy_groom(handle);
    }
}

/// A compiled animation graph from the cache, if it has been compiled.
pub(crate) fn cached_animation_graph(
    world: &mut World,
    path: &Path,
) -> Option<std::sync::Arc<ackee_graph::Program>> {
    world
        .resource::<RenderAssetCache>()?
        .animation_graphs
        .get(path)
        .cloned()
}

/// Keeps a compiled animation graph for the next entity that plays it.
pub(crate) fn cache_animation_graph(
    world: &mut World,
    path: &Path,
    program: std::sync::Arc<ackee_graph::Program>,
) {
    if world.resource::<RenderAssetCache>().is_none() {
        world.insert_resource(RenderAssetCache::default());
    }
    if let Some(cache) = world.resource_mut::<RenderAssetCache>() {
        cache.animation_graphs.insert(path.to_owned(), program);
    }
}

/// A loaded facial performance from the cache, if it has been loaded.
pub(crate) fn cached_face_performance(
    world: &mut World,
    path: &Path,
) -> Option<std::sync::Arc<ackee_anim::face::FacePerformance>> {
    world
        .resource::<RenderAssetCache>()?
        .face_performances
        .get(path)
        .cloned()
}

/// Keeps a loaded facial performance for the next face that plays it.
pub(crate) fn cache_face_performance(
    world: &mut World,
    path: &Path,
    performance: std::sync::Arc<ackee_anim::face::FacePerformance>,
) {
    if world.resource::<RenderAssetCache>().is_none() {
        world.insert_resource(RenderAssetCache::default());
    }
    if let Some(cache) = world.resource_mut::<RenderAssetCache>() {
        cache.face_performances.insert(path.to_owned(), performance);
    }
}

impl RenderAssetCache {
    fn watch(&mut self, path: &Path) {
        self.watched
            .entry(path.to_owned())
            .or_insert_with(|| modified(path));
    }
}

fn modified(path: &Path) -> Option<SystemTime> {
    ackee_vfs::modified(path)
}

/// State of the asset watchers (see [`reload_changed_scene`] and
/// [`reload_changed_render_assets`]).
#[derive(Debug, Default)]
struct AssetWatch {
    next_scene_check: f32,
    next_asset_check: f32,
    scene_modified: Option<SystemTime>,
    /// Whether the renderer was pointed at the development shader directory.
    shaders_watched: bool,
    /// The changed files a sweep on a thread of its own will hand back, while one runs.
    sweep: Option<std::sync::Mutex<std::sync::mpsc::Receiver<Vec<PathBuf>>>>,
}

/// Up to this many watched files are looked at in the frame the check falls in; more are
/// looked at on a thread of their own, and reloaded in the frame after it has finished. A big
/// level watches thousands of files, and asking the file system about all of them took the
/// frame 70 to 90 ms every half second on Windows (the Veilwood).
const SWEEP_IN_FRAME: usize = 64;

fn asset_watch(world: &mut World) -> (&mut AssetWatch, f32) {
    // Real time: a paused game still picks up an edited file.
    let now = world
        .resource::<Time>()
        .map_or(0.0, Time::real_elapsed_secs);
    if world.resource::<AssetWatch>().is_none() {
        let scene_modified = world
            .resource::<GameAssets>()
            .and_then(|a| modified(&a.scene));
        world.insert_resource(AssetWatch {
            scene_modified,
            ..Default::default()
        });
    }
    (
        world.resource_mut::<AssetWatch>().expect("inserted above"),
        now,
    )
}

/// Points the renderer at the development shader directory the first time, then rebuilds
/// pipelines when a file there changes. Errors are logged and the previous shaders stay.
fn reload_changed_shaders(world: &mut World) {
    let first = world
        .resource_mut::<AssetWatch>()
        .is_some_and(|watch| !std::mem::replace(&mut watch.shaders_watched, true));
    let Some(renderer) = world.resource_mut::<Renderer>() else {
        return;
    };
    if first {
        if let Some(dir) = ShaderSources::development_dir()
            && matches!(renderer.shader_sources(), ShaderSources::Builtin)
        {
            match renderer.set_shader_sources(ShaderSources::Directory(dir.clone())) {
                Ok(()) => ackee_core::log::info!(dir = %dir.display(), "watching shaders"),
                Err(error) => ackee_core::log::error!(%error, "cannot load shaders from disk"),
            }
        }
        return;
    }
    renderer.poll_shader_changes();
}

/// Reloads the level (a fresh start) when the startup scene file changes on disk.
/// Checks twice per second; returns whether the scene was reloaded.
pub fn reload_changed_scene(world: &mut World) -> bool {
    let (watch, now) = asset_watch(world);
    if now < watch.next_scene_check {
        return false;
    }
    watch.next_scene_check = now + 0.5;
    let Some(assets) = world.resource::<GameAssets>().cloned() else {
        return false;
    };
    let current = modified(&assets.scene);
    let watch = world.resource_mut::<AssetWatch>().expect("exists");
    if current.is_none() || current == watch.scene_modified {
        return false;
    }
    watch.scene_modified = current;
    clear_scene(world);
    match load_scene_file(world, &assets.scene) {
        Ok(_) => ackee_core::log::info!(scene = %assets.scene.display(), "hot reloaded scene"),
        Err(error) => ackee_core::log::error!(%error, "scene reload failed"),
    }
    free_unused_render_assets(world);
    true
}

/// Reloads textures and glTF models used by spawned entities when their files change on
/// disk, and (in development) shaders from the engine's shader directory. Checks twice per
/// second.
pub fn reload_changed_render_assets(world: &mut World) {
    let (watch, now) = asset_watch(world);
    // A sweep on its own thread hands back what changed once it is done.
    let finished = match &watch.sweep {
        Some(sweep) => match sweep.lock().map(|r| r.try_recv()) {
            Err(_) => Some(Vec::new()),
            Ok(Ok(changed)) => Some(changed),
            Ok(Err(std::sync::mpsc::TryRecvError::Empty)) => return,
            Ok(Err(std::sync::mpsc::TryRecvError::Disconnected)) => Some(Vec::new()),
        },
        None => None,
    };
    if finished.is_some() {
        watch.sweep = None;
    } else {
        if now < watch.next_asset_check {
            return;
        }
        watch.next_asset_check = now + 0.5;
        reload_changed_shaders(world);
    }

    let (Some(mut cache), true) = (
        world.remove_resource::<RenderAssetCache>(),
        !ackee_render::is_headless(world),
    ) else {
        return;
    };
    let changed: Vec<PathBuf> = match finished {
        Some(changed) => changed,
        None if cache.watched.len() > SWEEP_IN_FRAME => {
            let watched: Vec<(PathBuf, Option<SystemTime>)> = cache
                .watched
                .iter()
                .map(|(path, time)| (path.clone(), *time))
                .collect();
            let (send, receive) = std::sync::mpsc::channel();
            let spawned = std::thread::Builder::new()
                .name("ackee asset watch".into())
                .spawn(move || {
                    let changed = watched
                        .into_iter()
                        .filter(|(path, time)| {
                            let current = modified(path);
                            current.is_some() && current != *time
                        })
                        .map(|(path, _)| path)
                        .collect();
                    let _ = send.send(changed);
                });
            if spawned.is_ok()
                && let Some(watch) = world.resource_mut::<AssetWatch>()
            {
                watch.sweep = Some(std::sync::Mutex::new(receive));
            }
            world.insert_resource(cache);
            return;
        }
        None => cache
            .watched
            .iter()
            .filter(|(path, time)| {
                let current = modified(path);
                current.is_some() && current != **time
            })
            .map(|(path, _)| path.clone())
            .collect(),
    };
    let renderer = world.resource_mut::<Renderer>().expect("checked above");
    let downlevel = renderer.caps().tier == ackee_render::Tier::Downlevel;
    for path in changed {
        // A texture's settings file stands for the texture: the pixels it makes changed.
        let texture = TextureSettings::texture_for(&path).unwrap_or_else(|| path.clone());
        let sprites: Vec<Handle<GpuTexture>> =
            cache.textures.get(&texture).into_iter().copied().collect();
        let materials: Vec<(ColorSpace, Handle<GpuTexture>)> = cache
            .material_textures
            .iter()
            .filter(|((file, _), _)| *file == texture)
            .map(|((_, space), handle)| (*space, *handle))
            .collect();
        let reloaded = (|| -> Result<(), ackee_asset::AssetError> {
            if !sprites.is_empty() {
                let image = ackee_asset::load_image(&texture)?;
                for &handle in &sprites {
                    renderer.replace_texture(handle, &image);
                }
            }
            // A material texture is loaded again the way it was first loaded, settings and
            // all; the renderer rebuilds its mip chain from the first level.
            for (space, handle) in materials.iter().copied() {
                let loaded =
                    crate::texture_settings::load_material_texture(&texture, space, downlevel)?;
                renderer.replace_texture(handle, &loaded.data.image());
            }
            Ok(())
        })();
        match reloaded {
            Ok(()) if sprites.is_empty() && materials.is_empty() => {}
            Ok(()) => ackee_core::log::info!(path = %texture.display(), "hot reloaded texture"),
            Err(error) => {
                ackee_core::log::warn!(%error, "texture reload failed; will retry");
                continue;
            }
        }
        if cache.material_files.contains_key(&path) {
            match SceneMaterial::load(&path) {
                Ok(material) => {
                    cache.material_files.insert(path.clone(), material);
                    let users: Vec<String> = cache
                        .materials
                        .iter()
                        .filter(|(_, shared)| shared.file.as_ref() == Some(&path))
                        .map(|(key, _)| key.clone())
                        .collect();
                    for key in users {
                        let shared = &cache.materials[&key];
                        let (handle, model, slot, root) = (
                            shared.handle,
                            shared.model.clone(),
                            shared.slot,
                            shared.asset_root.clone(),
                        );
                        let scene = cache.material_files.get(&path).cloned();
                        let desc = build_material_desc(
                            &mut cache,
                            renderer,
                            &root,
                            scene.as_ref(),
                            model.as_deref(),
                            slot,
                        );
                        renderer.update_material(handle, desc);
                        // A wrinkle drive added or renamed in the file has to be resolved
                        // again: the material keeps indices, not names.
                        resolve_wrinkles(
                            &mut cache,
                            renderer,
                            handle,
                            scene.as_ref(),
                            model.as_deref(),
                        );
                    }
                    ackee_core::log::info!(path = %path.display(), "hot reloaded material");
                }
                Err(error) => {
                    ackee_core::log::warn!(%error, "material reload failed; will retry");
                    continue;
                }
            }
        }
        // A model the cache let go of ([`trim_model_cache`]) whose meshes are still drawn is
        // reloaded as one it kept.
        if cache.models.contains_key(&path)
            || cache.model_meshes.contains_key(&path)
            || cache.primitive_meshes.contains_key(&path)
        {
            match ackee_asset::load_gltf_deferred(&path) {
                Ok((model, files)) if !model.primitives.is_empty() => {
                    // Every primitive that was uploaded, in the model's order. A file spawned
                    // as a whole model has the list; one uploaded as a level of detail or a
                    // foliage mesh has only its first primitive, which is all it ever drew.
                    let meshes = cache
                        .primitive_meshes
                        .get(&path)
                        .cloned()
                        .or_else(|| cache.model_meshes.get(&path).map(|&mesh| vec![mesh]))
                        .unwrap_or_default();
                    for (primitive, &mesh) in model.primitives.iter().zip(&meshes) {
                        renderer.replace_mesh(mesh, &primitive.mesh);
                    }
                    for ((_, image, _), &texture) in cache
                        .model_textures
                        .iter()
                        .filter(|((file, ..), _)| *file == path)
                    {
                        // A texture another model shares (the same picture in two files) is
                        // left as it is: writing this file's new picture into it would change
                        // the other model too. This file's models pick it up at the next load.
                        let shared = cache
                            .model_textures
                            .iter()
                            .any(|((file, ..), &other)| other == texture && *file != path);
                        if shared {
                            ackee_core::log::info!(
                                path = %path.display(),
                                "a texture this model shares with another is not reloaded in place",
                            );
                            continue;
                        }
                        if let Some(image) = model.images.get(*image)
                            && !ackee_asset::is_deferred_image(image)
                        {
                            renderer.replace_texture(texture, &image.image());
                        }
                    }
                    // The meshes' micromaps went with their old data; they are baked again
                    // from the new model and attached anew.
                    cache.micromaps.remove(&path);
                    let reloaded: Vec<Handle<GpuMesh>> = cache
                        .model_meshes
                        .get(&path)
                        .into_iter()
                        .copied()
                        .chain(
                            cache
                                .primitive_meshes
                                .get(&path)
                                .into_iter()
                                .flatten()
                                .copied(),
                        )
                        .collect();
                    cache.micromapped.retain(|mesh| !reloaded.contains(mesh));
                    // An image in a file of its own is reloaded with that file, as a material
                    // texture; a placeholder here has nothing to write.
                    match files.iter().any(Option::is_some) {
                        true => cache.image_files.insert(path.clone(), files),
                        false => cache.image_files.remove(&path),
                    };
                    cache.models.insert(path.clone(), model);
                    ackee_core::log::info!(path = %path.display(), "hot reloaded model");
                }
                _ => {
                    ackee_core::log::warn!(path = %path.display(), "model reload failed; will retry");
                    continue;
                }
            }
        }
        cache.watched.insert(path.clone(), modified(&path));
    }
    world.insert_resource(cache);
}

/// Attaches their opacity micromaps to the masked meshes loaded so far (Phase 28h), where the
/// renderer traces with them ([`ackee_render::RenderCaps::opacity_micromaps`]).
///
/// A model's meshes are uploaded by whichever path spawned it first — a whole model, a level of
/// detail, a foliage layer — and its base colour maps when its material is made, so rather than
/// in each of those this looks over what the cache holds once a frame, and does the work once a
/// mesh: a mesh is done when its micromap is attached or found to need none.
pub fn attach_opacity_micromaps(world: &mut World) {
    let traces = world
        .resource::<Renderer>()
        .is_some_and(|renderer| renderer.caps().opacity_micromaps);
    if !traces || world.resource::<RenderAssetCache>().is_none() {
        return;
    }
    let mut cache = world
        .remove_resource::<RenderAssetCache>()
        .expect("checked above");
    let root = world
        .resource::<GameAssets>()
        .map(|assets| assets.root.clone())
        .unwrap_or_default();
    if let Some(renderer) = world.resource_mut::<Renderer>() {
        attach_micromaps(&mut cache, renderer, &root);
    }
    world.insert_resource(cache);
}

fn attach_micromaps(cache: &mut RenderAssetCache, renderer: &mut Renderer, asset_root: &Path) {
    let mut waiting: Vec<(PathBuf, usize, Handle<GpuMesh>)> = cache
        .model_meshes
        .iter()
        .map(|(path, &mesh)| (path.clone(), 0, mesh))
        .collect();
    for (path, parts) in &cache.primitive_meshes {
        for (index, &mesh) in parts.iter().enumerate() {
            waiting.push((path.clone(), index, mesh));
        }
    }
    waiting.retain(|(_, _, mesh)| !cache.micromapped.contains(mesh));
    // In a fixed order, so the bakes at load happen in the same order on every run.
    waiting.sort_by(|a, b| (&a.0, a.1).cmp(&(&b.0, b.1)));
    waiting.dedup_by_key(|(_, _, mesh)| *mesh);
    for (path, index, mesh) in waiting {
        let Some(file) = model_micromaps(cache, &path) else {
            cache.micromapped.insert(mesh);
            continue;
        };
        let Some(primitive) = file.primitive(index as u32) else {
            cache.micromapped.insert(mesh);
            continue;
        };
        let Some(model) = cache.models.get(&path) else {
            cache.micromapped.insert(mesh);
            continue;
        };
        let reference = model.primitives[index]
            .material
            .and_then(|material| model.materials.get(material))
            .and_then(|material| material.base_color_texture);
        let data = model.primitives[index].mesh.clone();
        // The base colour map as the material uploaded it: the same handle, or a material that
        // was given another map traces without the micromap (the renderer checks).
        let texture = match reference {
            Some(reference) => {
                match model_texture(
                    cache,
                    renderer,
                    asset_root,
                    &path,
                    reference,
                    ColorSpace::Srgb,
                ) {
                    Some(texture) => Some(texture.texture),
                    None => {
                        cache.micromapped.insert(mesh);
                        continue;
                    }
                }
            }
            None => None,
        };
        renderer.set_opacity_micromap(
            mesh,
            &data,
            Some(ackee_render::OpacityMicromapBinding {
                micromap: std::sync::Arc::new(primitive.micromap.clone()),
                texture,
                key: primitive.material,
            }),
        );
        cache.micromapped.insert(mesh);
    }
}

/// A model's micromaps: the side-car beside it (`ackee cook` writes one into the pack) where it
/// was baked from the model as it is, else baked here, once. `None` where the model has no
/// masked primitive the ray scene could trace through one.
fn model_micromaps(
    cache: &mut RenderAssetCache,
    path: &Path,
) -> Option<std::sync::Arc<ackee_geometry::micromap::MicromapFile>> {
    if let Some(file) = cache.micromaps.get(path) {
        return file.clone();
    }
    let model = cache.models.get(path)?;
    let masked: Vec<usize> = (0..model.primitives.len())
        .filter(|&index| ackee_asset::micromap::is_masked_static(model, index))
        .collect();
    let file = if masked.is_empty() {
        None
    } else {
        // The bake and its keys read the base colour's alpha, so the images the import left
        // in their files are read in for it.
        let model = model_with_images(cache, path)?;
        let model = &*model;
        let side_car = ackee_geometry::micromap::micromap_name(&path.to_string_lossy());
        let cooked = ackee_vfs::read(&side_car)
            .ok()
            .and_then(|bytes| ackee_geometry::micromap::decode(&bytes).ok())
            .filter(|file| {
                masked
                    .iter()
                    .all(|&index| ackee_asset::micromap::still_valid(file, model, index))
            });
        match cooked {
            Some(file) => Some(file),
            None => {
                // Cooked, or baked here. `ackee cook` is where a micromap is meant to be baked,
                // but a loose run and the editor have no pack, and a foliage scene that traces
                // differently loose and packaged would not be the same scene.
                let started = std::time::Instant::now();
                let settings = ackee_geometry::micromap::BakeSettings::default();
                let file = ackee_asset::micromap::bake_model(model, &settings);
                if let Some(file) = &file {
                    ackee_core::log::info!(
                        model = %path.display(),
                        primitives = file.primitives.len(),
                        seconds = started.elapsed().as_secs_f32(),
                        "baked opacity micromaps at load; `ackee cook` bakes them once instead",
                    );
                }
                file
            }
        }
    };
    let file = file.map(std::sync::Arc::new);
    cache.micromaps.insert(path.to_owned(), file.clone());
    file
}

/// Loads (once) a model's cluster DAG and takes it into the renderer.
///
/// `None` where the device cannot drive itself, where the model was never cooked as virtual
/// geometry, or where the file will not decode — all of which are "draw it the ordinary way"
/// rather than errors, so a scene is never blank because of them.
///
/// A model of one material hands over none: every cluster then draws with the material its
/// entity names, which is the only material such a model has. A model of several hands over
/// its materials by the index its clusters carry (Phase 86a), and its entity's own material
/// stands for its first primitive's, as the vertex path draws the first primitive with the
/// entity's material and the others with the model's.
fn virtual_mesh(
    cache: &mut RenderAssetCache,
    renderer: &mut Renderer,
    asset_root: &Path,
    model: &Path,
) -> Option<Handle<ackee_render::VirtualMesh>> {
    if let Some(handle) = cache.virtual_meshes.get(model) {
        return Some(*handle);
    }
    let cooked = ackee_geometry::geometry_name(&model.to_string_lossy());
    // Cooked, or built here. `ackee cook` is where a DAG is *meant* to be built — it is
    // content, hashed and cached and reported — but a loose run and the editor have no pack,
    // and a model that is virtual in a package and a plain mesh in the editor is a scene that
    // looks different in the two places. Meshlets settled this the same way in Phase 17: cook
    // them, and build them at import when there is nothing cooked.
    let name = match ackee_vfs::is_file(std::path::Path::new(&cooked)) {
        true => cooked,
        false => build_virtual_geometry(cache, model)?,
    };
    let bytes = ackee_vfs::read(&name).ok()?;
    let header = match ackee_geometry::decode(&bytes) {
        Ok(header) => header,
        Err(error) => {
            ackee_core::log::warn!(%error, asset = %name, "cannot load virtual geometry");
            return None;
        }
    };
    // The proxy beside it, uploaded as an ordinary mesh: what a ray traces against, and what a
    // Downlevel GPU draws when there is no cluster path at all.
    let proxy = load_model(cache, model)
        .map(|model| model.primitives[0].mesh.clone())
        .map(|mesh| renderer.upload_mesh(&mesh));
    let slots = load_model(cache, model)
        .filter(|data| data.materials.len() > 1)
        .map(|data| {
            let first = data.primitives.first().and_then(|p| p.material);
            let count = data
                .materials
                .len()
                .min(ackee_render::MAX_VIRTUAL_MATERIALS);
            (first, count)
        });
    let (materials, entity_slot) = match slots {
        Some((first, count)) => {
            let materials = (0..count)
                .map(|slot| {
                    shared_material(
                        cache,
                        renderer,
                        asset_root,
                        None,
                        Some(model),
                        ModelMaterial::of_slot(first, Some(slot)),
                    )
                })
                .collect();
            (materials, Some(first.unwrap_or(0) as u32))
        }
        None => (Vec::new(), None),
    };
    let handle = renderer.upload_virtual_model(&name, &header, materials, entity_slot, proxy)?;
    cache.virtual_meshes.insert(model.to_owned(), handle);
    Some(handle)
}

/// A model's cluster DAG, by its path under the game's assets, for a foliage layer drawn as
/// virtual geometry (Phase 86d): what a `Virtual` mesh loads, through the same cache. `None`
/// where the device cannot draw one or the model has no static triangles.
pub(crate) fn virtual_model(
    world: &mut World,
    root: &Path,
    path: &str,
) -> Option<Handle<ackee_render::VirtualMesh>> {
    if world.resource::<RenderAssetCache>().is_none() {
        world.insert_resource(RenderAssetCache::default());
    }
    let mut cache = world.remove_resource::<RenderAssetCache>()?;
    let handle = world
        .resource_mut::<Renderer>()
        .and_then(|renderer| virtual_mesh(&mut cache, renderer, root, &root.join(path)));
    world.insert_resource(cache);
    handle
}

/// Builds a model's cluster DAG here and mounts it as a content pack of its own, for a model
/// that has not been cooked.
///
/// The pages go into a pack rather than onto disk because the streamer reads them through the
/// VFS by name, and a pack mounted at a path that does not exist is exactly a set of names it
/// can read. Nothing is written anywhere, and the build is deterministic, so a loose run and a
/// packaged run of the same model stream the same bytes and draw the same frame — which is what
/// `ackee parity` holds them to.
///
/// It costs what cooking costs: about a second for a couple of hundred thousand triangles,
/// once, the first time the model is spawned. That is the price of not cooking, and it is said
/// out loud in the log.
fn build_virtual_geometry(cache: &mut RenderAssetCache, model: &Path) -> Option<String> {
    let started = std::time::Instant::now();
    let dag = ackee_asset::virtual_geometry::build(load_model(cache, model)?)?;
    // The names inside the pack. The header's own name is what page names are derived from, so
    // it is the one the renderer is given and the streamer asks for.
    let header = ackee_geometry::geometry_name("model");
    let mut writer = ackee_vfs::PackWriter::new();
    writer
        .add(&header, ackee_geometry::encode(&dag), true)
        .ok()?;
    for (index, page) in dag.pages.iter().enumerate() {
        writer
            .add(
                &ackee_geometry::page_name(&header, index as u32),
                ackee_geometry::encode_page(page),
                true,
            )
            .ok()?;
    }
    // A root beside the model that no file has: `ackee_vfs` looks in its mounts first, so
    // nothing has to exist on disk for these names to read.
    let mut root = model.as_os_str().to_owned();
    root.push(".clusters");
    let root = std::path::PathBuf::from(root);
    ackee_vfs::mount(&root, ackee_vfs::Pack::from_bytes(writer.to_bytes()).ok()?);
    ackee_core::log::info!(
        model = %model.display(),
        clusters = dag.clusters.len(),
        levels = dag.levels,
        pages = dag.pages.len(),
        seconds = started.elapsed().as_secs_f32(),
        "built a cluster DAG at load; `ackee cook` builds it once instead",
    );
    Some(root.join(&header).to_string_lossy().into_owned())
}

fn mesh_desc_path(mesh: &MeshDesc) -> Option<&str> {
    mesh.model()
}

/// Loads (once) and uploads an image file. `None` without a renderer or if loading fails.
fn load_texture(world: &mut World, path: &Path) -> Option<Handle<GpuTexture>> {
    world.resource::<Renderer>()?;
    if world.resource::<RenderAssetCache>().is_none() {
        world.insert_resource(RenderAssetCache::default());
    }
    if let Some(handle) = world
        .resource::<RenderAssetCache>()
        .and_then(|cache| cache.textures.get(path))
    {
        return Some(*handle);
    }
    let preloaded = world
        .resource_mut::<RenderAssetCache>()
        .and_then(|cache| cache.preloaded_images.remove(path));
    let loaded = match preloaded {
        Some(image) => Ok(image),
        None => ackee_asset::load_image(path),
    };
    match loaded {
        Ok(image) => {
            let handle = world
                .resource_mut::<Renderer>()
                .expect("checked above")
                .upload_texture(&image);
            let cache = world
                .resource_mut::<RenderAssetCache>()
                .expect("inserted above");
            cache.watch(path);
            cache.textures.insert(path.to_owned(), handle);
            Some(handle)
        }
        Err(error) => {
            ackee_core::log::error!(%error, "cannot load texture");
            None
        }
    }
}

/// A sprite's or a tile set's normal map (Phase 58c): linear data, one level, uploaded once a
/// file. Headless worlds have none.
pub(crate) fn load_normal_map(world: &mut World, path: &Path) -> Option<Handle<GpuTexture>> {
    world.resource::<Renderer>()?;
    if world.resource::<RenderAssetCache>().is_none() {
        world.insert_resource(RenderAssetCache::default());
    }
    if let Some(handle) = world
        .resource::<RenderAssetCache>()
        .and_then(|cache| cache.normal_maps.get(path))
    {
        return Some(*handle);
    }
    match ackee_asset::load_image(path) {
        Ok(image) => {
            let handle = world
                .resource_mut::<Renderer>()
                .expect("checked above")
                .upload_texture_with(&image, ackee_render::TextureOptions::TABLE);
            if let Some(cache) = world.resource_mut::<RenderAssetCache>() {
                cache.normal_maps.insert(path.to_owned(), handle);
            }
            Some(handle)
        }
        Err(error) => {
            ackee_core::log::error!(%error, "cannot load normal map");
            None
        }
    }
}

/// Creates a terrain's GPU state with its layer textures; streaming uploads the tiles.
/// Headless worlds skip it.
fn attach_terrain_renderer(
    world: &mut World,
    entity: Entity,
    terrain: &ackee_terrain::Terrain,
    manifest: &ackee_terrain::TerrainManifest,
    asset_root: &Path,
) {
    if ackee_render::is_headless(world) {
        return;
    }
    // Layer textures are named relative to the asset directory; one that doesn't load is
    // drawn plain. Their settings files apply as the cook applies them, all but the Downlevel
    // size limit: a layer shares a texture array with the others, and one layer shrunk on its
    // own would no longer fit it.
    let spaces = [ColorSpace::Srgb, ColorSpace::Linear, ColorSpace::Linear];
    let loaded: Vec<[Option<ackee_asset::TextureData>; 3]> = manifest
        .layers
        .iter()
        .map(|layer| {
            let files = layer.texture_files();
            std::array::from_fn(|kind| {
                let path = asset_root.join(files[kind]?);
                crate::texture_settings::load_material_texture(&path, spaces[kind], false)
                    .map_err(|error| error.to_string())
                    // A layer is one slice of an array every layer shares, all of it resident:
                    // a streamed texture's levels are read now (Phase 28i).
                    .and_then(|texture| texture.data.resolved().map(|data| data.into_owned()))
                    .inspect_err(|error| {
                        ackee_core::log::warn!(%error, "cannot load a terrain layer texture");
                    })
                    .ok()
            })
        })
        .collect();
    let Some(renderer) = world.resource_mut::<Renderer>() else {
        return;
    };
    let layout = terrain.layout(manifest);
    let desc = TerrainDesc {
        tiles: layout.tiles,
        world_size: layout.world_size,
        height_scale: layout.height_scale,
        layers: manifest
            .layers
            .iter()
            .map(|layer| TerrainLayerLook {
                albedo: layer.albedo,
                roughness: layer.roughness,
                normal_scale: layer.normal_scale,
                size: layer.size,
                albedo_parameter: parameter_slot(renderer, layer.albedo_parameter.as_deref()),
                roughness_parameter: parameter_slot(renderer, layer.roughness_parameter.as_deref()),
            })
            .collect(),
        height_blend: manifest.height_blend,
        macro_variation: manifest.macro_variation,
        far_scale: manifest.far_scale,
        specular: manifest.specular,
        detail: ackee_render::scalability::TERRAIN_DETAIL,
        slots: terrain
            .tile_budget
            .clamp(1, ackee_render::terrain::MAX_TERRAIN_SLOTS),
    };
    let handle = renderer.create_terrain(&desc);
    if loaded.iter().flatten().any(Option::is_some) {
        let textures: Vec<TerrainLayerTextures> = loaded
            .iter()
            .map(|[albedo, normal, orm]| TerrainLayerTextures {
                albedo: albedo.as_ref(),
                normal: normal.as_ref(),
                orm: orm.as_ref(),
            })
            .collect();
        for misfit in renderer.set_terrain_textures(handle, &textures) {
            ackee_core::log::warn!(
                layer = %manifest.layers[misfit.layer].name,
                kind = misfit.kind.label(),
                size = ?misfit.size,
                expected = ?misfit.array_size,
                "a terrain layer texture isn't the size of the others of its kind; the layer draws without it"
            );
        }
    }
    if let Some(map) = ground_map(world, manifest, asset_root)
        && let Some(renderer) = world.resource_mut::<Renderer>()
    {
        renderer.set_terrain_ground_map(handle, Some(map));
    }
    let _ = world.insert(entity, TerrainRenderer { terrain: handle });
}

/// A terrain's ground map on the GPU, uploaded once a file and whole (it never streams: the
/// terrain and its foliage keep their own views of it). `None` without one, or where it does not
/// load.
pub(crate) fn ground_map(
    world: &mut World,
    manifest: &ackee_terrain::TerrainManifest,
    asset_root: &Path,
) -> Option<Handle<GpuTexture>> {
    let path = asset_root.join(manifest.ground_map.as_deref()?);
    world.resource::<Renderer>()?;
    if world.resource::<RenderAssetCache>().is_none() {
        world.insert_resource(RenderAssetCache::default());
    }
    if let Some(handle) = world
        .resource::<RenderAssetCache>()
        .and_then(|cache| cache.ground_maps.get(&path))
    {
        return Some(*handle);
    }
    let data = crate::texture_settings::load_material_texture(&path, ColorSpace::Linear, false)
        .map_err(|error| error.to_string())
        .and_then(|texture| texture.data.resolved().map(|data| data.into_owned()))
        .inspect_err(|error| ackee_core::log::warn!(%error, "cannot load a terrain's ground map"))
        .ok()?;
    let handle = world
        .resource_mut::<Renderer>()?
        .upload_texture_data(&data, ackee_render::TextureOptions::TABLE);
    if let Some(cache) = world.resource_mut::<RenderAssetCache>() {
        cache.ground_maps.insert(path, handle);
    }
    Some(handle)
}

/// The mesh and material a mesh particle is drawn as (Phase 41d), shared with every other
/// user of them. `None` headless, and where the mesh does not load (the emitter then draws
/// billboards, which is the error showing).
fn particle_mesh(
    world: &mut World,
    asset_root: &Path,
    desc: &ackee_scene::format::ParticleMeshDesc,
) -> Option<MeshRenderer> {
    if ackee_render::is_headless(world) {
        return None;
    }
    world.resource::<Renderer>()?;
    if world.resource::<RenderAssetCache>().is_none() {
        world.insert_resource(RenderAssetCache::default());
    }
    let mut cache = world
        .remove_resource::<RenderAssetCache>()
        .expect("inserted above");
    let renderer = world.resource_mut::<Renderer>().expect("checked above");
    let key = format!("{:?}", desc.mesh);
    let model_path = mesh_desc_path(&desc.mesh).map(|path| asset_root.join(path));
    let mesh = match cache.meshes.get(&key) {
        Some(handle) => Some(*handle),
        None => {
            let data = match &desc.mesh {
                MeshDesc::Cube => Some(MeshData::cube(1.0)),
                MeshDesc::Sphere => Some(MeshData::sphere(0.5, 32, 16)),
                MeshDesc::Plane { uv_repeat } => Some(MeshData::plane(1.0, *uv_repeat)),
                MeshDesc::Capsule {
                    radius,
                    half_height,
                } => Some(MeshData::capsule(*radius, *half_height, 24, 8)),
                MeshDesc::Gltf(_) | MeshDesc::Virtual(_) => model_path
                    .as_deref()
                    .and_then(|path| load_model(&mut cache, path))
                    .map(|m| m.primitives[0].mesh.clone()),
            };
            data.map(|data| {
                let handle = renderer.upload_mesh(&data);
                cache.meshes.insert(key, handle);
                if let Some(path) = model_path.as_deref() {
                    cache.model_meshes.insert(path.to_owned(), handle);
                }
                handle
            })
        }
    };
    let result = mesh.map(|mesh| MeshRenderer {
        mesh,
        material: shared_material(
            &mut cache,
            renderer,
            asset_root,
            desc.material.as_ref(),
            model_path.as_deref(),
            ModelMaterial::First,
        ),
    });
    if result.is_none() {
        ackee_core::log::error!(mesh = ?desc.mesh, "particle mesh not loaded; drawing billboards");
    }
    world.insert_resource(cache);
    result
}

/// A foliage level's mesh and material: a glTF file's first primitive and its material,
/// shared with other users of the file.
pub(crate) fn foliage_lod(
    world: &mut World,
    asset_root: &Path,
    mesh: &str,
) -> Option<(Handle<GpuMesh>, Handle<Material>)> {
    world.resource::<Renderer>()?;
    if world.resource::<RenderAssetCache>().is_none() {
        world.insert_resource(RenderAssetCache::default());
    }
    let mut cache = world
        .remove_resource::<RenderAssetCache>()
        .expect("inserted above");
    let renderer = world.resource_mut::<Renderer>().expect("checked above");
    let desc = MeshDesc::Gltf(mesh.to_owned());
    let key = format!("{desc:?}");
    let path = asset_root.join(mesh);
    let handle = match cache.meshes.get(&key) {
        Some(handle) => Some(*handle),
        None => load_model(&mut cache, &path)
            .map(|model| model.primitives[0].mesh.clone())
            .map(|data| {
                let handle = renderer.upload_mesh(&data);
                cache.meshes.insert(key, handle);
                cache.model_meshes.insert(path.clone(), handle);
                handle
            }),
    };
    let result = handle.map(|mesh| {
        let material = shared_material(
            &mut cache,
            renderer,
            asset_root,
            None,
            Some(&path),
            ModelMaterial::First,
        );
        (mesh, material)
    });
    world.insert_resource(cache);
    result
}

fn attach_mesh(
    world: &mut World,
    entity: Entity,
    mesh_desc: &MeshDesc,
    desc: &EntityDesc,
    asset_root: &Path,
    character: Option<&Character>,
) {
    let mut mesh = mesh_desc;
    if ackee_render::is_headless(world) {
        // Headless simulation: nothing to draw, but a skinned model's animator and ragdoll
        // still run, so replays and parity tests play out as they do on screen.
        attach_headless_animator(world, entity, mesh, desc, asset_root, character);
        return;
    }
    if world.resource::<RenderAssetCache>().is_none() {
        world.insert_resource(RenderAssetCache::default());
    }
    let mut cache = world
        .remove_resource::<RenderAssetCache>()
        .expect("inserted above");
    let renderer = world.resource_mut::<Renderer>().expect("checked above");
    // Under `mesh_quality` a model may be loaded from its second level: the entity draws
    // that level as its own mesh and keeps the rest of the model's levels (ADR 0071).
    let mesh_quality = renderer.scalability().mesh_quality;
    let quality_desc =
        quality_level(&mut cache, asset_root, mesh, mesh_quality).map(MeshDesc::Gltf);
    let levels_of = mesh.model().map(|path| asset_root.join(path));
    let skip_first = quality_desc.is_some();
    if let Some(desc) = quality_desc.as_ref() {
        mesh = desc;
    }

    // A virtual model is a cluster DAG rather than a mesh, wherever the device can draw one.
    // Where it cannot — a Downlevel GPU, or a pack cooked before the model was made virtual —
    // it falls through to the vertex path below and draws its source mesh, which is the same
    // picture at a cost the phase exists to avoid.
    if let MeshDesc::Virtual(path) = mesh
        && let Some(asset) = virtual_mesh(&mut cache, renderer, asset_root, &asset_root.join(path))
    {
        let model_path = asset_root.join(path);
        let material = shared_material(
            &mut cache,
            renderer,
            asset_root,
            desc.material.as_ref(),
            Some(&model_path),
            ModelMaterial::First,
        );
        let _ = world.insert(entity, VirtualMeshRenderer { asset, material });
        world.insert_resource(cache);
        return;
    }

    let key = format!("{mesh:?}");
    let mesh_handle = match cache.meshes.get(&key) {
        Some(handle) => Some(*handle),
        None => {
            let data = match mesh {
                MeshDesc::Cube => Some((MeshData::cube(1.0), Vec::new())),
                MeshDesc::Sphere => Some((MeshData::sphere(0.5, 32, 16), Vec::new())),
                MeshDesc::Plane { uv_repeat } => {
                    Some((MeshData::plane(1.0, *uv_repeat), Vec::new()))
                }
                MeshDesc::Capsule {
                    radius,
                    half_height,
                } => Some((MeshData::capsule(*radius, *half_height, 24, 8), Vec::new())),
                // A virtual model's own geometry, until the renderer can stream its cluster
                // pages: the file is the same one, and this is what the model looked like on
                // the vertex path before this phase started.
                MeshDesc::Gltf(path) | MeshDesc::Virtual(path) => {
                    load_model(&mut cache, &asset_root.join(path))
                        .map(|m| (m.primitives[0].mesh.clone(), m.morph_names.clone()))
                }
            };
            data.map(|(data, morph_names)| {
                // With the model's shape names, so that a primitive whose own blendshapes are a
                // subset of the model's -- lashes and a beard that key `browInnerUp` and
                // nothing else -- answers to the same weights the head does.
                let handle = renderer.upload_mesh_with_morphs(&data, &morph_names);
                cache.meshes.insert(key, handle);
                if let Some(path) = mesh.model() {
                    cache.model_meshes.insert(asset_root.join(path), handle);
                }
                handle
            })
        }
    };
    let model_path = mesh_desc_path(mesh).map(|path| asset_root.join(path));
    // The handle above is the model's first primitive, whether it was uploaded just now or
    // came from the cache; saying so here keeps `primitive_meshes` in step with what is drawn.
    if let (Some(handle), Some(path)) = (mesh_handle, model_path.as_deref()) {
        cache
            .primitive_meshes
            .entry(path.to_owned())
            .or_insert_with(|| vec![handle]);
    }
    if let Some(mesh) = mesh_handle {
        // Which of the model's materials slot 0 wears: the first primitive's, under the
        // variant the character has on. Without a character it is `First`, the key an entity
        // with a mesh has always had.
        let slot = match model_path.as_deref() {
            Some(path) => first_slot(&mut cache, path, character),
            None => ModelMaterial::First,
        };
        // The entity's own material, else the one the character names for this primitive's
        // glTF material, else the glTF material itself.
        let first_material = desc
            .material
            .clone()
            .or_else(|| first_character_material(&mut cache, model_path.as_deref()?, character));
        let material = shared_material(
            &mut cache,
            renderer,
            asset_root,
            first_material.as_ref(),
            model_path.as_deref(),
            slot,
        );
        // Whether the model is skinned is the model's business, not its first primitive's: a
        // character's body carries the weights and its teeth are bound rigidly to the jaw, and
        // which of the two the file happens to list first says nothing about either.
        let skinned = model_path
            .as_deref()
            .and_then(|path| cache.skinned.get(path).cloned());
        // The primitives beyond the first, each wearing its own material, and the morph
        // weights the model starts at. Both are prepared while the renderer is still borrowed
        // and inserted after it is not.
        let mut parts = MeshParts::default();
        let mut morphs = None;
        if let Some(path) = model_path.as_deref() {
            parts = mesh_parts(&mut cache, renderer, asset_root, path, character);
            morphs = starting_morphs(&mut cache, path, character);
        }
        match skinned {
            Some((skeleton, clips)) => {
                let lods = character
                    .and_then(|c| character_lods(&mut cache, renderer, asset_root, c, &parts));
                let mut animator = new_animator(desc, skeleton, clips);
                let joints = animator.update(0.0);
                let _ = world.insert(
                    entity,
                    SkinnedMeshRenderer {
                        mesh,
                        material,
                        joints,
                    },
                );
                attach_ragdoll(
                    world,
                    entity,
                    desc,
                    &animator,
                    &cache,
                    asset_root,
                    model_path.as_deref(),
                    character,
                );
                let _ = world.insert(entity, animator);
                if let Some(lods) = lods {
                    let _ = world.insert(entity, lods);
                }
            }
            None => {
                // The coarser versions of the model, if it has any beside it. A skinned mesh
                // gets none: its levels would each need their own palette, and that is the
                // next milestone's problem. The meshes are uploaded first, while the renderer
                // is still borrowed, and inserted after -- the world cannot be touched until
                // it is not.
                let lods = levels_of.as_deref().and_then(|path| {
                    load_lods(
                        &mut cache, renderer, asset_root, path, mesh, &parts, skip_first,
                    )
                });
                let _ = world.insert(entity, MeshRenderer { mesh, material });
                if let Some(lods) = lods {
                    let _ = world.insert(entity, lods);
                }
            }
        }
        if !parts.parts.is_empty() {
            let _ = world.insert(entity, parts);
        }
        if let Some((weights, names)) = morphs {
            let _ = world.insert(entity, weights);
            let _ = world.insert(entity, names);
        }
    }
    world.insert_resource(cache);
    attach_character_runtime(world, entity, desc, asset_root, character);
}

/// The primitives of a model beyond its first: each one's mesh uploaded once per file, and
/// the material it wears.
///
/// The rule for that material, in order: the `*.material.ron` the character names for the
/// glTF material's own name, else the material the `KHR_materials_variants` variant on show
/// puts on the primitive, else the primitive's own. The entity's `material` is deliberately
/// not in that list -- it dresses slot 0, as it always has, and a scene that set one colour
/// for a whole person would otherwise paint their eyes with it.
fn mesh_parts(
    cache: &mut RenderAssetCache,
    renderer: &mut Renderer,
    asset_root: &Path,
    model: &Path,
    character: Option<&Character>,
) -> MeshParts {
    let Some(model_data) = load_model(cache, model) else {
        return MeshParts::default();
    };
    let count = model_data.primitives.len();
    if count < 2 {
        return MeshParts::default();
    }
    let variant = character
        .and_then(|c| c.variant.as_deref())
        .and_then(|name| model_data.variant_index(name));
    let first = model_data.primitives[0].material;
    // Taken out of the cache before the renderer is touched: uploading borrows both.
    let slots: Vec<(ModelMaterial, Option<String>)> = (0..count)
        .map(|index| {
            let primitive = &model_data.primitives[index];
            let slot = primitive.material_for(variant);
            let name = slot.and_then(|i| model_data.materials.get(i)?.name.clone());
            (ModelMaterial::of_slot(first, slot), name)
        })
        .collect();
    let meshes = primitive_meshes(cache, renderer, model);
    let mut parts = Vec::with_capacity(count.saturating_sub(1));
    for (index, (slot, name)) in slots.into_iter().enumerate().skip(1) {
        let Some(&mesh) = meshes.get(index) else {
            continue;
        };
        let file = character.and_then(|c| {
            let name = name.as_deref()?;
            c.asset.materials.get(name).cloned()
        });
        let scene = file.map(|asset| SceneMaterial {
            asset: Some(asset),
            ..Default::default()
        });
        let material = shared_material(
            cache,
            renderer,
            asset_root,
            scene.as_ref(),
            Some(model),
            slot,
        );
        parts.push(MeshPart { mesh, material });
    }
    MeshParts { parts }
}

/// The material slot the first primitive of a model wears under the variant on show.
fn first_slot(
    cache: &mut RenderAssetCache,
    model: &Path,
    character: Option<&Character>,
) -> ModelMaterial {
    let Some(data) = load_model(cache, model) else {
        return ModelMaterial::First;
    };
    let Some(primitive) = data.primitives.first() else {
        return ModelMaterial::First;
    };
    let variant = character
        .and_then(|c| c.variant.as_deref())
        .and_then(|name| data.variant_index(name));
    ModelMaterial::of_slot(primitive.material, primitive.material_for(variant))
}

/// The material file a character names for its model's **first** primitive, if it names one.
///
/// Every other primitive has taken the character's material for its glTF material's name since
/// characters arrived; the first one did not, because the first one is the slot the scene
/// entity dresses. That was fine while a character's materials were its clothes and not fine
/// once they were its skin: the body is the first primitive of a generated human, so a skin
/// material file would have reached the head and left the body plastic. The entity still wins
/// where it says anything — this is only what fills the slot when it says nothing.
fn first_character_material(
    cache: &mut RenderAssetCache,
    model: &Path,
    character: Option<&Character>,
) -> Option<SceneMaterial> {
    let character = character?;
    let data = load_model(cache, model)?;
    let primitive = data.primitives.first()?;
    let variant = character
        .variant
        .as_deref()
        .and_then(|name| data.variant_index(name));
    let name = data
        .materials
        .get(primitive.material_for(variant)?)?
        .name
        .clone()?;
    let asset = character.asset.materials.get(&name)?.clone();
    Some(SceneMaterial {
        asset: Some(asset),
        ..Default::default()
    })
}

/// Every primitive of a model on the GPU, uploaded once per file and kept.
fn primitive_meshes(
    cache: &mut RenderAssetCache,
    renderer: &mut Renderer,
    model: &Path,
) -> Vec<Handle<GpuMesh>> {
    let uploaded = cache.primitive_meshes.get(model).map_or(0, Vec::len);
    let Some(data) = load_model(cache, model) else {
        return Vec::new();
    };
    if data.primitives.len() <= uploaded {
        return cache
            .primitive_meshes
            .get(model)
            .cloned()
            .unwrap_or_default();
    }
    let morph_names = data.morph_names.clone();
    let rest: Vec<MeshData> = data.primitives[uploaded..]
        .iter()
        .map(|primitive| primitive.mesh.clone())
        .collect();
    // Every primitive is told the model's shape names, so the lashes and the beard follow the
    // head's `MorphWeights` rather than their own indices into a shorter list.
    let handles: Vec<Handle<GpuMesh>> = rest
        .iter()
        .map(|mesh| renderer.upload_mesh_with_morphs(mesh, &morph_names))
        .collect();
    let all = cache.primitive_meshes.entry(model.to_owned()).or_default();
    all.extend(handles);
    all.clone()
}

/// The morph weights a model starts at -- the file's own defaults, with the character's
/// starting shapes over them -- and the names those weights are in the order of. `None` where
/// the model has no morph targets, which is every model that is not a face.
///
/// The names come back with the weights so they can go on the entity beside them: gameplay
/// setting a blendshape by name needs the order, and the only other copy of it is inside the
/// asset cache.
fn starting_morphs(
    cache: &mut RenderAssetCache,
    model: &Path,
    character: Option<&Character>,
) -> Option<(MorphWeights, MorphNames)> {
    let data = load_model(cache, model)?;
    if data.morph_names.is_empty() {
        return None;
    }
    let names = MorphNames(std::sync::Arc::from(data.morph_names.clone()));
    let mut weights: Vec<f32> = (0..data.morph_names.len())
        .map(|i| data.morph_defaults.get(i).copied().unwrap_or(0.0))
        .collect();
    for (name, value) in character.iter().flat_map(|c| c.asset.morphs.iter()) {
        match data.morph_index(name) {
            Some(index) => weights[index] = *value,
            None => ackee_core::log::warn!(
                morph = %name,
                model = %model.display(),
                "the character sets a morph target the model has not got",
            ),
        }
    }
    Some((MorphWeights { weights }, names))
}

/// A skinned model's animator as the scene asks for it: the starting clip (or the first),
/// speed, looping and whether it plays.
fn new_animator(
    desc: &EntityDesc,
    skeleton: std::sync::Arc<ackee_asset::animation::Skeleton>,
    clips: std::sync::Arc<Vec<ackee_asset::animation::AnimationClip>>,
) -> Animator {
    let mut animator = Animator::new(skeleton, clips);
    let settings = desc.animator.clone().unwrap_or_default();
    let clip = settings
        .clip
        .clone()
        .or_else(|| animator.clip_names().next().map(str::to_owned));
    if let Some(clip) = clip
        && !animator.play(&clip, 0.0, settings.looping)
    {
        ackee_core::log::warn!(%clip, entity = ?desc.name, "unknown animation clip");
    }
    animator.speed = settings.speed;
    animator.playing = settings.playing;
    animator.follow = settings.follow;
    animator
}

/// Adds the ragdoll a scene entity asks for, built from its file -- the entity's, or the one
/// its character names when the entity names none -- or from the animator's skeleton and the
/// model's skin weights (from the cache).
#[allow(clippy::too_many_arguments)]
fn attach_ragdoll(
    world: &mut World,
    entity: Entity,
    desc: &EntityDesc,
    animator: &Animator,
    cache: &RenderAssetCache,
    asset_root: &Path,
    model_path: Option<&Path>,
    character: Option<&Character>,
) {
    let Some(ragdoll) = &desc.ragdoll else {
        return;
    };
    let mut ragdoll = ragdoll.clone();
    if ragdoll.asset.is_none() {
        ragdoll.asset = character.and_then(|c| c.asset.ragdoll.clone());
    }
    // The primitive with the most skinned vertices: a body, not the eyelashes. Generation
    // reads the weights to work out how thick a bone's body should be, and the primitive that
    // covers the skeleton is the one that has anything to say about it.
    let mesh_data = model_path
        .and_then(|path| cache.models.get(path))
        .and_then(|model| {
            model
                .primitives
                .iter()
                .filter(|primitive| primitive.mesh.is_skinned())
                .max_by_key(|primitive| primitive.mesh.vertex_count())
                .or_else(|| model.primitives.first())
        })
        .map(|primitive| &primitive.mesh);
    match ragdoll_component(asset_root, &ragdoll, animator.skeleton(), mesh_data) {
        Ok(ragdoll) => {
            let _ = world.insert(entity, ragdoll);
        }
        Err(error) => {
            ackee_core::log::warn!(entity = ?desc.name, "ragdoll skipped: {error}");
        }
    }
}

/// Without a renderer, a skinned glTF model still gets its animator (and ragdoll, and the
/// morph weights it starts at) so that gameplay driving them plays out the same headless.
fn attach_headless_animator(
    world: &mut World,
    entity: Entity,
    mesh: &MeshDesc,
    desc: &EntityDesc,
    asset_root: &Path,
    character: Option<&Character>,
) {
    let Some(path) = mesh_desc_path(mesh) else {
        return;
    };
    if world.resource::<RenderAssetCache>().is_none() {
        world.insert_resource(RenderAssetCache::default());
    }
    let mut cache = world
        .remove_resource::<RenderAssetCache>()
        .expect("inserted above");
    let path = asset_root.join(path);
    let _ = load_model(&mut cache, &path);
    if let Some((weights, names)) = starting_morphs(&mut cache, &path, character) {
        let _ = world.insert(entity, weights);
        let _ = world.insert(entity, names);
    }
    if let Some((skeleton, clips)) = cache.skinned.get(&path).cloned() {
        let mut animator = new_animator(desc, skeleton, clips);
        animator.update(0.0);
        attach_ragdoll(
            world,
            entity,
            desc,
            &animator,
            &cache,
            asset_root,
            Some(&path),
            character,
        );
        let _ = world.insert(entity, animator);
    }
    world.insert_resource(cache);
    attach_character_runtime(world, entity, desc, asset_root, character);
}

/// Gives a spawned character everything Phase 20 puts on it: the animation graph it plays, the
/// rig that corrects its pose, and its face.
///
/// Runs after the animator is on the entity and after the asset cache has been put back, so it
/// can load the clip libraries, the graph and the face map itself. An entity that is not a
/// character, or is one that names none of these, comes out of here untouched -- which is what
/// keeps a scene that uses none of Phase 20 simulating exactly as it did.
fn attach_character_runtime(
    world: &mut World,
    entity: Entity,
    desc: &EntityDesc,
    asset_root: &Path,
    character: Option<&Character>,
) {
    use ackee_anim::{RetargetProfile, RigAsset};

    let Some(animator) = world.get::<Animator>(entity) else {
        return;
    };
    let skeleton = animator.skeleton().clone();
    let clips = animator.clips().clone();
    let empty = CharacterAsset::default();
    let asset = character.map_or(&empty, |c| c.asset.as_ref());
    let graph_file = desc
        .animator
        .as_ref()
        .and_then(|a| a.graph.clone())
        .or_else(|| asset.animation_graph.clone());
    // A rig is attached when the character asks for one -- it names a `*.rig.ron`, it wants its
    // feet on the ground, or it plays a graph. A character that does none of those is left
    // exactly as it was: the detected rig would sit there solving nothing, and the entity would
    // still turn up in the report's pose hashes, which would change what a scene written before
    // this milestone reports. Gameplay that wants a rig on such a character asks for one with
    // [`crate::rigs::CharacterRig::for_skeleton`].
    let foot_placement = desc
        .character
        .as_ref()
        .is_some_and(|character| character.foot_placement);
    let wants_rig =
        character.is_some() && (asset.rig.is_some() || foot_placement || graph_file.is_some());
    // A face comes with the rig, and also on its own for a character whose file has a `face`
    // section: naming a face map is asking for one.
    let wants_face = character.is_some() && (wants_rig || asset.face.is_some());
    if graph_file.is_none() && !wants_rig && !wants_face {
        return;
    }

    // The retarget profile the character names, else the one its joint names suggest.
    let profile = asset.retarget.as_deref().and_then(|file| {
        let path = asset_root.join(file);
        match ackee_vfs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|text| RetargetProfile::parse(&text, &path))
        {
            Ok(profile) => Some(profile),
            Err(error) => {
                ackee_core::log::error!(%error, "cannot load a retarget profile");
                None
            }
        }
    });

    if let Some(file) = graph_file {
        let morph_names = model_morph_names(world, entity, character);
        let libraries = clip_libraries(world, asset, asset_root);
        // Phase 80: the chain map, the motion-matching databases, correctives and layers.
        let animator =
            std::sync::Arc::new(crate::animators::load_animator_assets(asset, asset_root));
        let set = std::sync::Arc::new(crate::animation_graph::build_clip_set_with(
            skeleton.clone(),
            clips,
            morph_names.len(),
            asset,
            &libraries,
            profile.as_ref(),
            &animator,
        ));
        match crate::animation_graph::cached_program(world, &asset_root.join(&file)) {
            Ok(program) => {
                let mut graph = crate::animation_graph::AnimationGraph::new(
                    file.clone(),
                    asset_root,
                    program,
                    set,
                );
                graph.root_motion = asset.root_motion;
                graph.set_animator_assets(animator, morph_names);
                let _ = world.insert(entity, graph);
            }
            Err(error) => ackee_core::log::error!(%error, "cannot load an animation graph"),
        }
    }

    if wants_rig {
        let rig_asset = asset.rig.as_deref().and_then(|file| {
            let path = asset_root.join(file);
            match ackee_vfs::read_to_string(&path)
                .map_err(|e| e.to_string())
                .and_then(|text| RigAsset::parse(&text, &path))
            {
                Ok(asset) => Some(asset),
                Err(error) => {
                    ackee_core::log::error!(%error, "cannot load a rig");
                    None
                }
            }
        });
        match crate::rigs::CharacterRig::for_skeleton(rig_asset.as_ref(), &skeleton) {
            Ok(Some(mut rig)) => {
                rig.feet.enabled = foot_placement;
                let _ = world.insert(entity, rig);
            }
            Ok(None) => {}
            Err(error) => ackee_core::log::warn!(%error, "rig skipped"),
        }
    }
    if wants_face {
        attach_face(world, entity, asset, asset_root, &skeleton, character);
    }

    if (world.has::<crate::animation_graph::AnimationGraph>(entity)
        || world.has::<crate::rigs::CharacterRig>(entity)
        || world.has::<crate::faces::FacePlayer>(entity))
        && let Some(animator) = world.get_mut::<Animator>(entity)
    {
        {
            // Everything here reads the pose from the simulation, so the frame-rate level of
            // detail must never skip this animator.
            animator.always_sample = true;
            animator.fixed_step = true;
        }
    }
}

/// The face of a character: its map resolved against the model's shapes, and the joints the
/// head, jaw and eyes are.
fn attach_face(
    world: &mut World,
    entity: Entity,
    asset: &CharacterAsset,
    asset_root: &Path,
    skeleton: &std::sync::Arc<ackee_asset::animation::Skeleton>,
    character: Option<&Character>,
) {
    use ackee_anim::HumanoidRole;

    let morph_names = model_morph_names(world, entity, character);
    if morph_names.is_empty() {
        return;
    }
    let map_file = asset
        .face
        .as_ref()
        .and_then(|face| face.map.as_deref())
        .map(|file| asset_root.join(file));
    let map = crate::faces::resolve_face_map(map_file.as_deref(), &morph_names);
    // Named in the character file, else by the role the joint plays.
    let detected = ackee_anim::RetargetProfile::detect(skeleton);
    let by_role = |role: HumanoidRole| {
        detected
            .roles
            .get(&role.to_string())
            .and_then(|joint| skeleton.joint_index(joint))
    };
    let named = |name: Option<&String>| name.and_then(|n| skeleton.joint_index(n));
    let face = asset.face.as_ref();
    let joints = crate::faces::FaceJoints {
        head: by_role(HumanoidRole::Head),
        jaw: named(face.and_then(|f| f.jaw.as_ref())).or_else(|| by_role(HumanoidRole::Jaw)),
        left_eye: named(face.and_then(|f| f.left_eye.as_ref()))
            .or_else(|| by_role(HumanoidRole::Eye(ackee_anim::humanoid::Side::Left))),
        right_eye: named(face.and_then(|f| f.right_eye.as_ref()))
            .or_else(|| by_role(HumanoidRole::Eye(ackee_anim::humanoid::Side::Right))),
    };
    let _ = world.insert(
        entity,
        crate::faces::FacePlayer::new(map, joints, asset_root),
    );
}

/// The morph target names of a character's model: off the entity where the spawn has already
/// put them there, else out of the cache.
fn model_morph_names(
    world: &mut World,
    entity: Entity,
    character: Option<&Character>,
) -> Vec<String> {
    if let Some(names) = world.get::<MorphNames>(entity) {
        return names.0.to_vec();
    }
    let Some(character) = character else {
        return Vec::new();
    };
    let path = character.asset_root.join(&character.model);
    if world.resource::<RenderAssetCache>().is_none() {
        world.insert_resource(RenderAssetCache::default());
    }
    let mut cache = world
        .remove_resource::<RenderAssetCache>()
        .expect("inserted above");
    let names = load_model(&mut cache, &path)
        .map(|model| model.morph_names.clone())
        .unwrap_or_default();
    world.insert_resource(cache);
    names
}

/// The skeletons and clips of the models a character borrows its animations from.
fn clip_libraries(
    world: &mut World,
    asset: &CharacterAsset,
    asset_root: &Path,
) -> Vec<SharedAnimation> {
    if asset.animations.is_empty() {
        return Vec::new();
    }
    if world.resource::<RenderAssetCache>().is_none() {
        world.insert_resource(RenderAssetCache::default());
    }
    let mut cache = world
        .remove_resource::<RenderAssetCache>()
        .expect("inserted above");
    let mut libraries = Vec::new();
    for file in &asset.animations {
        let path = asset_root.join(file);
        // A clip library is often a model with a skeleton and no skin, which never reaches
        // `cache.skinned`; both are read from the model itself.
        let found = load_model(&mut cache, &path).and_then(|model| {
            let skeleton = model.skeleton.as_ref()?;
            Some((
                std::sync::Arc::new(skeleton.clone()),
                std::sync::Arc::new(model.animations.clone()),
            ))
        });
        match found {
            Some(library) => libraries.push(library),
            None => ackee_core::log::warn!(
                model = %file,
                "an animation library has no skeleton; its clips are not playable",
            ),
        }
    }
    world.insert_resource(cache);
    libraries
}

/// FNV-1a over the bits of every joint of an animator's final pose, in skeleton order: what
/// the skinning palette is built from, so everything that touched the pose is in it.
fn joint_pose_hash(animator: &Animator) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut write = |x: f32| {
        for byte in x.to_bits().to_le_bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    };
    for joint in animator.final_pose() {
        joint
            .translation
            .to_array()
            .into_iter()
            .for_each(&mut write);
        joint.rotation.to_array().into_iter().for_each(&mut write);
        joint.scale.to_array().into_iter().for_each(&mut write);
    }
    hash
}

/// FNV-1a over the bits of every bone's world position and rotation, in bone order.
fn bone_pose_hash(ragdoll: &Ragdoll) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut write = |x: f32| {
        for byte in x.to_bits().to_le_bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    };
    for bone in 0..ragdoll.bone_names().count() {
        if let Some((position, rotation)) = ragdoll.bone_transform(bone) {
            position.to_array().into_iter().for_each(&mut write);
            rotation.to_array().into_iter().for_each(&mut write);
        }
    }
    hash
}

/// The `Ragdoll` component a scene entity asks for: from its file, or generated from the
/// skeleton (and the mesh's skin weights).
fn ragdoll_component(
    asset_root: &Path,
    desc: &RagdollDesc,
    skeleton: &std::sync::Arc<ackee_asset::animation::Skeleton>,
    mesh: Option<&MeshData>,
) -> Result<Ragdoll, String> {
    use ackee_ragdoll::{GenerateOptions, RagdollAsset, RagdollMode, generate};
    let asset = match &desc.asset {
        Some(path) => RagdollAsset::load(&asset_root.join(path)).map_err(|e| e.to_string())?,
        None => generate(
            skeleton,
            mesh,
            &GenerateOptions {
                total_mass: desc.total_mass.unwrap_or(70.0),
                ..Default::default()
            },
        )
        .ok_or_else(|| "no joint of the skeleton gets a body".to_owned())?,
    };
    asset.validate(skeleton)?;
    let mut ragdoll = Ragdoll::new(std::sync::Arc::new(asset));
    ragdoll.strength = desc.strength;
    ragdoll.balance = desc.balance;
    ragdoll.get_up_face_down_clip = desc.get_up_face_down_clip.clone();
    ragdoll.get_up_face_up_clip = desc.get_up_face_up_clip.clone();
    ragdoll.network = match desc.network {
        ackee_scene::format::RagdollNetworkDesc::Cosmetic => {
            ackee_ragdoll::RagdollNetwork::Cosmetic
        }
        ackee_scene::format::RagdollNetworkDesc::Replicated => {
            ackee_ragdoll::RagdollNetwork::Replicated
        }
    };
    let mode = match &desc.mode {
        RagdollModeDesc::Kinematic => RagdollMode::Kinematic,
        RagdollModeDesc::Dynamic => RagdollMode::Dynamic,
        RagdollModeDesc::Powered => RagdollMode::Powered,
        RagdollModeDesc::Partial { root_bone } => RagdollMode::Partial {
            root_bone: root_bone.clone(),
        },
    };
    ragdoll.set_mode(mode, 0.0);
    // How it starts is part of the scene, not something to send.
    ragdoll.take_commands();
    Ok(ragdoll)
}

/// Which of a model's materials a render material is built from.
///
/// Everything that draws one mesh from a file means [`ModelMaterial::First`], and always
/// has; a character's further primitives each name their own, because the eyes are not made
/// of the same thing as the coat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModelMaterial {
    /// The material the model's first primitive wears.
    First,
    /// A material by index into the model's materials. `None` is glTF's default material,
    /// which a primitive that names none wears.
    Slot(Option<usize>),
}

impl ModelMaterial {
    /// A model material as a slot, collapsing the first primitive's own material back to
    /// [`ModelMaterial::First`].
    ///
    /// The two mean the same thing, and saying so twice would cost a render material twice:
    /// a character's body and its head are two primitives wearing one skin. It also keeps
    /// every entity that has nothing to do with characters on the key it always had.
    fn of_slot(first: Option<usize>, slot: Option<usize>) -> Self {
        match slot == first {
            true => Self::First,
            false => Self::Slot(slot),
        }
    }

    /// What the slot adds to a material's cache key. `First` adds nothing, so every key a
    /// scene without characters produces is the key it produced before this existed -- and
    /// the materials shared before are shared now.
    fn key(self) -> String {
        match self {
            Self::First => String::new(),
            Self::Slot(slot) => format!(" | slot {slot:?}"),
        }
    }

    /// The material of `model` this slot points at.
    fn of(self, model: &ModelData) -> Option<&MaterialData> {
        match self {
            Self::First => model
                .primitives
                .first()
                .and_then(|p| p.material)
                .and_then(|i| model.materials.get(i)),
            Self::Slot(slot) => slot.and_then(|i| model.materials.get(i)),
        }
    }
}

/// A crowd's material (Phase 63b): the entity's own, else the baked primitive's in its model,
/// shared as any entity's is.
pub(crate) fn crowd_material(
    world: &mut World,
    asset_root: &Path,
    scene: Option<&SceneMaterial>,
    model: &str,
    slot: Option<usize>,
) -> Handle<Material> {
    let mut cache = world
        .remove_resource::<RenderAssetCache>()
        .unwrap_or_default();
    let model = asset_root.join(model);
    let material = match world.resource_mut::<Renderer>() {
        Some(renderer) => shared_material(
            &mut cache,
            renderer,
            asset_root,
            scene,
            Some(&model),
            ModelMaterial::Slot(slot),
        ),
        None => Handle::from_raw_parts(u32::MAX, 0),
    };
    world.insert_resource(cache);
    material
}

/// The GPU material for an entity: an existing one with the same source, or a new one.
///
/// Parameters come from the material file the scene names, else the scene's inline
/// material, else the glTF material of the mesh (the one `slot` points at), else the
/// defaults.
fn shared_material(
    cache: &mut RenderAssetCache,
    renderer: &mut Renderer,
    asset_root: &Path,
    scene: Option<&SceneMaterial>,
    model: Option<&Path>,
    slot: ModelMaterial,
) -> Handle<Material> {
    let file = scene
        .and_then(|m| m.asset.as_deref())
        .map(|file| asset_root.join(file));
    let key = match (&file, scene) {
        (Some(file), _) => format!("file {} | {model:?}", file.display()),
        (None, Some(inline)) => format!("inline {inline:?} | {model:?}"),
        (None, None) => format!("model {model:?}"),
    } + &slot.key();
    if let Some(shared) = cache.materials.get_mut(&key) {
        shared.users += 1;
        return shared.handle;
    }
    let parameters = match &file {
        Some(file) => {
            if !cache.material_files.contains_key(file) {
                match SceneMaterial::load(file) {
                    Ok(material) => {
                        cache.material_files.insert(file.clone(), material);
                    }
                    Err(error) => {
                        ackee_core::log::error!(%error, "cannot load material");
                        cache
                            .material_files
                            .insert(file.clone(), SceneMaterial::default());
                    }
                }
                cache.watch(file);
            }
            cache.material_files.get(file).cloned()
        }
        None => scene.cloned(),
    };
    let desc = build_material_desc(
        cache,
        renderer,
        asset_root,
        parameters.as_ref(),
        model,
        slot,
    );
    let handle = renderer.create_material(desc);
    resolve_wrinkles(cache, renderer, handle, parameters.as_ref(), model);
    cache.materials.insert(
        key,
        SharedMaterial {
            handle,
            users: 1,
            file,
            model: model.map(Path::to_owned),
            slot,
            asset_root: asset_root.to_owned(),
        },
    );
    handle
}

/// Renderer parameters for a material: a graph material's where the scene material is an
/// instance of a material graph (Phase 74), else the template's ([`build_template_desc`]),
/// drawn through its graph where `ACKEE_MATERIALS_AS_GRAPHS=1` asks.
fn build_material_desc(
    cache: &mut RenderAssetCache,
    renderer: &mut Renderer,
    asset_root: &Path,
    scene: Option<&SceneMaterial>,
    model: Option<&Path>,
    slot: ModelMaterial,
) -> MaterialDesc {
    if let Some(material) = scene.filter(|m| m.parent.is_some())
        && let Some(mut plan) = crate::material_graphs::graph_material(
            &mut cache.material_graphs,
            renderer,
            asset_root,
            material,
        )
    {
        cache.watch(&asset_root.join(&plan.graph));
        for (slot, file, srgb) in plan.textures.clone() {
            let space = if srgb {
                ColorSpace::Srgb
            } else {
                ColorSpace::Linear
            };
            let texture = material_file_texture(
                cache,
                renderer,
                &asset_root.join(&file),
                Path::new(&file),
                space,
            );
            plan.set_texture(slot, texture);
        }
        return plan.desc;
    }
    let desc = build_template_desc(cache, renderer, asset_root, scene, model, slot);
    if crate::material_graphs::templates_as_graphs()
        && let Some(graph) =
            crate::material_graphs::template_as_graph(&mut cache.material_graphs, renderer, &desc)
    {
        return graph;
    }
    desc
}

/// Renderer parameters from scene material parameters (texture files relative to
/// `asset_root`) or, without them, the glTF material of `model`. Maps the scene doesn't name
/// come from the glTF material.
fn build_template_desc(
    cache: &mut RenderAssetCache,
    renderer: &mut Renderer,
    asset_root: &Path,
    scene: Option<&SceneMaterial>,
    model: Option<&Path>,
    slot: ModelMaterial,
) -> MaterialDesc {
    // Resolve the proxy here rather than leaving it to `load_model`. It caches a model under
    // the path it actually loaded, and the image lookups below ask the cache by name — so a
    // virtual model, whose file is one path and whose proxy is another, loaded its material
    // and then found none of its images. A statue came out white.
    let model = model.map(mesh_source);
    let model = model.as_deref();
    let model_material = model.and_then(|path| slot.of(load_model(cache, path)?).cloned());
    let authored = scene.map_or(MaterialTemplate::Lit, |m| m.template);
    let maps = MaterialMap::ALL.map(|map| match scene.and_then(|m| map.scene_file(m)) {
        Some(file) => material_file_texture(
            cache,
            renderer,
            &asset_root.join(file),
            Path::new(file),
            map.color_space(authored),
        ),
        None => {
            let (path, reference) =
                model.zip(model_material.as_ref().and_then(|m| map.model_texture(m)))?;
            model_texture(
                cache,
                renderer,
                asset_root,
                path,
                reference,
                map.color_space(authored),
            )
        }
    });
    let [
        base_color_texture,
        normal_texture,
        metallic_roughness_texture,
        occlusion_texture,
        emissive_texture,
        height_texture,
        detail_normal_texture,
        region_texture,
        micro_texture,
        wrinkle_texture,
    ] = maps;
    // A material whose maps are UDIM sets (Phase 75d) reads them through their atlases, which
    // its texture transform takes the mesh's tile coordinates to. The first set decides; a
    // material's sets are painted on one layout.
    let udim = scene.and_then(|m| {
        MaterialMap::ALL
            .iter()
            .filter_map(|map| map.scene_file(m))
            .filter(|file| ackee_asset::udim::is_udim(file))
            .find_map(|file| cache.udim_layouts.get(&asset_root.join(file)))
            .map(|layout| layout.transform())
    });
    let with_maps = MaterialDesc {
        base_color_texture,
        normal_texture,
        metallic_roughness_texture,
        occlusion_texture,
        emissive_texture,
        height_texture,
        detail_normal_texture,
        region_texture,
        micro_texture,
        wrinkle_texture,
        texture_transform: udim.unwrap_or_default(),
        ..Default::default()
    };
    match (scene, &model_material) {
        (Some(m), _) => MaterialDesc {
            template: pipeline_template(m.template),
            surface_kind: surface_kind(m.template),
            skin: m.skin.as_ref().map(skin_params).unwrap_or_default(),
            eye: m.eye.as_ref().map(eye_params).unwrap_or_default(),
            teeth: m.teeth.as_ref().map(teeth_params).unwrap_or_default(),
            alpha_cutoff: m.alpha_cutoff,
            double_sided: m.double_sided,
            weather: m.weather,
            porosity: m.porosity,
            toon: m.toon.unwrap_or(true),
            sway: m.sway,
            cast_shadows: m.cast_shadows.unwrap_or(true),
            view_model: m.view_model,
            base_color: m.base_color,
            metallic: m.metallic,
            roughness: m.roughness,
            normal_scale: m.normal_scale,
            height_scale: m.height_scale,
            detail_scale: m.detail_scale,
            detail_strength: m.detail_strength,
            occlusion_strength: m.occlusion_strength,
            emissive: m.emissive,
            // A material names its parameters; the renderer hands out the slots, and keeps
            // them, so a material built before anything set the parameter still reads it.
            base_color_parameter: parameter_slot(renderer, m.base_color_parameter.as_deref()),
            roughness_parameter: parameter_slot(renderer, m.roughness_parameter.as_deref()),
            emissive_parameter: parameter_slot(renderer, m.emissive_parameter.as_deref()),
            // A scene's own layers win over the model's, the way every other field does.
            extensions: scene_layers(&m.layers),
            subsurface: diffusion_profile(asset_root, m),
            ..with_maps
        },
        (None, Some(m)) => MaterialDesc {
            template: match m.alpha_mode {
                // The unlit template is opaque; an unlit material that blends or cuts out
                // keeps the lit template that can, rather than lose its alpha.
                AlphaMode::Opaque if m.unlit => MaterialTemplate::Unlit,
                AlphaMode::Opaque => MaterialTemplate::Lit,
                AlphaMode::Mask => MaterialTemplate::Masked,
                AlphaMode::Blend => MaterialTemplate::Transparent,
            },
            alpha_cutoff: m.alpha_cutoff,
            double_sided: m.double_sided,
            base_color: m.base_color_factor,
            metallic: m.metallic_factor,
            roughness: m.roughness_factor,
            normal_scale: m.normal_scale,
            occlusion_strength: m.occlusion_strength,
            emissive: m.emissive_factor,
            extensions: m.extensions,
            texture_transform: m.texture_transform,
            ..with_maps
        },
        (None, None) => with_maps,
    }
}

/// Which forward pipeline a scene template draws with.
///
/// A face is not a pipeline. Shading skin as a variant of every pass a draw appears in --
/// forward, four cascades, the pre-pass, the motion pass -- would cost five sets of those for
/// the five materials a head is made of, so the renderer branches on a
/// [`SurfaceKind`](ackee_render::SurfaceKind) in the material's uniform instead. What is left
/// for the template to say is how the surface blends: opaque for skin, an eye and teeth, and
/// alpha blended for the wet strip at the lid and the shell that darkens the eye behind it.
fn pipeline_template(template: MaterialTemplate) -> MaterialTemplate {
    match template {
        MaterialTemplate::Skin | MaterialTemplate::Eye | MaterialTemplate::Teeth => {
            MaterialTemplate::Lit
        }
        MaterialTemplate::Tearline | MaterialTemplate::EyeOcclusion => {
            MaterialTemplate::Transparent
        }
        other => other,
    }
}

/// What a scene template says the surface is *of*.
fn surface_kind(template: MaterialTemplate) -> ackee_render::SurfaceKind {
    use ackee_render::SurfaceKind;
    match template {
        MaterialTemplate::Skin => SurfaceKind::Skin,
        MaterialTemplate::Eye => SurfaceKind::Eye,
        MaterialTemplate::Teeth => SurfaceKind::Teeth,
        MaterialTemplate::Tearline => SurfaceKind::Tearline,
        MaterialTemplate::EyeOcclusion => SurfaceKind::EyeOcclusion,
        _ => SurfaceKind::Standard,
    }
}

fn skin_params(desc: &ackee_scene::format::SkinDesc) -> ackee_render::SkinParams {
    ackee_render::SkinParams {
        lobe_ratio: desc.lobe_ratio,
        lobe_mix: desc.lobe_mix,
        micro_tiling: desc.micro_tiling,
        micro_strength: desc.micro_strength,
        micro_fade: desc.micro_fade,
        cavity_strength: desc.cavity_strength,
        specular_occlusion: desc.specular_occlusion,
        fuzz: desc.fuzz,
        fuzz_bias: desc.fuzz_bias,
        region_roughness: desc.region_roughness,
        wrinkle_strength: desc.wrinkle_strength,
    }
}

fn eye_params(desc: &ackee_scene::format::EyeDesc) -> ackee_render::EyeParams {
    ackee_render::EyeParams {
        iris_depth: desc.iris_depth,
        cornea_ior: desc.cornea_ior,
        iris_centre: desc.iris_centre,
        iris_radius: desc.iris_radius,
        limbus_width: desc.limbus_width,
        texture_pupil: desc.texture_pupil,
        pupil_min: desc.pupil_min,
        pupil_max: desc.pupil_max,
        pupil_override: desc.pupil_override,
        caustic: desc.caustic,
        veins: desc.veins,
        occlusion_strength: desc.occlusion_strength,
    }
}

fn teeth_params(desc: &ackee_scene::format::TeethDesc) -> ackee_render::TeethParams {
    ackee_render::TeethParams {
        back_darkening: desc.back_darkening,
        gradient: desc.gradient,
    }
}

/// How light scatters inside a material: the profile file it names, else the one its template
/// is *made of*.
///
/// A face that named no profile would be a face that does not scatter, and a face that does
/// not scatter is the plastic head the template exists to stop. So skin, an eye and teeth fall
/// back to the measured profiles the renderer ships rather than to `None`, and every other
/// template keeps falling back to nothing at all, exactly as it did.
fn diffusion_profile(
    asset_root: &Path,
    material: &SceneMaterial,
) -> Option<ackee_render::DiffusionProfile> {
    let named = material
        .skin
        .as_ref()
        .and_then(|skin| skin.profile.as_deref())
        .or(material.diffusion.as_deref());
    if let Some(file) = named {
        match ackee_scene::format::DiffusionProfileDesc::load(&asset_root.join(file)) {
            Ok(profile) => {
                return Some(ackee_render::DiffusionProfile {
                    scattering_distance: profile.scattering_distance,
                    scattering_color: profile.scattering_color,
                    transmission_tint: profile.transmission_tint,
                    thickness_scale: profile.thickness_scale,
                });
            }
            Err(error) => ackee_core::log::error!(%error, "cannot load a diffusion profile"),
        }
    }
    match material.template {
        MaterialTemplate::Skin => Some(ackee_render::DiffusionProfile::skin()),
        // The sclera, for all three of the eye's primitives: they are one surface as far as
        // the scattering is concerned.
        t if t.is_eye() => Some(ackee_render::DiffusionProfile::sclera()),
        MaterialTemplate::Teeth => Some(ackee_render::DiffusionProfile::teeth()),
        _ => None,
    }
}

/// The wrinkle drives a material asks for, in the renderer's terms.
fn scene_wrinkles(material: Option<&SceneMaterial>) -> Vec<ackee_render::WrinkleDrive> {
    material
        .and_then(|m| m.skin.as_ref())
        .map(|skin| {
            skin.wrinkles
                .iter()
                .map(|drive| ackee_render::WrinkleDrive {
                    map: drive.map,
                    morph: drive.morph.clone(),
                    gain: drive.gain,
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Resolves a skin material's wrinkle drives against the morph targets of the model wearing
/// it, once, when the material is built or rebuilt.
///
/// **Which model.** A GPU material is shared by every entity that asks for the same thing, and
/// the key ([`shared_material`]) has always carried the model path — so two models wearing one
/// `*.material.ron` already get a material each, and each resolves the drives against its own
/// morph list. A drive naming a shape a model has not got is kept and reads as zero, so a
/// character whose rig is missing a brow shape loses the brow wrinkle and nothing else.
fn resolve_wrinkles(
    cache: &mut RenderAssetCache,
    renderer: &mut Renderer,
    handle: Handle<Material>,
    material: Option<&SceneMaterial>,
    model: Option<&Path>,
) {
    let drives = scene_wrinkles(material);
    if drives.is_empty() {
        return;
    }
    let names = model
        .map(mesh_source)
        .and_then(|path| Some(load_model(cache, &path)?.morph_names.clone()))
        .unwrap_or_default();
    renderer.set_material_wrinkles(handle, &drives, &names);
}

/// Loads an `.ies` photometric profile into the renderer's atlas and gives back its layer.
///
/// The profile is a shape and not an amount -- the light keeps its own intensity -- so the
/// table is normalized to its peak before it is uploaded.
fn load_photometric_profile(world: &mut World, path: &Path) -> Option<u32> {
    let profile = match ackee_asset::ies::load_ies(path) {
        Ok(profile) => profile,
        Err(error) => {
            ackee_core::log::error!(%error, "cannot load a photometric profile");
            return None;
        }
    };
    let renderer = world.resource_mut::<Renderer>()?;
    renderer.photometric_profile(&profile)
}

/// A scene material's layers, in the renderer's terms.
fn scene_layers(
    layers: &ackee_scene::format::MaterialLayersDesc,
) -> ackee_asset::MaterialExtensions {
    ackee_asset::MaterialExtensions {
        clearcoat: layers.clearcoat,
        clearcoat_roughness: layers.clearcoat_roughness,
        sheen_color: layers.sheen_color,
        sheen_roughness: layers.sheen_roughness,
        specular: layers.specular,
        specular_color: layers.specular_color,
        ior: layers.ior,
        emissive_strength: layers.emissive_strength,
        anisotropy: layers.anisotropy,
        anisotropy_rotation: layers.anisotropy_rotation,
        transmission: layers.transmission,
        thickness: layers.thickness,
        attenuation_distance: layers.attenuation_distance.unwrap_or(f32::INFINITY),
        attenuation_color: layers.attenuation_color,
        iridescence: layers.iridescence,
        iridescence_ior: layers.iridescence_ior,
        iridescence_thickness_min: layers.iridescence_thickness_min,
        iridescence_thickness_max: layers.iridescence_thickness_max,
    }
}

/// The slot a material's named global parameter has, giving it one if it has none.
fn parameter_slot(renderer: &mut Renderer, name: Option<&str>) -> Option<u32> {
    renderer.material_parameter_slot(name?)
}

/// The texture maps a material has, in [`MaterialDesc`] terms.
#[derive(Debug, Clone, Copy)]
enum MaterialMap {
    BaseColor,
    Normal,
    MetallicRoughness,
    Occlusion,
    Emissive,
    /// Parallax's height map. glTF has no such texture, so only a scene material names one.
    Height,
    /// The tiled grain over the base normal map. glTF has none of these either.
    DetailNormal,
    /// A face's own three, which ride in the emissive, clearcoat and sheen slots: the region
    /// mask or the iris, the pores or the veins, and the wrinkle rows.
    Region,
    Micro,
    Wrinkle,
}

impl MaterialMap {
    const ALL: [Self; 10] = [
        Self::BaseColor,
        Self::Normal,
        Self::MetallicRoughness,
        Self::Occlusion,
        Self::Emissive,
        Self::Height,
        Self::DetailNormal,
        Self::Region,
        Self::Micro,
        Self::Wrinkle,
    ];

    /// Which colour space a map is decoded in.
    ///
    /// The template decides one of them. The region slot carries a mask for skin, which is
    /// data and must not be transformed on its way in, and the iris for an eye, which is a
    /// picture of an eye and must be. Everything else means the same thing whatever the
    /// surface is.
    fn color_space(self, template: MaterialTemplate) -> ColorSpace {
        match self {
            Self::BaseColor | Self::Emissive => ColorSpace::Srgb,
            Self::Region if template == MaterialTemplate::Eye => ColorSpace::Srgb,
            Self::Normal
            | Self::MetallicRoughness
            | Self::Occlusion
            | Self::Height
            | Self::DetailNormal
            | Self::Region
            | Self::Micro
            | Self::Wrinkle => ColorSpace::Linear,
        }
    }

    fn scene_file(self, desc: &SceneMaterial) -> Option<&str> {
        match self {
            Self::BaseColor => desc.texture.as_deref(),
            Self::Normal => desc.normal_map.as_deref(),
            Self::MetallicRoughness => desc.metallic_roughness_map.as_deref(),
            Self::Occlusion => desc.occlusion_map.as_deref(),
            Self::Emissive => desc.emissive_map.as_deref(),
            Self::Height => desc.height_map.as_deref(),
            Self::DetailNormal => desc.detail_normal_map.as_deref(),
            Self::Region => desc.region_map.as_deref(),
            Self::Micro => desc.micro_map.as_deref(),
            Self::Wrinkle => desc.wrinkle_map.as_deref(),
        }
    }

    fn model_texture(self, material: &MaterialData) -> Option<TextureRef> {
        match self {
            Self::BaseColor => material.base_color_texture,
            Self::Normal => material.normal_texture,
            Self::MetallicRoughness => material.metallic_roughness_texture,
            Self::Occlusion => material.occlusion_texture,
            Self::Emissive => material.emissive_texture,
            // glTF has none of these, so a model never supplies one and a scene material is
            // the only way to a bumpy surface or to a face.
            Self::Height | Self::DetailNormal | Self::Region | Self::Micro | Self::Wrinkle => None,
        }
    }
}

/// Loads (once per color space) and uploads a mipmapped material texture from an image file,
/// with its settings file applied (see [`crate::texture_settings::load_material_texture`]),
/// under its texture group's limits for the current preset (Phase 75c). `relative` is the
/// file as the scene names it, relative to the asset root, which is what groups' folders are.
fn material_file_texture(
    cache: &mut RenderAssetCache,
    renderer: &mut Renderer,
    path: &Path,
    relative: &Path,
    color_space: ColorSpace,
) -> Option<MaterialTexture> {
    let key = (path.to_owned(), color_space);
    if let Some(&handle) = cache.material_textures.get(&key) {
        return Some(handle.into());
    }
    let downlevel = renderer.caps().tier == ackee_render::Tier::Downlevel;
    let preloaded = cache
        .preloaded_textures
        .remove(&(path.to_owned(), color_space, downlevel));
    let udim = ackee_asset::udim::is_udim(&relative.to_string_lossy());
    let loaded = match preloaded {
        Some(texture) if !udim => Ok(texture),
        // A UDIM set is its tiles packed into one atlas (Phase 75d), and its layout is what
        // the material's texture transform is made from.
        _ if udim => crate::texture_settings::load_udim_texture(path, color_space, downlevel).map(
            |(texture, layout)| {
                cache.udim_layouts.insert(path.to_owned(), layout);
                texture
            },
        ),
        _ => crate::texture_settings::load_material_texture(path, color_space, downlevel),
    };
    match loaded {
        Ok(texture) => {
            let options = TextureOptions {
                color_space: texture.color_space,
                mipmaps: true,
            };
            let group = crate::texture_settings::group_limits(
                &cache.texture_groups,
                relative,
                texture.group.as_deref(),
                renderer.scalability().texture_quality,
            );
            // A loose file streams by reading itself again rather than by keeping its levels
            // (ADR 0161). A UDIM set is packed from its tiles and keeps its own.
            let handle = match udim {
                false => {
                    let file = path.to_owned();
                    let space = color_space;
                    let reload: ackee_render::TextureReload = std::sync::Arc::new(move || {
                        crate::texture_settings::load_material_texture(&file, space, downlevel)
                            .map(|texture| texture.data)
                            .map_err(|error| error.to_string())
                    });
                    renderer.upload_texture_data_reloadable(&texture.data, options, group, reload)
                }
                true => match group {
                    Some(limits) => {
                        renderer.upload_texture_data_in_group(&texture.data, options, limits)
                    }
                    None => renderer.upload_texture_data(&texture.data, options),
                },
            };
            cache.watch(path);
            // A settings file written or changed later reloads the texture too.
            cache.watch(&TextureSettings::path_for(path));
            cache.material_textures.insert(key, handle);
            Some(handle.into())
        }
        Err(error) => {
            ackee_core::log::error!(%error, "cannot load texture");
            None
        }
    }
}

/// A model as [`ackee_asset::load_gltf_deferred`] imports it, with the file of each image it
/// left unread.
pub(crate) type DeferredModel = (ModelData, Vec<Option<PathBuf>>);

/// Uploads (once per color space) an image of a loaded glTF file. An image in a file of its
/// own is that file's material texture ([`material_file_texture`]), shared with every other
/// model and material that names the file; one inside the model is uploaded from the model.
fn model_texture(
    cache: &mut RenderAssetCache,
    renderer: &mut Renderer,
    asset_root: &Path,
    path: &Path,
    reference: TextureRef,
    color_space: ColorSpace,
) -> Option<MaterialTexture> {
    if let Some(file) = cache
        .image_files
        .get(path)
        .and_then(|files| files.get(reference.image))
        .cloned()
        .flatten()
    {
        let relative = file
            .strip_prefix(asset_root)
            .map_or_else(|_| file.clone(), Path::to_path_buf);
        let texture = material_file_texture(cache, renderer, &file, &relative, color_space)?;
        return Some(MaterialTexture {
            texture: texture.texture,
            uv_set: reference.uv_set,
        });
    }
    let key = (path.to_owned(), reference.image, color_space);
    let handle = match cache.model_textures.get(&key) {
        Some(&handle) => handle,
        None => {
            let image = cache.models.get(path)?.images.get(reference.image)?;
            let fingerprint = (texture_fingerprint(image), color_space);
            // The same picture already uploaded from another file (or another image of this
            // one): compared in full, so a fingerprint that happens to match is never trusted.
            let same = cache
                .content_textures
                .get(&fingerprint)
                .and_then(|uploads| {
                    uploads
                        .iter()
                        .find(|((file, index), _)| {
                            cache
                                .models
                                .get(file)
                                .and_then(|model| model.images.get(*index))
                                == Some(image)
                        })
                        .map(|(_, handle)| *handle)
                });
            let handle = match same {
                Some(handle) => handle,
                None => {
                    let options = TextureOptions {
                        color_space,
                        mipmaps: true,
                    };
                    let handle = renderer.upload_texture_data(image, options);
                    cache
                        .content_textures
                        .entry(fingerprint)
                        .or_default()
                        .push(((path.to_owned(), reference.image), handle));
                    handle
                }
            };
            cache.model_textures.insert(key, handle);
            handle
        }
    };
    Some(MaterialTexture {
        texture: handle,
        uv_set: reference.uv_set,
    })
}

/// A fingerprint of a texture's contents: its size, its encoding and every byte, folded eight
/// at a time. Fast enough for a 4K atlas at load (a few milliseconds), and only ever a hint:
/// two textures are shared after their contents compare equal, not before.
fn texture_fingerprint(texture: &ackee_asset::TextureData) -> u64 {
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let mut fold = |bytes: &[u8]| {
        let (words, tail) = bytes.as_chunks::<8>();
        for word in words {
            hash = (hash ^ u64::from_le_bytes(*word)).wrapping_mul(PRIME);
        }
        for &byte in tail {
            hash = (hash ^ u64::from(byte)).wrapping_mul(PRIME);
        }
        hash = (hash ^ bytes.len() as u64).wrapping_mul(PRIME);
    };
    match texture {
        ackee_asset::TextureData::Image(image) => {
            fold(&image.width.to_le_bytes());
            fold(&image.height.to_le_bytes());
            fold(&image.rgba8);
        }
        ackee_asset::TextureData::Cooked(cooked) => {
            fold(&cooked.width.to_le_bytes());
            fold(&cooked.height.to_le_bytes());
            fold(format!("{:?}", cooked.encoding).as_bytes());
            for level in &cooked.levels {
                fold(level);
            }
        }
        // By what the cook recorded of its streamed levels, which are not read to compare
        // them, and by its tail (Phase 28i).
        ackee_asset::TextureData::Streamed(streamed) => {
            fold(&streamed.width.to_le_bytes());
            fold(&streamed.height.to_le_bytes());
            fold(format!("{:?} streamed", streamed.encoding).as_bytes());
            for (hash, size) in &streamed.streamed_levels {
                fold(&hash.to_le_bytes());
                fold(&size.to_le_bytes());
            }
            for level in &streamed.tail {
                fold(level);
            }
        }
    }
    hash
}

/// Loads (once) a model by path, preferring the **proxy** cooked beside a virtual one.
///
/// A virtual model's file is millions of triangles; nothing that asks for it as a mesh wants
/// all of them. Colliders, the light bake, the editor's picking and a GPU that cannot drive
/// itself all want the model at a detail a machine holds, which is what
/// [`ackee_geometry::proxy_name`] names. A model that is not virtual has no proxy and this is
/// the file it always was.
fn load_model<'a>(cache: &'a mut RenderAssetCache, path: &Path) -> Option<&'a ModelData> {
    let proxy = mesh_source(path);
    if proxy != path {
        return load_gltf_into(cache, &proxy);
    }
    load_gltf_into(cache, path)
}

/// Runs `f` over a model's imported data, loading it into the render asset cache once.
///
/// The cloth spawn needs a primitive's *mesh* -- its positions, its `_CLOTH` paint and its skin
/// weights -- which is the one thing in a model that nothing else on the spawn path hands out.
/// It goes through the same cache and the same proxy rule as everything that draws, so a
/// headless world and a windowed one weld the same particles out of the same triangles.
pub(crate) fn with_model<R>(
    world: &mut World,
    path: &Path,
    f: impl FnOnce(&ModelData) -> R,
) -> Option<R> {
    if world.resource::<RenderAssetCache>().is_none() {
        world.insert_resource(RenderAssetCache::default());
    }
    let mut cache = world
        .remove_resource::<RenderAssetCache>()
        .expect("inserted above");
    let out = load_model(&mut cache, path).map(f);
    world.insert_resource(cache);
    out
}

/// [`with_model`] with the model's images read in, for what wants its texels on the CPU (an
/// impostor's colour) rather than the GPU's textures. A model whose images were all inside it
/// is the cache's own; one whose images are files of their own is a copy with them read, and
/// is let go when `f` returns.
pub(crate) fn with_model_images<R>(
    world: &mut World,
    path: &Path,
    f: impl FnOnce(&ModelData) -> R,
) -> Option<R> {
    if world.resource::<RenderAssetCache>().is_none() {
        world.insert_resource(RenderAssetCache::default());
    }
    let mut cache = world
        .remove_resource::<RenderAssetCache>()
        .expect("inserted above");
    let source = load_model(&mut cache, path)
        .is_some()
        .then(|| mesh_source(path));
    let out = source
        .as_deref()
        .and_then(|source| model_with_images(&cache, source))
        .map(|model| f(&model));
    world.insert_resource(cache);
    out
}

/// A cached model with the images its import left in their files read in. Borrowed where it
/// has none; otherwise a copy, since the cache keeps only the placeholders (ADR 0161). An image
/// that cannot be read stays a placeholder, logged.
fn model_with_images<'a>(
    cache: &'a RenderAssetCache,
    path: &Path,
) -> Option<std::borrow::Cow<'a, ModelData>> {
    let model = cache.models.get(path)?;
    let Some(files) = cache.image_files.get(path) else {
        return Some(std::borrow::Cow::Borrowed(model));
    };
    let mut filled = model.clone();
    for (image, file) in filled.images.iter_mut().zip(files) {
        let Some(file) = file else { continue };
        match ackee_asset::load_image(file) {
            Ok(decoded) => *image = ackee_asset::TextureData::Image(decoded),
            Err(error) => ackee_core::log::error!(%error, "cannot load a model's image"),
        }
    }
    Some(std::borrow::Cow::Owned(filled))
}

/// The mesh a model path resolves to: the **proxy** cooked beside a virtual model, or the model
/// itself.
///
/// Everything that wants a virtual model as triangles rather than as clusters goes through
/// here — colliders, the light bake, the editor's picking, a GPU that cannot drive itself — so
/// that none of them loads the millions of triangles the file holds. A model that is not
/// virtual has no proxy and this is the path it was given.
pub fn mesh_source(path: &Path) -> std::path::PathBuf {
    let mut proxy = path.as_os_str().to_owned();
    proxy.push(ackee_geometry::PROXY_SUFFIX);
    let proxy = std::path::PathBuf::from(proxy);
    match ackee_vfs::is_file(&proxy) {
        true => proxy,
        false => path.to_owned(),
    }
}

fn load_gltf_into<'a>(cache: &'a mut RenderAssetCache, path: &Path) -> Option<&'a ModelData> {
    let frame = cache.model_frame;
    if let Some(used) = cache.model_used.get_mut(path) {
        *used = frame;
    }
    if !cache.models.contains_key(path) {
        // A spline that lays a mesh (a road, Phase 51c) is a model too: built from the curve
        // when it is first asked for, cooked or loose alike.
        let decoded = match path.to_string_lossy().ends_with(".spline.ron") {
            true => ackee_terragen::spline::load_model(path)
                .map(|model| (model, Vec::new()))
                .map_err(|reason| ackee_asset::AssetError::Unsupported {
                    path: path.to_owned(),
                    reason,
                }),
            false => ackee_asset::load_gltf_deferred(path),
        };
        store_model(cache, path, decoded);
    }
    cache.models.get(path)
}

/// Keeps a decoded model in the cache (with its skeleton and clips, for a skinned one), or logs
/// why it could not be decoded. False for the latter.
fn store_model(
    cache: &mut RenderAssetCache,
    path: &Path,
    decoded: Result<DeferredModel, ackee_asset::AssetError>,
) -> bool {
    {
        match decoded {
            Ok((model, files)) if !model.primitives.is_empty() => {
                cache.watch(path);
                // Any skinned primitive makes the model a skinned one. A character's first
                // primitive may well be a pair of eyes bound rigidly to a socket.
                if let (Some(skeleton), true) = (
                    &model.skeleton,
                    model.primitives.iter().any(|p| p.mesh.is_skinned()),
                ) {
                    cache.skinned.insert(
                        path.to_owned(),
                        (
                            std::sync::Arc::new(skeleton.clone()),
                            std::sync::Arc::new(model.animations.clone()),
                        ),
                    );
                }
                if files.iter().any(Option::is_some) {
                    cache.image_files.insert(path.to_owned(), files);
                } else {
                    cache.image_files.remove(path);
                }
                cache.models.insert(path.to_owned(), model);
                cache.model_used.insert(path.to_owned(), cache.model_frame);
                true
            }
            Ok(_) => {
                ackee_core::log::error!(path = %path.display(), "glTF has no meshes");
                false
            }
            Err(error) => {
                ackee_core::log::error!(%error, "cannot load glTF");
                false
            }
        }
    }
}

fn render_cache(world: &mut World) -> &mut RenderAssetCache {
    if world.resource::<RenderAssetCache>().is_none() {
        world.insert_resource(RenderAssetCache::default());
    }
    world
        .resource_mut::<RenderAssetCache>()
        .expect("inserted above")
}

/// Whether the cache already has what a preload would decode (Phase 32b).
pub(crate) fn is_cached(world: &World, dependency: &crate::preload::Dependency) -> bool {
    use crate::preload::Dependency;
    let Some(cache) = world.resource::<RenderAssetCache>() else {
        return false;
    };
    match dependency {
        Dependency::Model(path) => cache.models.contains_key(path),
        Dependency::Texture(path, space, downlevel) => {
            cache
                .material_textures
                .contains_key(&(path.clone(), *space))
                || cache
                    .preloaded_textures
                    .contains_key(&(path.clone(), *space, *downlevel))
        }
        Dependency::Image(path) => {
            cache.textures.contains_key(path) || cache.preloaded_images.contains_key(path)
        }
    }
}

/// A model a preload decoded, into the cache as a spawn would have put it. A model the cache
/// already has (a spawn got there first) is left as it is.
pub(crate) fn store_preloaded_model(
    world: &mut World,
    path: &Path,
    decoded: Result<DeferredModel, ackee_asset::AssetError>,
) -> bool {
    let cache = render_cache(world);
    if cache.models.contains_key(path) {
        return true;
    }
    let stored = store_model(cache, path, decoded);
    // Kept until a spawn asks for it, however long that is: what the preload is for.
    if stored {
        cache.model_used.insert(path.to_owned(), u64::MAX);
    }
    stored
}

/// How many frames an imported model stays in the render asset cache after anything last
/// asked for it: a minute at 60 Hz.
pub const MODEL_IDLE_FRAMES: u64 = 3600;
/// How often [`trim_model_cache`] looks, in frames.
pub const MODEL_TRIM_EVERY: u64 = 600;

/// Lets go of the imported models nothing has asked for in [`MODEL_IDLE_FRAMES`] frames
/// (ADR 0161). Every spawn of a model asks for it, so a model stays while its kind keeps
/// arriving; one whose entities came and went is let go, and imported again (from a pack, a
/// few milliseconds) if it comes back. Its GPU meshes and textures are the renderer's and stay.
/// Without it a battle whose bots respawned in new vehicles held every kind it had seen: 100 MB
/// more over six minutes. A model a preload decoded stays until a spawn has asked for it. Runs
/// once a frame; looks every [`MODEL_TRIM_EVERY`].
pub fn trim_model_cache(world: &mut World) {
    let Some(cache) = world.resource_mut::<RenderAssetCache>() else {
        return;
    };
    cache.model_frame += 1;
    let frame = cache.model_frame;
    if !frame.is_multiple_of(MODEL_TRIM_EVERY) {
        return;
    }
    let idle: Vec<PathBuf> = cache
        .models
        .keys()
        .filter(|path| {
            cache.model_used.get(*path).is_none_or(|&used| {
                used != u64::MAX && frame.saturating_sub(used) > MODEL_IDLE_FRAMES
            })
        })
        .cloned()
        .collect();
    for path in idle {
        cache.models.remove(&path);
        cache.image_files.remove(&path);
        cache.model_used.remove(&path);
    }
}

/// The material textures a model's images in files of their own become (ADR 0161), in the
/// colour space a plain material reads each in, for a preload to decode beside the model.
pub(crate) fn model_image_dependencies(
    world: &World,
    model: &ModelData,
    files: &[Option<PathBuf>],
) -> Vec<crate::preload::Dependency> {
    let downlevel = world
        .resource::<Renderer>()
        .is_some_and(|renderer| renderer.caps().tier == ackee_render::Tier::Downlevel);
    let mut dependencies = Vec::new();
    for material in &model.materials {
        for map in MaterialMap::ALL {
            let Some(file) = map
                .model_texture(material)
                .and_then(|reference| files.get(reference.image)?.clone())
            else {
                continue;
            };
            let dependency = crate::preload::Dependency::Texture(
                file,
                map.color_space(MaterialTemplate::Lit),
                downlevel,
            );
            if !dependencies.contains(&dependency) {
                dependencies.push(dependency);
            }
        }
    }
    dependencies
}

/// A material texture a preload decoded, kept until a material uploads it.
pub(crate) fn store_preloaded_texture(
    world: &mut World,
    path: &Path,
    space: ColorSpace,
    downlevel: bool,
    decoded: Result<crate::texture_settings::LoadedTexture, ackee_asset::AssetError>,
) -> bool {
    match decoded {
        Ok(texture) => {
            let cache = render_cache(world);
            if !cache
                .material_textures
                .contains_key(&(path.to_owned(), space))
            {
                cache
                    .preloaded_textures
                    .insert((path.to_owned(), space, downlevel), texture);
            }
            true
        }
        Err(error) => {
            ackee_core::log::error!(%error, "cannot load texture");
            false
        }
    }
}

/// A sprite's or the UI's image a preload decoded, kept until something draws it.
pub(crate) fn store_preloaded_image(
    world: &mut World,
    path: &Path,
    decoded: Result<ackee_asset::ImageData, ackee_asset::AssetError>,
) -> bool {
    match decoded {
        Ok(image) => {
            let cache = render_cache(world);
            if !cache.textures.contains_key(path) {
                cache.preloaded_images.insert(path.to_owned(), image);
            }
            true
        }
        Err(error) => {
            ackee_core::log::error!(%error, "cannot load texture");
            false
        }
    }
}

/// Drops the textures and images preloads decoded that nothing uploaded: what a replaced
/// scene's preloads leave behind.
pub(crate) fn drop_preloaded_textures(world: &mut World) {
    if let Some(cache) = world.resource_mut::<RenderAssetCache>() {
        cache.preloaded_textures.clear();
        cache.preloaded_images.clear();
    }
}

/// The texture files a material names with the colour space each slot reads its file in: what
/// a preload decodes for it.
pub(crate) fn material_texture_spaces(material: &SceneMaterial) -> Vec<(&str, ColorSpace)> {
    MaterialMap::ALL
        .iter()
        .filter_map(|map| {
            map.scene_file(material)
                .map(|file| (file, map.color_space(material.template)))
        })
        .collect()
}

/// Snapshots scene entities (transforms, velocities, script properties) and globals.
pub fn capture_scene(world: &World) -> SceneFile {
    let host = world.resource::<ScriptHost>();
    let physics = world.resource::<Physics>();
    let mut entities: Vec<(Entity, EntityDesc)> = world
        .query_ref::<(Entity, &SceneEntity, &Transform)>()
        .map(|(entity, scene, transform)| {
            let mut desc = scene.source.clone();
            desc.id = world.get::<SceneId>(entity).map(|id| id.0);
            desc.transform = TransformDesc::from_transform(transform);
            if let (Some(body), Some(physics)) = (&mut desc.rigid_body, physics)
                && let Some(velocity) = physics.linear_velocity(entity)
            {
                body.linear_velocity = velocity.to_array();
            }
            crate::gameplay::capture(world, entity, &mut desc);
            crate::destruction::capture(world, entity, &mut desc);
            crate::terrain_trees::capture(world, entity, &mut desc);
            if let Some(host) = host {
                for component in &mut desc.components {
                    let Ok(name) = host.resolve_type(&component.type_name) else {
                        continue;
                    };
                    let fields = host.fields(&name);
                    for (property, value) in host.properties(world, entity, &name) {
                        let Some(field) = fields.iter().find(|f| f.name == property) else {
                            continue;
                        };
                        if field
                            .meta
                            .flags
                            .contains(ackee_reflect::FieldFlags::TRANSIENT)
                        {
                            continue;
                        }
                        let literal =
                            PropertyLiteral::from_value_resolving(&value, &field.ty, &|bits| {
                                let target = Entity::from_bits(bits);
                                world
                                    .is_alive(target)
                                    .then(|| world.get::<SceneId>(target).map(|id| id.0))
                                    .flatten()
                            });
                        match literal {
                            Some(literal) => {
                                component.properties.insert(property, literal);
                            }
                            // A reference to an entity that is gone, say: not the stale
                            // value the entity was spawned with.
                            None => {
                                component.properties.remove(&property);
                            }
                        }
                    }
                }
                // Data components (Phase 26) come and go with systems and commands: a save
                // has the ones the entity has now.
                crate::data_systems::capture_data_components(world, host, entity, &mut desc);
            }
            (entity, desc)
        })
        .collect();
    entities.sort_by_key(|(entity, _)| entity.index());

    // Nest children under their scene parents, in child order.
    let mut by_entity: HashMap<Entity, EntityDesc> = entities.iter().cloned().collect();
    fn nest(
        world: &World,
        entity: Entity,
        by_entity: &mut HashMap<Entity, EntityDesc>,
    ) -> Option<EntityDesc> {
        let mut desc = by_entity.remove(&entity)?;
        for &child in ackee_scene::hierarchy::children(world, entity) {
            if let Some(child_desc) = nest(world, child, by_entity) {
                desc.children.push(child_desc);
            }
        }
        Some(desc)
    }
    let roots: Vec<Entity> = entities
        .iter()
        .map(|(entity, _)| *entity)
        .filter(|&entity| {
            ackee_scene::hierarchy::parent(world, entity)
                .is_none_or(|parent| world.get::<SceneEntity>(parent).is_none())
        })
        .collect();
    let mut entities: Vec<EntityDesc> = roots
        .into_iter()
        .filter_map(|root| nest(world, root, &mut by_entity))
        .collect();
    // Entities a data layer that is off holds back (Phase 77d) are the scene's all the same.
    entities.extend(crate::data_layers::withheld_descs(world));

    SceneFile {
        environment: {
            let mut environment = world
                .resource::<SceneEnvironment>()
                .map(|e| e.0.clone())
                .unwrap_or_default();
            // A save is a scene file, so the weather has to be written as one: the live state
            // rather than the one the scene loaded with, or saving in a storm and loading
            // back would put the player out in the sunshine.
            if let Some(weather) = world.resource::<crate::weather::Weather>() {
                let mut desc = weather.to_desc();
                // And the trenches ploughed through deep snow (Phase 53f), which live in the
                // surface grid rather than the weather.
                desc.deep_snow_save = world
                    .resource::<crate::surface::SurfaceGrid>()
                    .and_then(crate::surface::SurfaceGrid::deep_snow_save)
                    .filter(|save| !save.runs.is_empty());
                environment.weather = Some(desc);
            }
            environment
        },
        globals: world
            .resource::<Globals>()
            .map(|g| g.0.clone())
            .unwrap_or_default(),
        entities,
        added_scenes: world
            .resource::<ackee_scene::AddedScenes>()
            .map(ackee_scene::AddedScenes::to_descs)
            .unwrap_or_default(),
        // A save has the sub-levels that were in the world as added scenes, above.
        sub_levels: Vec::new(),
        // Its entities are where they are relative to the origin as it is now (Phase 55c).
        world_origin: world
            .resource::<crate::world_origin::WorldOrigin>()
            .filter(|origin| origin.moved())
            .map(|origin| origin.offset),
        // Module resources' values (Phase 26).
        resources: crate::data_systems::capture_resources(world),
    }
}

/// A snapshot for comparing runs: globals and named entity positions.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GameReport {
    pub frames: u64,
    pub globals: std::collections::BTreeMap<String, f64>,
    pub positions: std::collections::BTreeMap<String, Vec3>,
    pub sounds: Vec<String>,
    /// A hash of every named ragdoll's bone poses (the exact bits, in bone order), so two runs
    /// with the same ragdoll poses report the same number.
    pub ragdolls: std::collections::BTreeMap<String, u64>,
    /// The achievements gameplay unlocked, the stats it set and the best score it submitted to
    /// each leaderboard (Phase 44b), whatever the platform services' backend said.
    pub achievements: Vec<String>,
    pub stats: std::collections::BTreeMap<String, f64>,
    pub leaderboards: std::collections::BTreeMap<String, i64>,
    /// Each DLC gameplay asked about and the answer, and each store page it opened (the DLC,
    /// and whether into the cart), in order (Phase 44f). Left out of the JSON when there are
    /// none.
    pub dlc: std::collections::BTreeMap<u32, bool>,
    pub store_opens: Vec<(u32, bool)>,
    /// A hash of the final pose of every named entity driven by an animation graph or a rig
    /// (the exact bits of every joint, in skeleton order). A graph, a blend space, a
    /// retargeted clip, a foot on a ramp and a face all end up in this one number, which is
    /// what makes two runs comparable without a picture.
    ///
    /// Hair and cloth get hashes of their own beside this one; they are separate maps rather
    /// than more of this one, so that a change to either can be told from a change to the
    /// skeleton.
    pub poses: std::collections::BTreeMap<String, u64>,
    /// A hash of the guide points of every groom the engine steps, by the name
    /// [`crate::hair::hair_hashes`] gives it: the entity's own where the scene named one, and
    /// the character's name and the groom's file stem for hair on a character's children.
    ///
    /// Only the CPU path is in here. A groom the renderer's compute simulation moves lives on
    /// a GPU and has nothing the engine could hash, which is exactly why a run that wants to
    /// be compared asks for the CPU one.
    pub hair: std::collections::BTreeMap<String, u64>,
    /// A hash of the particles of every garment the engine steps, by the name
    /// [`crate::cloth::cloth_hashes`] gives it: the entity's own where the scene put cloth on
    /// one, and the character's name and the mesh's for a garment a side-car named.
    ///
    /// The CPU path only, for the same reason hair's is.
    pub cloth: std::collections::BTreeMap<String, u64>,
    /// A hash of the whole weather state and the tick it was last advanced on, or `None` in a
    /// scene that has no weather.
    ///
    /// One number rather than a field per field: the weather is one state that moves together,
    /// and a report that listed the cloud cover beside the wind speed would compare no better
    /// and read a great deal worse. `None` is not zero and is left out of the JSON entirely --
    /// every report written before Phase 21 has to go on comparing byte for byte.
    pub weather: Option<u64>,
    /// A hash of the surface grid's window and every cell's wetness, snow and track, or
    /// `None` in a scene that has no weather (and so no grid).
    ///
    /// Beside the weather's rather than folded into it: the weather is one global state and
    /// the grid is a quarter of a million numbers derived from it and from where the camera
    /// has been, and a parity failure that says which of the two moved is worth two fields.
    /// Left out of the JSON when absent, on the same terms.
    pub surface: Option<u64>,
    /// A hash of every named vehicle (Phase 46a): its chassis body's exact pose and velocities
    /// and its own state, gear, revs, steering and each wheel's length and turn. A replayed
    /// drive is held to this as tightly as the physics steps it. Left out of the JSON when no
    /// entity is a vehicle.
    pub vehicles: std::collections::BTreeMap<String, u64>,
    /// Where the world's origin had moved to (Phase 55c): the positions above are relative to
    /// it, so a run far from the origin reports what a run at it does and says how far it
    /// went. Left out of the JSON while the origin has not moved.
    pub world_origin: Option<[f64; 3]>,
    /// A hash of the 2D simulation (Phase 58b): every 2D body's exact pose and velocities, in
    /// entity order. Left out of the JSON in a scene without 2D physics.
    pub physics_2d: Option<u64>,
    /// A hash of every named tilemap's cells (Phase 58a), so tiles gameplay changed compare
    /// too. Left out of the JSON when no entity has a tilemap.
    pub tilemaps: std::collections::BTreeMap<String, u64>,
    /// Every caption shown (Phase 59e), `Speaker: line`, in order. Left out of the JSON when
    /// none was.
    pub captions: Vec<String>,
    /// A hash of every named destructible (Phase 62b): its fracture state and the pose of the
    /// body each piece is on, to the bit. Left out of the JSON when there are none.
    pub destruction: std::collections::BTreeMap<String, u64>,
    /// A hash of every named soft body's particles (Phase 62c). Left out of the JSON when there
    /// are none.
    pub soft_bodies: std::collections::BTreeMap<String, u64>,
    /// A hash of every named crowd's members: their clips, times and places (Phase 63b). Left
    /// out of the JSON when there are none.
    pub crowds: std::collections::BTreeMap<String, u64>,
    /// A hash of every named crowd that walks (Phase 67): its agents' places and velocities, to
    /// the bit, as the step left them. Left out of the JSON when there are none.
    pub crowd_sims: std::collections::BTreeMap<String, u64>,
    /// Each synth gameplay started, rendered offline from its start to the run's end and
    /// hashed (Phase 64): `"<handle> <path>"` to the hash. Left out of the JSON when there are
    /// none.
    pub synths: std::collections::BTreeMap<String, u64>,
    /// Each playing sequence's time and the numbers its property tracks key, as they stand
    /// (Phase 42, [`crate::sequences::report`]), so a frame caught mid-sequence compares by
    /// its values. Left out of the JSON while no sequence plays.
    pub sequences: std::collections::BTreeMap<String, f64>,
    /// Every named particle emitter's live particles, its sub-emitters' with them: how many,
    /// and a hash of each one's number, age, place and velocity to the bit (Phase 41). What the
    /// CPU simulates on every tier, so the parity runs cover effects. Left out of the JSON when
    /// no named emitter has anything alive.
    pub particles: std::collections::BTreeMap<String, (u32, u64)>,
}

/// Every named emitter's live particles and their hash, for [`GameReport::particles`]. Emitters
/// sharing a name are taken together, in entity order.
pub fn particle_states(world: &World) -> std::collections::BTreeMap<String, (u32, u64)> {
    let mut emitters: Vec<(u64, String, &ParticleEmitter)> = world
        .query_ref::<(Entity, &Name, &ParticleEmitter)>()
        .map(|(entity, name, emitter)| (entity.to_bits(), name.0.clone(), emitter))
        .collect();
    emitters.sort_by_key(|(entity, ..)| *entity);
    let mut out: std::collections::BTreeMap<String, (u32, u64)> = Default::default();
    for (_, name, root) in emitters {
        let (count, hash) = out.entry(name).or_insert((0, PARTICLE_HASH_SEED));
        fold_particles(root, count, hash);
    }
    out.retain(|_, (count, _)| *count > 0);
    out
}

/// Where a particle hash starts: 64-bit FNV-1a's offset basis.
const PARTICLE_HASH_SEED: u64 = 0xcbf2_9ce4_8422_2325;

/// One emitter's live particles and their hash, its sub-emitters' with them, as
/// [`particle_states`] counts and hashes a named emitter (ABI 1.49's `particle_count` and
/// `particle_state_hash`).
pub fn particle_state(root: &ParticleEmitter) -> (u32, u64) {
    let (mut count, mut hash) = (0, PARTICLE_HASH_SEED);
    fold_particles(root, &mut count, &mut hash);
    (count, hash)
}

/// Adds an emitter's particles, and its sub-emitters', to a count and a hash: each one's
/// number, age, place and velocity to the bit, and whether it stuck.
fn fold_particles(root: &ParticleEmitter, count: &mut u32, hash: &mut u64) {
    for emitter in root.with_children() {
        for p in &emitter.particles {
            let at = emitter.position_of(p);
            let velocity = emitter.velocity_of(p);
            let words = [
                p.id,
                p.age.to_bits(),
                at.x.to_bits(),
                at.y.to_bits(),
                at.z.to_bits(),
                velocity.x.to_bits(),
                velocity.y.to_bits(),
                velocity.z.to_bits(),
                u32::from(p.stuck),
            ];
            for word in words {
                *hash = (*hash ^ u64::from(word)).wrapping_mul(0x0100_0000_01b3);
            }
            *count += 1;
        }
    }
}

impl GameReport {
    pub fn capture(world: &World) -> Self {
        let root = world
            .resource::<GameAssets>()
            .map(|a| a.root.clone())
            .unwrap_or_default();
        Self {
            frames: world.resource::<Time>().map_or(0, Time::frame),
            globals: world
                .resource::<Globals>()
                .map(|g| g.0.clone())
                .unwrap_or_default(),
            positions: world
                .query_ref::<(&Name, &Transform, &SceneEntity)>()
                .map(|(name, t, _)| (name.0.clone(), t.translation))
                .collect(),
            achievements: world
                .resource::<crate::platform_services::Services>()
                .map(|s| s.unlocked.iter().cloned().collect())
                .unwrap_or_default(),
            stats: world
                .resource::<crate::platform_services::Services>()
                .map(|s| s.stats.clone())
                .unwrap_or_default(),
            leaderboards: world
                .resource::<crate::platform_services::Services>()
                .map(|s| s.scores.clone())
                .unwrap_or_default(),
            dlc: world
                .resource::<crate::platform_services::Services>()
                .map(|s| s.dlc.clone())
                .unwrap_or_default(),
            store_opens: world
                .resource::<crate::platform_services::Services>()
                .map(|s| s.store_opens.clone())
                .unwrap_or_default(),
            ragdolls: world
                .query_ref::<(&Name, &Ragdoll)>()
                .map(|(name, ragdoll)| (name.0.clone(), bone_pose_hash(ragdoll)))
                .collect(),
            poses: world
                .query_ref::<(Entity, &Name, &Animator)>()
                .filter(|(entity, _, _)| {
                    world.has::<crate::animation_graph::AnimationGraph>(*entity)
                        || world.has::<crate::rigs::CharacterRig>(*entity)
                })
                .map(|(_, name, animator)| (name.0.clone(), joint_pose_hash(animator)))
                .collect(),
            hair: crate::hair::hair_hashes(world),
            cloth: crate::cloth::cloth_hashes(world),
            weather: world
                .resource::<crate::weather::Weather>()
                .map(crate::weather::Weather::hash),
            surface: world
                .resource::<crate::surface::SurfaceGrid>()
                .map(crate::surface::SurfaceGrid::hash),
            vehicles: world
                .resource::<ackee_physics::Physics>()
                .map(|physics| {
                    world
                        .query_ref::<(Entity, &Name, &ackee_physics::Vehicle)>()
                        .filter_map(|(entity, name, _)| {
                            Some((name.0.clone(), physics.vehicle_hash(entity)?))
                        })
                        .collect()
                })
                .unwrap_or_default(),
            // The one-shots as they have always been printed, then the loop, fade and bus
            // lines. In that order rather than in time order, because a run without loops must
            // write exactly the bytes it wrote before loops existed, and this way it does:
            // there is nothing to append.
            sounds: world
                .resource::<Audio>()
                .map(|a| {
                    let one_shots = a.played().iter().map(|s| {
                        s.path
                            .strip_prefix(&root)
                            .unwrap_or(&s.path)
                            .to_string_lossy()
                            .replace('\\', "/")
                    });
                    one_shots.chain(a.event_lines(&root)).collect()
                })
                .unwrap_or_default(),
            world_origin: world
                .resource::<crate::world_origin::WorldOrigin>()
                .filter(|origin| origin.moved())
                .map(|origin| origin.offset),
            physics_2d: world
                .resource::<crate::two_d::Physics2d>()
                .map(crate::two_d::Physics2d::world_hash),
            tilemaps: world
                .query_ref::<(&Name, &crate::two_d::Tilemap2d)>()
                .map(|(name, map)| (name.0.clone(), map.map.hash()))
                .collect(),
            captions: world
                .resource::<crate::accessibility::Captions>()
                .map(|c| c.shown.clone())
                .unwrap_or_default(),
            destruction: crate::destruction::destruction_hashes(world),
            soft_bodies: crate::soft_bodies::soft_body_hashes(world),
            crowds: crate::render_extras::crowd_hashes(world),
            crowd_sims: crate::crowds::crowd_sim_hashes(world),
            synths: crate::synths::synth_hashes(world),
            sequences: crate::sequences::report(world, &root),
            particles: particle_states(world),
        }
    }

    /// Serializes as simple JSON (no dependencies needed to read it).
    pub fn to_json(&self) -> String {
        let globals: Vec<String> = self
            .globals
            .iter()
            .map(|(k, v)| format!("    {k:?}: {v}"))
            .collect();
        let positions: Vec<String> = self
            .positions
            .iter()
            .map(|(k, v)| format!("    {k:?}: [{}, {}, {}]", v.x, v.y, v.z))
            .collect();
        let sounds: Vec<String> = self.sounds.iter().map(|s| format!("{s:?}")).collect();
        // Ragdolls, poses, hair and cloth only appear when there are any, so older reports read
        // the same and a scene with none of them writes exactly the bytes it always did.
        let hashes = |name: &str, map: &std::collections::BTreeMap<String, u64>| {
            if map.is_empty() {
                return String::new();
            }
            let entries: Vec<String> = map.iter().map(|(k, v)| format!("    {k:?}: {v}")).collect();
            format!(",\n  \"{name}\": {{\n{}\n  }}", entries.join(",\n"))
        };
        let ragdolls = hashes("ragdolls", &self.ragdolls);
        let poses = hashes("poses", &self.poses);
        let hair = hashes("hair", &self.hair);
        let cloth = hashes("cloth", &self.cloth);
        let vehicles = hashes("vehicles", &self.vehicles);
        // And the weather, on the same terms: a scene without any writes the bytes it always
        // did, which is what makes every parity report from before Phase 21 still compare.
        let weather = self
            .weather
            .map_or_else(String::new, |hash| format!(",\n  \"weather\": {hash}"));
        let surface = self
            .surface
            .map_or_else(String::new, |hash| format!(",\n  \"surface\": {hash}"));
        // And what gameplay asked of the platform services (Phase 44b), on the same terms.
        let achievements = match self.achievements.is_empty() {
            true => String::new(),
            false => {
                let names: Vec<String> =
                    self.achievements.iter().map(|a| format!("{a:?}")).collect();
                format!(",\n  \"achievements\": [{}]", names.join(", "))
            }
        };
        let numbers = |name: &str, entries: Vec<String>| match entries.is_empty() {
            true => String::new(),
            false => format!(",\n  \"{name}\": {{\n{}\n  }}", entries.join(",\n")),
        };
        let stats = numbers(
            "stats",
            self.stats
                .iter()
                .map(|(k, v)| format!("    {k:?}: {v}"))
                .collect(),
        );
        let leaderboards = numbers(
            "leaderboards",
            self.leaderboards
                .iter()
                .map(|(k, v)| format!("    {k:?}: {v}"))
                .collect(),
        );
        // And DLC (Phase 44f), on the same terms: `"dlc": { "1001": true }` and
        // `"store": ["1002 cart"]`.
        let dlc = numbers(
            "dlc",
            self.dlc
                .iter()
                .map(|(id, owned)| format!("    \"{id}\": {owned}"))
                .collect(),
        );
        let store = match self.store_opens.is_empty() {
            true => String::new(),
            false => {
                let opens: Vec<String> = self
                    .store_opens
                    .iter()
                    .map(|(id, cart)| match cart {
                        true => format!("\"{id} cart\""),
                        false => format!("\"{id}\""),
                    })
                    .collect();
                format!(",\n  \"store\": [{}]", opens.join(", "))
            }
        };
        // And where the origin had moved to (Phase 55c), on the same terms.
        let world_origin = self.world_origin.map_or_else(String::new, |[x, y, z]| {
            format!(",\n  \"world_origin\": [{x}, {y}, {z}]")
        });
        // And 2D (Phase 58), on the same terms.
        let physics_2d = self
            .physics_2d
            .map_or_else(String::new, |hash| format!(",\n  \"physics_2d\": {hash}"));
        let tilemaps = numbers(
            "tilemaps",
            self.tilemaps
                .iter()
                .map(|(k, v)| format!("    {k:?}: {v}"))
                .collect(),
        );
        // And the captions shown (Phase 59e), on the same terms.
        let captions = match self.captions.is_empty() {
            true => String::new(),
            false => {
                let lines: Vec<String> = self.captions.iter().map(|c| format!("{c:?}")).collect();
                format!(",\n  \"captions\": [{}]", lines.join(", "))
            }
        };
        // And destruction and soft bodies (Phase 62), on the same terms.
        let destruction = hashes("destruction", &self.destruction);
        let soft_bodies = hashes("soft_bodies", &self.soft_bodies);
        // And crowds (Phase 63b).
        let crowds = hashes("crowds", &self.crowds);
        let crowd_sims = hashes("crowd_sims", &self.crowd_sims);
        // And synths (Phase 64).
        let synths = hashes("synths", &self.synths);
        // And particles (Phase 41): how many each named emitter has alive, and their hash.
        let particles = match self.particles.is_empty() {
            true => String::new(),
            false => {
                let entries: Vec<String> = self
                    .particles
                    .iter()
                    .map(|(k, (count, hash))| format!("    {k:?}: [{count}, {hash}]"))
                    .collect();
                format!(",\n  \"particles\": {{\n{}\n  }}", entries.join(",\n"))
            }
        };
        // And the sequences playing (Phase 42), on the same terms.
        let sequences = numbers(
            "sequences",
            self.sequences
                .iter()
                .map(|(k, v)| format!("    {k:?}: {v}"))
                .collect(),
        );
        format!(
            "{{\n  \"frames\": {},\n  \"globals\": {{\n{}\n  }},\n  \"positions\": {{\n{}\n  }},\n  \"sounds\": [{}]{}{}{}{}{}{}{}{}{}{}{}{}{}{}{}{}{}{}{}{}{}{}{}\n}}\n",
            self.frames,
            globals.join(",\n"),
            positions.join(",\n"),
            sounds.join(", "),
            ragdolls,
            poses,
            hair,
            cloth,
            weather,
            surface,
            achievements,
            stats,
            leaderboards,
            dlc,
            store,
            vehicles,
            world_origin,
            physics_2d,
            tilemaps,
            captions,
            destruction,
            soft_bodies,
            crowds,
            crowd_sims,
            synths,
            sequences,
            particles
        )
    }
}

/// `ty` with entity references replaced by 64-bit integers, to tell a literal that only
/// needs its targets from one of the wrong shape.
fn strip_entities(ty: &ackee_reflect::TypeDesc) -> ackee_reflect::TypeDesc {
    use ackee_reflect::TypeDesc as T;
    match ty {
        T::Entity => T::U64,
        T::Array(element) => T::Array(Box::new(strip_entities(element))),
        T::FixedArray(element, count) => T::FixedArray(Box::new(strip_entities(element)), *count),
        T::Struct(desc) => {
            let mut desc = (**desc).clone();
            for field in &mut desc.fields {
                field.ty = strip_entities(&field.ty);
            }
            T::Struct(std::sync::Arc::new(desc))
        }
        other => other.clone(),
    }
}

#[cfg(test)]
mod player_settings_file_tests {
    use super::{
        device_settings_path, player_settings_sibling, read_player_settings, write_player_settings,
        write_settings_file,
    };

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ackee_player_settings_{name}_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("saves").join("player_settings.ron")
    }

    fn settings(values: &[(&str, f64)]) -> ackee_scene::PlayerSettings {
        ackee_scene::PlayerSettings {
            values: values
                .iter()
                .map(|(name, value)| ((*name).to_owned(), *value))
                .collect(),
            dirty: false,
        }
    }

    fn text(value: f64) -> String {
        settings(&[("game.leaves", value)]).to_text()
    }

    #[test]
    fn a_write_is_whole_and_leaves_no_temp() {
        let path = scratch("whole");
        write_settings_file(&path, &text(3.0)).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text(3.0));
        assert!(!player_settings_sibling(&path, ".tmp").exists());
        // Over a file that is there, and over a `.tmp` a crash left.
        std::fs::write(player_settings_sibling(&path, ".tmp"), "half a fi").unwrap();
        write_settings_file(&path, &text(4.0)).unwrap();
        assert_eq!(read_player_settings(&path).values["game.leaves"], 4.0);
        assert!(!player_settings_sibling(&path, ".tmp").exists());
    }

    #[test]
    fn a_crash_before_the_rename_keeps_the_old_file() {
        let path = scratch("crash");
        write_settings_file(&path, &text(3.0)).unwrap();
        // What a write killed part way leaves: the old file, and half a `.tmp`.
        std::fs::write(player_settings_sibling(&path, ".tmp"), &text(9.0)[..5]).unwrap();
        let read = read_player_settings(&path);
        assert_eq!(read.values["game.leaves"], 3.0);
        assert!(!read.dirty);
    }

    #[test]
    fn a_damaged_file_gives_way_to_the_backup() {
        let path = scratch("backup");
        write_settings_file(&path, &text(3.0)).unwrap();
        // A start that reads the file whole keeps it as the backup.
        assert_eq!(read_player_settings(&path).values["game.leaves"], 3.0);
        assert_eq!(
            std::fs::read_to_string(player_settings_sibling(&path, ".bak")).unwrap(),
            text(3.0)
        );
        // Cut short, or emptied: the backup is read, and marked to be written back.
        for damaged in ["(\"game.leav", ""] {
            std::fs::write(&path, damaged).unwrap();
            let read = read_player_settings(&path);
            assert_eq!(read.values["game.leaves"], 3.0);
            assert!(read.dirty);
        }
        // With no backup either, defaults; and a damaged file never replaces a good backup.
        std::fs::remove_file(player_settings_sibling(&path, ".bak")).unwrap();
        assert!(read_player_settings(&path).values.is_empty());
        assert!(!player_settings_sibling(&path, ".bak").exists());
    }

    #[test]
    fn no_file_is_a_first_run_even_beside_a_backup() {
        let path = scratch("first_run");
        write_settings_file(&path, &text(3.0)).unwrap();
        read_player_settings(&path);
        std::fs::remove_file(&path).unwrap();
        let read = read_player_settings(&path);
        assert!(read.values.is_empty());
        assert!(!read.dirty);
    }

    #[test]
    fn device_settings_are_kept_in_their_own_file() {
        let path = scratch("device");
        let device = device_settings_path(&path);
        let all = settings(&[
            ("game.leaves", 3.0),
            ("scalability.render_scale", 0.5),
            ("device.game.window", 2.0),
            (ackee_render::backend::BACKEND_SETTING, 1.0),
        ]);
        write_player_settings(&path, &all).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            text(3.0),
            "what a cloud syncs has the player's settings alone"
        );
        let read = read_player_settings(&path);
        assert_eq!(read.values, all.values, "and both files read back as one");
        assert!(!read.dirty);

        // Another machine's file arrives from the cloud: its progress is taken, and device
        // settings in it (a file from before the split) are not.
        let theirs = settings(&[("game.leaves", 7.0), ("scalability.render_scale", 1.0)]);
        write_settings_file(&path, &theirs.to_text()).unwrap();
        let read = read_player_settings(&path);
        assert_eq!(read.values["game.leaves"], 7.0);
        assert_eq!(read.values["scalability.render_scale"], 0.5);
        assert_eq!(read.values["device.game.window"], 2.0);
        assert!(
            read.dirty,
            "the strays are written out of the player's file"
        );
        write_player_settings(&path, &read).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text(7.0));

        // A write that changes no device setting leaves the device file alone.
        let before = std::fs::metadata(&device).unwrap().modified().unwrap();
        let mut more = read.clone();
        more.values.insert("game.leaves".into(), 8.0);
        write_player_settings(&path, &more).unwrap();
        assert_eq!(
            std::fs::metadata(&device).unwrap().modified().unwrap(),
            before
        );
        assert!(!player_settings_sibling(&device, ".tmp").exists());
    }

    #[test]
    fn a_file_from_before_the_split_keeps_its_device_settings_once() {
        let path = scratch("migrate");
        let old = settings(&[("game.leaves", 3.0), ("scalability.render_scale", 0.5)]);
        write_settings_file(&path, &old.to_text()).unwrap();
        let read = read_player_settings(&path);
        assert_eq!(read.values, old.values);
        assert!(read.dirty, "to be split at the end of the first frame");
        write_player_settings(&path, &read).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text(3.0));
        assert!(device_settings_path(&path).exists());
        // No device settings and no device file: none is made.
        let plain = scratch("plain");
        write_player_settings(&plain, &settings(&[("game.leaves", 1.0)])).unwrap();
        assert!(!device_settings_path(&plain).exists());
    }
}
