//! Transforms and the transform hierarchy, and scene/prefab serialization.
//!
//! Provides [`Transform`], parenting ([`hierarchy`]), [`Name`], and the scene/prefab
//! file format ([`mod@format`]). Spawning scenes into a world lives in `ackee_engine`, which
//! knows every subsystem.

pub mod added;
pub mod ai;
pub mod assembly;
pub mod building;
pub mod character;
pub mod deformable;
pub mod destruction;
pub mod far_field;
pub mod foliage_paint;
pub mod format;
pub mod gameplay;
pub mod hierarchy;
pub mod ids;
pub mod level_design;
pub mod livery;
pub mod locale_format;
pub mod navigation;
pub mod night;
pub mod preload;
pub mod reflected;
pub mod render_extras;
pub mod rich_text;
pub mod road_network;
pub mod rules_file;
pub mod save_records;
pub mod save_slot;
pub mod sky_presets;
pub mod strings;
pub mod strings_exchange;
pub mod texture_settings;
pub mod traffic;
pub mod ui;
pub mod ui_layout;
pub mod vehicle;
pub mod vehicle_dynamics;
pub mod volume;
pub mod water;
pub mod weather;
pub mod weather_map;
pub mod world_edits;
pub mod world_origin;

use ackee_core::math::{Mat4, Quat, Vec3};
use ackee_ecs::Component;

pub use added::{AddedScene, AddedScenes};
pub use hierarchy::{Children, GlobalTransform, Interpolated, Parent};
pub use ids::{EntityMap, SceneId};
pub use preload::{AssetPreloads, PreloadState};
pub use reflected::{EngineComponent, EngineComponents};

/// Position, rotation and scale of an entity, relative to its [`Parent`] (or to the
/// world when it has none).
///
/// `repr(C)` (Phase 26): a module system's query hands its column across the C ABI as an array
/// of `AckeeTransformData`, so the layout is pinned. glam's `Quat` is 16-byte aligned, so C's
/// rules put four bytes of padding after the translation and four after the scale: 48 bytes,
/// with the rotation at 16 and the scale at 32, which is what the layout had before it was
/// pinned and what [`TRANSFORM_HAS_C_LAYOUT`] says it has. Where glam's `Quat` is four plain
/// floats the struct is 40 bytes with the rotation at 12: on wasm32 without `simd128`, and in
/// a `deterministic` build, whose physics switches glam's SIMD off. The script host gives a
/// module system no `Transform` column there, since the column would not be the C struct.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform {
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

/// Whether this build lays [`Transform`] out as `AckeeTransformData` is: 48 bytes aligned to 16,
/// the rotation at 16 and the scale at 32. True wherever glam's `Quat` is a SIMD vector, which
/// is every build a game ships from today; false on wasm32 without `simd128` and in a
/// `deterministic` build.
pub const TRANSFORM_HAS_C_LAYOUT: bool = size_of::<Transform>() == 48
    && align_of::<Transform>() == 16
    && std::mem::offset_of!(Transform, rotation) == 16
    && std::mem::offset_of!(Transform, scale) == 32;

const _: () = {
    assert!(std::mem::offset_of!(Transform, translation) == 0);
    // One of the two layouts glam's `Quat` gives, and never a third.
    assert!(
        TRANSFORM_HAS_C_LAYOUT
            || (size_of::<Transform>() == 40
                && std::mem::offset_of!(Transform, rotation) == 12
                && std::mem::offset_of!(Transform, scale) == 28)
    );
};

impl Component for Transform {}

/// A human-readable entity name, used to find entities from gameplay code and in saves.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Name(pub String);

impl Component for Name {}

/// Marks entities that belong to the loaded scene (and are saved and cleared with it).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SceneEntity {
    /// The fully resolved description the entity was spawned from.
    pub source: format::EntityDesc,
}

impl Component for SceneEntity {}

/// The prefab an entity was instantiated from while playing (relative to the asset
/// directory), so a server can tell clients to spawn the same thing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrefabSource(pub String);

