//! The sky from gameplay (Phase 50d and 50h): setting it, blending to another, turning it and
//! exposing it.
//!
//! - [`sky_set`] swaps the scene's sky at once, as its `environment.skybox` naming another
//!   would.
//! - [`sky_blend`] crossfades to another over seconds: every frame the lighting is the two
//!   cooked environments mixed by how far the blend has come, on both tiers. It is plain
//!   arithmetic on the cooked data in a set order, so a blend's frames are the same bytes every
//!   run, whatever the thread count.
//! - A render volume or a weather preset whose profile names a `sky` blends to it over
//!   [`PROFILE_BLEND_SECONDS`].
//! - [`sky_rotation`] turns the sky and its lighting around +Y in the renderer, without cooking
//!   it again, and [`sky_exposure`] scales it in EV on top of the scene's `sky_intensity`.

use std::path::Path;
use std::sync::Arc;

use ackee_asset::environment::Environment;
use ackee_core::Time;
use ackee_ecs::World;
use ackee_render::Renderer;

/// How long a profile's sky takes to arrive, in seconds.
pub const PROFILE_BLEND_SECONDS: f32 = 2.0;

/// The sky the renderer has, and its cooked lighting.
#[derive(Debug, Clone, Default)]
pub struct CurrentSky {
    /// Relative to the asset root; `None` for no sky.
    pub path: Option<String>,
    pub environment: Option<Arc<Environment>>,
}

/// Gameplay's turn and exposure of the sky.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SkyControls {
    /// Degrees around +Y.
    pub rotation: f32,
    /// Stops over the scene's `sky_intensity`.
    pub exposure: f32,
}

impl SkyControls {
    /// What `sky_intensity` is multiplied by.
    pub fn intensity_scale(&self) -> f32 {
        2f32.powf(self.exposure)
    }
}

/// A blend under way.
#[derive(Debug, Clone)]
pub struct SkyBlend {
    from: Option<Arc<Environment>>,
    to: Option<Arc<Environment>>,
    pub to_path: Option<String>,
    pub elapsed: f32,
    pub seconds: f32,
    /// A hash of the lighting the last frame of it drew, for the tests and the report.
    pub last_hash: u64,
}

impl SkyBlend {
    /// How far it has come, 0 to 1.
    pub fn progress(&self) -> f32 {
        (self.elapsed / self.seconds.max(1e-6)).clamp(0.0, 1.0)
    }
}

fn root(world: &World) -> std::path::PathBuf {
    world
        .resource::<crate::game::GameAssets>()
        .map(|a| a.root.clone())
        .unwrap_or_default()
}

/// Loads a sky by its path under the asset root.
pub fn load(asset_root: &Path, path: &str) -> Result<Arc<Environment>, String> {
    ackee_asset::load_environment(asset_root.join(path))
        .map(Arc::new)
        .map_err(|e| e.to_string())
}

/// Records the sky the renderer was given, and gives it to the renderer.
pub(crate) fn install(
    world: &mut World,
    path: Option<String>,
    environment: Option<Arc<Environment>>,
) {
    if let Some(renderer) = world.resource_mut::<Renderer>() {
        renderer.set_environment(environment.as_deref());
    }
    world.insert_resource(crate::game::LoadedSky(path.clone()));
    world.insert_resource(CurrentSky {
        path: path.clone(),
        environment,
    });
    if let Some(scene) = world.resource_mut::<crate::game::SceneEnvironment>() {
        scene.0.skybox = path;
    }
}

/// Swaps the sky at once. `None` removes it.
pub fn sky_set(world: &mut World, path: Option<&str>) -> Result<(), String> {
    let environment = match path {
        Some(path) => Some(load(&root(world), path)?),
        None => None,
    };
    world.remove_resource::<SkyBlend>();
    install(world, path.map(str::to_owned), environment);
    Ok(())
}

/// Crossfades to another sky over `seconds` (at once for 0).
pub fn sky_blend(world: &mut World, path: Option<&str>, seconds: f32) -> Result<(), String> {
    // Not more than nothing, NaN included: at once.
    if seconds.is_nan() || seconds <= 0.0 {
        return sky_set(world, path);
    }
    let to = match path {
        Some(path) => Some(load(&root(world), path)?),
        None => None,
    };
    let from = world
        .resource::<CurrentSky>()
        .and_then(|s| s.environment.clone());
    world.insert_resource(SkyBlend {
        from,
        to,
        to_path: path.map(str::to_owned),
        elapsed: 0.0,
        seconds,
        last_hash: 0,
    });
    Ok(())
}