impl Component for PrefabSource {}

/// Named numbers shared by gameplay code (score, collected items, ...), saved with the game.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Globals(pub std::collections::BTreeMap<String, f64>);

/// A scene change in progress (Phase 43d; the engine's `scene_change` module runs it). A world
/// resource, there from the frame the change was asked for in until the scene is replaced.
#[derive(Debug, Clone, PartialEq)]
pub struct SceneChange {
    /// The scene coming, relative to the asset directory.
    pub path: String,
    /// How far it got, 0 to 1; never less than on the frame before.
    pub progress: f32,
    /// Frames it has been loading for, counting this one.
    pub frames: u32,
    /// The scene is replaced at the end of this frame.
    pub swapping: bool,
}

/// Work requested by gameplay code, applied by the engine at the end of the frame.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EngineRequests {
    /// Sound files (relative to the asset directory) and linear volumes.
    pub sounds: Vec<(String, f32)>,
    pub status_text: Option<String>,
    /// Prefabs (relative to the asset directory) to instantiate on already-spawned entities.
    pub prefabs: Vec<PrefabRequest>,
    pub save: Option<String>,
    pub load: Option<String>,
    /// Particle bursts: entity and particle count.
    pub particle_bursts: Vec<(ackee_ecs::Entity, u32)>,
    /// Put the startup scene back as it was (ABI 1.13). A load, if one was asked for in the
    /// same frame, comes after it and wins.
    pub reload: bool,
    /// Replace the scene with this file, relative to the asset directory (ABI 1.16). It
    /// becomes the scene a later `reload` puts back. It comes after a `reload` asked for in
    /// the same frame and before a `load`.
    pub load_scene: Option<String>,
    /// Replace the scene with this file once it has preloaded, the scene before it running on
    /// (and drawing its loading screen) until then (Phase 43d). See `ackee_engine::scene_change`.
    pub change_scene: Option<String>,
    /// Loops, fades and bus volumes, in the order they were asked for.
    ///
    /// One-shots stay in `sounds`, which is older than this and is what the game report's
    /// sound lines are made of; these are applied after them.
    pub audio: Vec<AudioRequest>,
    /// Changes to the sky (ABI 1.33), in the order they were asked for.
    pub sky: Vec<SkyRequest>,
    /// Move the world so its origin is here, absolute metres (ABI 1.38's
    /// `world_origin_rebase`): gameplay's own rebase, for a teleport across a large world.
    pub world_origin: Option<[f64; 3]>,
}

/// A change to the sky asked for by gameplay (Phase 50h), applied by the engine at the end of
/// the frame. Paths are relative to the asset directory; `None` is no sky.
#[derive(Debug, Clone, PartialEq)]
pub enum SkyRequest {
    Set(Option<String>),
    Blend(Option<String>, f32),
    /// Degrees around +Y.
    Rotation(f32),
    /// Stops over the scene's `sky_intensity`.
    Exposure(f32),
    /// How much of the scene's sky image is shown under the computed sky, 0 to 1 (ABI 1.49).
    ImageWeight(f32),
    /// The night over the computed sky (ABI 1.49): the Milky Way's brightness, 0 to 4, and
    /// whether the moon is lit by its phase.
    Night {
        milky_way: f32,
        moon_phase: bool,
    },
}

/// The directory the game's save slots are in (`ackee_scene::save_slot::slot_path` names a
/// slot's file there). The engine inserts it at startup; ABI 1.49's `save_delete` reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveDir(pub std::path::PathBuf);

/// The directory asset paths are relative to. The engine inserts it at startup; ABI 1.62's
/// `terrain_import_heightmap` reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetRoot(pub std::path::PathBuf);

/// A change to what is playing, asked for by gameplay and applied by the engine at the end of
/// the frame (Phase 21).
///
/// The handle is `ackee_audio::SoundHandle`'s number and the bus is `ackee_audio::Bus`'s index,
/// rather than the types themselves, so that asking for a sound does not put the audio crate
/// (and with it kira and cpal) behind everything that builds a scene. The engine turns them
/// back into the real types when it applies the request.
///
/// The handle is allocated when the request is made, not when it is applied, so gameplay has
/// the id to change the loop with in the same call it started the loop in.
#[derive(Debug, Clone, PartialEq)]
pub enum AudioRequest {
    /// Start a sound looping over its whole length. The path is relative to the asset
    /// directory, as `sounds`' are.
    Loop {
        handle: u32,
        bus: u8,
        path: String,
        volume: f32,
    },
    /// Fire a one-shot on a bus other than the default.
    OneShot { bus: u8, path: String, volume: f32 },
    /// Set a loop's volume at once.
    Volume { handle: u32, volume: f32 },
    /// Set a loop's playback rate (1.0 is the file's own pitch).
    Pitch { handle: u32, rate: f32 },
    /// Send a loop's volume towards a target over a time in seconds.
    Fade {
        handle: u32,
        volume: f32,
        seconds: f32,
    },
    /// Stop a loop, fading out over `seconds` first (0 for at once).
    Stop { handle: u32, seconds: f32 },
    /// Set a bus's volume.
    BusVolume { bus: u8, volume: f32 },
    /// Send a bus's reverb towards new settings over a time, overriding whatever the scene's
    /// reverb zones give it until [`AudioRequest::ClearBusReverb`] (ABI 1.19).
    BusReverb {
        bus: u8,
        mix: f32,
        feedback: f32,
        damping: f32,
        pre_delay: f32,
        seconds: f32,
    },
    /// Hand a bus's reverb back to the scene's reverb zones, easing to what they give it over
    /// a time.
    ClearBusReverb { bus: u8, seconds: f32 },
    /// Play a sound at a point, heard from the active camera (ABI 1.22): a one-shot, or a loop
    /// stopped like any other. `rolloff` is `ackee_audio::Rolloff`'s index.
    PlayAt {
        handle: u32,
        bus: u8,
        path: String,
        position: [f32; 3],
        volume: f32,
        min_distance: f32,
        max_distance: f32,
        rolloff: u8,
        looping: bool,
    },
    /// Make a positional sound follow an entity from the end of this frame (ABI 1.22).
    Attach {
        handle: u32,
        entity: ackee_ecs::Entity,
    },
    /// Send a bus's filters towards new settings over a time (Phase 40a).
    BusFilter {
        bus: u8,
        filter: FilterRequest,
        seconds: f32,
    },
    /// Send a loop's or a positional sound's own filters towards new settings.
    VoiceFilter {
        handle: u32,
        filter: FilterRequest,
        seconds: f32,
    },
    /// Send one of a bus's three EQ bands (0 the low shelf, 1 the peak, 2 the high shelf)
    /// towards a frequency, a gain in decibels and a Q over a time, leaving its cutoffs and its
    /// other bands as they are (Phase 40a).
    BusEq {
        bus: u8,
        band: u8,
        eq: [f32; 3],
        seconds: f32,
    },
    /// The same for a loop's or a positional sound's own filters.
    VoiceEq {
        handle: u32,
        band: u8,
        eq: [f32; 3],
        seconds: f32,
    },
    /// Send a snapshot of the project's towards a weight over a time.
    Snapshot {
        name: String,
        weight: f32,
        seconds: f32,
    },
    /// Play a `*.music.ron` track on `quantize` (0 now, 1 the next beat, 2 the next bar) of
    /// the one playing, fading that one out over `fade` seconds (Phase 40e).
    MusicPlay {
        path: String,
        quantize: u8,
        fade: f32,
    },
    /// Play a one-shot on a beat or bar of the music.
    MusicStinger {
        path: String,
        quantize: u8,
        volume: f32,
    },
    /// Send the music's intensity towards a value over a time.
    MusicIntensity { value: f32, seconds: f32 },
    /// Fade the music out, from a beat or bar.
    MusicStop { quantize: u8, fade: f32 },
    /// Play a voice of a sound container (Phase 40d): `path` is the `*.sound.ron` asset,
    /// relative to the asset directory; at a point for a positional one.
    Container {
        handle: u32,
        path: String,
        position: Option<[f32; 3]>,
        volume: f32,
    },
    /// Set a value control bus (Phase 83e, ABI 1.51's `audio_control_set`).
    ControlSet { name: String, value: f32 },
    /// Open or close an envelope control bus's gate (Phase 83e).
    ControlGate { name: String, on: bool },
    /// Play a sound on the music's next beat or bar (`quantize` as [`AudioRequest::MusicPlay`]'s),
    /// at once with no music (Phase 83e).
    Quantized {
        handle: u32,
        bus: u8,
        path: String,
        volume: f32,
        quantize: u8,
    },
    /// Give a positional sound a shape (Phase 83c).
    Shape {
        handle: u32,
        shape: SoundShapeRequest,
    },
    /// Binaural sound for headphones on or off (Phase 83c); the player's setting is written
    /// when the request is made.
    Hrtf(bool),
    /// Post a middleware event (Phase 83d), on an entity the engine then places as a
    /// middleware object every frame. `id` is the engine's own number for it
    /// ([`MiddlewareIds`]), which [`AudioRequest::MiddlewareStop`] names; nothing middleware
    /// does is in the game report.
    MiddlewarePost {
        id: u32,
        event: String,
        entity: Option<ackee_ecs::Entity>,
    },
    /// Stop a posted middleware event, fading over `fade` seconds.
    MiddlewareStop { id: u32, fade: f32 },
    /// Set a middleware parameter (FMOD) or RTPC (Wwise), on an entity or globally.
    MiddlewareParameter {
        name: String,
        value: f32,
        entity: Option<ackee_ecs::Entity>,
    },
}