/// Turns the sky and its lighting around +Y by `degrees`.
pub fn sky_rotation(world: &mut World, degrees: f32) {
    let mut controls = world.resource::<SkyControls>().copied().unwrap_or_default();
    controls.rotation = degrees;
    world.insert_resource(controls);
    if let Some(renderer) = world.resource_mut::<Renderer>() {
        renderer.set_environment_rotation(degrees);
    }
}

/// Scales the sky and its lighting by `ev` stops over the scene's `sky_intensity`.
pub fn sky_exposure(world: &mut World, ev: f32) {
    let mut controls = world.resource::<SkyControls>().copied().unwrap_or_default();
    controls.exposure = ev;
    world.insert_resource(controls);
    // The render volumes push the intensity; make them push it again.
    world.remove_resource::<crate::render_volumes::ActiveRenderSettings>();
}

/// A hash of an environment's every float, in order.
pub fn environment_hash(environment: &Environment) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let mut eat = |v: f32| {
        for b in v.to_bits().to_le_bytes() {
            hash = (hash ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
        }
    };
    for cube in std::iter::once(&environment.skybox).chain(&environment.specular) {
        cube.texels.iter().flatten().for_each(|&v| eat(v));
    }
    environment
        .irradiance
        .iter()
        .flatten()
        .for_each(|&v| eat(v));
    hash
}

/// The blend's lighting at `t`: one side alone at the ends, a mix between.
fn blended(from: Option<&Environment>, to: Option<&Environment>, t: f32) -> Option<Environment> {
    match (from, to) {
        (None, None) => None,
        (Some(a), Some(b)) => Some(a.lerp(b, t)),
        (Some(a), None) => Some(a.lerp(&a.black_like(), t)),
        (None, Some(b)) => Some(b.black_like().lerp(b, t)),
    }
}

/// Advances a blend by the frame's time and gives the renderer the mix; ends it when it gets
/// there. A system, after the render volumes (which may start one).
pub fn update_sky(world: &mut World) {
    let Some(mut blend) = world.remove_resource::<SkyBlend>() else {
        return;
    };
    let delta = world.resource::<Time>().map_or(0.0, |t| t.delta_secs());
    blend.elapsed += delta;
    let t = blend.progress();
    if t >= 1.0 {
        let (path, to) = (blend.to_path.clone(), blend.to.clone());
        install(world, path, to);
        return;
    }
    if let Some(environment) = blended(blend.from.as_deref(), blend.to.as_deref(), t) {
        blend.last_hash = environment_hash(&environment);
        if let Some(renderer) = world.resource_mut::<Renderer>() {
            renderer.set_environment(Some(&environment));
        }
    }
    world.insert_resource(blend);
}

/// Starts the blend a profile's `sky` asks for, unless the sky is already that one or on its
/// way to it.
pub(crate) fn follow_profile(world: &mut World, wanted: Option<&str>) {
    let current = world
        .resource::<CurrentSky>()
        .and_then(|s| s.path.as_deref());
    let arriving = world.resource::<SkyBlend>().map(|b| b.to_path.as_deref());
    let heading = arriving.unwrap_or(current);
    if heading == wanted {
        return;
    }
    if let Err(error) = sky_blend(world, wanted, PROFILE_BLEND_SECONDS) {
        ackee_core::log::error!(%error, "cannot blend to the profile's sky");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_asset::environment::{EnvironmentSettings, HdrImage};

    fn sky(value: f32) -> Environment {
        let image = HdrImage {
            width: 8,
            height: 4,
            rgb: vec![[value, value * 0.5, value * 0.25]; 32],
        };
        Environment::from_equirectangular(
            &image,
            EnvironmentSettings {
                skybox_size: 4,
                specular_size: 4,
                specular_mips: 2,
                samples: 4,
            },
        )
    }

    #[test]
    fn a_blend_goes_from_one_to_the_other() {
        let (a, b) = (sky(1.0), sky(3.0));
        let start = blended(Some(&a), Some(&b), 0.0).unwrap();
        let middle = blended(Some(&a), Some(&b), 0.5).unwrap();
        let end = blended(Some(&a), Some(&b), 1.0).unwrap();
        assert_eq!(environment_hash(&start), environment_hash(&a));
        assert_eq!(environment_hash(&end), environment_hash(&b));
        assert!((middle.skybox.texels[0][0] - 2.0).abs() < 1e-5);
        // From no sky: up from black.
        let from_none = blended(None, Some(&b), 0.25).unwrap();
        assert!((from_none.skybox.texels[0][0] - 0.75).abs() < 1e-5);
        assert!(blended(None, None, 0.5).is_none());
    }
}