/// What a positional sound comes from in a request: `ackee_audio::SourceShape` without the
/// dependency. Rotations are quaternions `[x, y, z, w]`; angles are degrees.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SoundShapeRequest {
    Point,
    Sphere {
        radius: f32,
    },
    Box {
        half_extents: [f32; 3],
        rotation: [f32; 4],
    },
    Capsule {
        radius: f32,
        half_height: f32,
        rotation: [f32; 4],
    },
    Cone {
        forward: [f32; 3],
        inner: f32,
        outer: f32,
        outer_gain: f32,
    },
}

/// The engine's numbers for posted middleware events (ABI 1.51's `audio_middleware_post`),
/// handed out when the post is asked for: present only where the project has middleware
/// (`[audio.middleware]`). Its own counter, apart from the sounds' handles, so that a project
/// with middleware numbers its sounds as one without.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MiddlewareIds {
    /// The last number handed out; 0 before the first.
    pub last: u32,
}

impl MiddlewareIds {
    /// The next number, never 0.
    pub fn take(&mut self) -> u32 {
        self.last = self.last.wrapping_add(1).max(1);
        self.last
    }
}

/// Filter settings in a request: `ackee_audio::FilterSettings` without the dependency.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FilterRequest {
    /// Hz; 20000 and above is off.
    pub low_pass: f32,
    /// Hz; 10 and below is off.
    pub high_pass: f32,
    /// A low shelf, a peak and a high shelf: frequency, gain in decibels and Q each.
    pub eq: [[f32; 3]; 3],
}

/// A line segment gameplay drew for this frame only (ABI 1.22's `debug_line`), in world space
/// and linear RGBA, hidden behind the scene or drawn over it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DebugLineRequest {
    pub from: [f32; 3],
    pub to: [f32; 3],
    pub color: [f32; 4],
    pub on_top: bool,
}

/// The debug lines gameplay drew this frame, drained into the renderer's debug lines beside
/// the physics ones at the end of the frame (Phase 31d).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DebugLines {
    pub lines: Vec<DebugLineRequest>,
}

/// Whether gameplay's debug lines are drawn: `[debug] lines` in a project or a packaged game's
/// settings, on unless it says otherwise. Off, a frame's lines are dropped instead of drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DebugLineSettings {
    pub enabled: bool,
}

impl Default for DebugLineSettings {
    fn default() -> Self {
        Self { enabled: true }
    }
}

/// Numbers a game keeps between runs, apart from any save (ABI 1.13): its options.
///
/// A save is the state of a game; this is the state of the player's copy of it - key
/// bindings, volume, the graphics they chose - and it has to outlive every save, survive a
/// load, and be there before there is a save at all. The engine reads it from
/// `player_settings.ron` in the save directory before the first frame and writes it back at
/// the end of any frame that changed it.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct PlayerSettings {
    pub values: std::collections::BTreeMap<String, f64>,
    /// Whether `values` has changed since it was last written.
    pub dirty: bool,
}

impl PlayerSettings {
    /// The settings a file's text holds: a map of names to numbers, in RON.
    pub fn parse(text: &str) -> Result<Self, String> {
        let values = ron::from_str(text).map_err(|e| e.to_string())?;
        Ok(Self {
            values,
            dirty: false,
        })
    }

    /// The text to write to the file: one setting a line, in name order, so that two runs that
    /// end with the same settings write the same bytes.
    pub fn to_text(&self) -> String {
        ron::ser::to_string_pretty(&self.values, ron::ser::PrettyConfig::new())
            .expect("a map of strings to numbers always serializes")
    }
}

/// A window size gameplay asked for, in physical pixels (ABI 1.11).
///
/// This is deliberately not a field of [`EngineRequests`]: that is drained with `mem::take`
/// part way through the frame, and skipped entirely when the game has no assets, so a request
/// parked there would never reach the runner that owns the window.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PendingResolution(pub Option<(u32, u32)>);

/// Graphics settings gameplay has set by name (ABI 1.11): an options menu's choices.
///
/// They are not written to the renderer. The renderer's settings belong to the blend of the
/// scene's `environment` and the render volumes the camera is inside, which is worked out
/// again every frame; anything written past it lasts until the blend next changes, and a
/// setting applied on begin play does not survive the frame. So these are the blend's last
/// layer: whatever the scene and its volumes say, the player's choice is on top. They outlive
/// a scene load, which a player's options should.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct GraphicsOverrides(pub std::collections::BTreeMap<String, f32>);

/// Whether gameplay wants the mouse captured - confined to the window and hidden (ABI 1.12).
/// The runner owns the window and applies it at the end of the frame.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PendingMouseCapture(pub Option<bool>);

/// Gameplay asked to close the game (ABI 1.12). The runner and the headless loops treat it as
/// they treat the engine's own exit request.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct QuitRequested;

/// A function that looks inside a save slot: `None` when the slot is empty, otherwise the named
/// global as saved.
pub type SavePeekFn = Box<dyn Fn(&str, &str) -> Option<f64> + Send + Sync>;

/// Looks inside a save slot without loading it (ABI 1.12). The engine provides it, because only
/// the engine knows where saves live; the script host calls it on gameplay's behalf.
pub struct SavePeek(pub SavePeekFn);

impl std::fmt::Debug for SavePeek {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SavePeek")
    }
}

/// The seeded random number generator gameplay code draws from (so replays repeat).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameRandom(pub Rng);

/// A small, fast, deterministic random number generator (xorshift64*).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        // Mix the seed so nearby seeds give unrelated sequences; zero is not a valid state.
        let mut state = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        state = (state ^ (state >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        state = (state ^ (state >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        Self((state ^ (state >> 31)).max(1))
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Uniform in [0, 1).
    pub fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Uniform in [min, max).
    pub fn range(&mut self, min: f32, max: f32) -> f32 {
        min + (max - min) * self.next_f64() as f32
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PrefabRequest {
    pub entity: ackee_ecs::Entity,
    pub path: String,
    pub transform: Transform,
}

impl Default for Transform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Transform {
    pub const IDENTITY: Self = Self {
        translation: Vec3::ZERO,
        rotation: Quat::IDENTITY,
        scale: Vec3::ONE,
    };

    pub const fn from_translation(translation: Vec3) -> Self {
        Self {
            translation,
            ..Self::IDENTITY
        }
    }

    pub const fn from_xyz(x: f32, y: f32, z: f32) -> Self {
        Self::from_translation(Vec3::new(x, y, z))
    }

    /// Rotates the transform so its forward axis (-Z) points at `target`.
    #[must_use]
    pub fn looking_at(self, target: Vec3, up: Vec3) -> Self {
        self.looking_to(target - self.translation, up)
    }

    /// Rotates the transform so its forward axis (-Z) points along `direction`.
    #[must_use]
    pub fn looking_to(mut self, direction: Vec3, up: Vec3) -> Self {
        let forward = direction.normalize_or(Vec3::NEG_Z);
        let right = up.cross(-forward).normalize_or(Vec3::X);
        let up = (-forward).cross(right);
        self.rotation = Quat::from_mat3(&ackee_core::math::Mat3::from_cols(right, up, -forward));
        self
    }

    #[must_use]
    pub fn with_scale(mut self, scale: Vec3) -> Self {
        self.scale = scale;
        self
    }

    pub fn rotate(&mut self, rotation: Quat) {
        self.rotation = (rotation * self.rotation).normalize();
    }

    pub fn rotate_x(&mut self, radians: f32) {
        self.rotate(Quat::from_rotation_x(radians));
    }

    pub fn rotate_y(&mut self, radians: f32) {
        self.rotate(Quat::from_rotation_y(radians));
    }

    pub fn rotate_z(&mut self, radians: f32) {
        self.rotate(Quat::from_rotation_z(radians));
    }

    /// Local-to-world matrix.
    pub fn matrix(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(self.scale, self.rotation, self.translation)
    }

    /// Forward direction (-Z).
    pub fn forward(&self) -> Vec3 {
        self.rotation * Vec3::NEG_Z
    }

    pub fn right(&self) -> Vec3 {
        self.rotation * Vec3::X
    }

    pub fn up(&self) -> Vec3 {
        self.rotation * Vec3::Y
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rng_is_deterministic_and_uniform_enough() {
        let mut a = Rng::new(42);
        let mut b = Rng::new(42);
        let first: Vec<u64> = (0..5).map(|_| a.next_u64()).collect();
        assert_eq!(first, (0..5).map(|_| b.next_u64()).collect::<Vec<_>>());
        assert_ne!(Rng::new(1).next_u64(), Rng::new(2).next_u64());
        let mut rng = Rng::new(7);
        let samples: Vec<f64> = (0..10_000).map(|_| rng.next_f64()).collect();
        assert!(samples.iter().all(|x| (0.0..1.0).contains(x)));
        let mean = samples.iter().sum::<f64>() / samples.len() as f64;
        assert!((mean - 0.5).abs() < 0.02, "mean {mean}");
        let value = rng.range(-3.0, -1.0);
        assert!((-3.0..-1.0).contains(&value));
    }

    fn approx(a: Vec3, b: Vec3) -> bool {
        a.abs_diff_eq(b, 1e-5)
    }

    #[test]
    fn looking_at_points_forward_at_target() {
        let t = Transform::from_xyz(0.0, 0.0, 5.0).looking_at(Vec3::ZERO, Vec3::Y);
        assert!(approx(t.forward(), Vec3::NEG_Z));
        let t = Transform::from_xyz(3.0, 3.0, 3.0).looking_at(Vec3::ZERO, Vec3::Y);
        assert!(approx(t.forward(), Vec3::splat(-1.0).normalize()));
        assert!(t.up().y > 0.0, "up stays above the horizon");
    }

    #[test]
    fn matrix_applies_scale_rotation_translation() {
        let mut t = Transform::from_xyz(1.0, 2.0, 3.0).with_scale(Vec3::splat(2.0));
        t.rotate_y(std::f32::consts::FRAC_PI_2);
        let p = t.matrix().transform_point3(Vec3::X);
        assert!(approx(p, Vec3::new(1.0, 2.0, 1.0)), "got {p}");
    }
}
