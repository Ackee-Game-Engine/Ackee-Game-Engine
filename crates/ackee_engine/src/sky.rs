//! The sky from gameplay (Phase 50d and 50h): setting it, blending to another, turning it and
//! exposing it, and the scene's sun light following it.
//!
//! - [`sky_set`] swaps the scene's sky at once, as its `environment.skybox` naming another
//!   would. It is the scene's sky from then on: a save writes it, and a render volume that
//!   lets go comes back to it.
//! - [`sky_blend`] crossfades to another over seconds. The sky arriving is uploaded once,
//!   beside the one leaving, and the renderer mixes the two on the GPU by how far the blend has
//!   come ([`ackee_render::Renderer::blend_sky_to`]): every frame of a blend is a number, which
//!   is plain arithmetic on the frame's time, so a blend's frames are the same bytes every run
//!   at any thread count.
//! - A render volume or a weather preset whose profile names a `sky` blends to it over
//!   [`PROFILE_BLEND_SECONDS`], and back to the scene's own sky when it lets go. A profile's
//!   sky never becomes the scene's own.
//! - [`sky_rotation`] turns the sky and its lighting around +Y in the renderer, without cooking
//!   it again, and [`sky_exposure`] scales it in EV on top of the scene's `sky_intensity`.
//! - **The sun follows** (Phase 50b): a sky asset whose `sun` is `Extract` or `Manual` moves
//!   and re-lights the scene's sun light (the directional light flagged `sun`) when it arrives,
//!   through a blend and when it turns. A scene with weather keeps the clock's sun direction
//!   and takes the sky's colour and illuminance. A sky with `sun: None`, and a plain image,
//!   leave the light alone; one asked for its sun that has none puts it out. The light is
//!   moved only when the sky changes at run time: a scene loads with the light it was saved
//!   with, which the editor's Use Sky matched to its sky.

use std::path::Path;
use std::sync::Arc;

use ackee_asset::sky::{CookedSky, SkyLight};
use ackee_core::Time;
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::{Entity, World};
use ackee_render::{DirectionalLight, Renderer};
use ackee_scene::Transform;
use ackee_scene::hierarchy::{GlobalTransform, Parent};

/// How long a profile's sky takes to arrive, in seconds.
pub const PROFILE_BLEND_SECONDS: f32 = 2.0;

/// A sky as the engine holds it: its cooked data where there is a renderer to draw it, and
/// what it does to the sun light either way.
#[derive(Debug, Clone, Default)]
pub struct SkyEntry {
    /// Relative to the asset root; `None` for no sky.
    pub path: Option<String>,
    /// `None` in a world with nothing to draw it, and for no sky.
    pub sky: Option<Arc<CookedSky>>,
    pub light: SkyLight,
}

/// The sky the renderer has.
#[derive(Debug, Clone, Default)]
pub struct CurrentSky(pub SkyEntry);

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

/// The sun light's state: what a blend goes from and to.
#[derive(Debug, Clone, Copy, PartialEq)]
struct SunState {
    rotation: Quat,
    color: [f32; 3],
    intensity: f32,
}

impl SunState {
    fn lerp(self, other: Self, t: f32) -> Self {
        Self {
            rotation: self.rotation.slerp(other.rotation, t),
            color: std::array::from_fn(|i| self.color[i] + (other.color[i] - self.color[i]) * t),
            intensity: self.intensity + (other.intensity - self.intensity) * t,
        }
    }
}

/// A blend under way: from `from` (the renderer's current sky) to `to` (the one uploaded
/// beside it), the weight running from `start` to `end`. A blend turned back runs from where
/// it was towards 0, and ends keeping `from`.
#[derive(Debug, Clone)]
pub struct SkyBlend {
    pub from: SkyEntry,
    pub to: SkyEntry,
    pub start: f32,
    pub end: f32,
    pub elapsed: f32,
    pub seconds: f32,
    /// The sun light as the blend found it, for a side that leaves it alone.
    sun_before: Option<SunState>,
}

impl SkyBlend {
    /// How far it has come in time, 0 to 1.
    pub fn progress(&self) -> f32 {
        (self.elapsed / self.seconds.max(1e-6)).clamp(0.0, 1.0)
    }

    /// The renderer's weight now: 0 is `from`, 1 is `to`.
    pub fn weight(&self) -> f32 {
        self.start + (self.end - self.start) * self.progress()
    }

    /// The sky the blend is heading for.
    pub fn heading(&self) -> &SkyEntry {
        match self.end >= 0.5 {
            true => &self.to,
            false => &self.from,
        }
    }
}

fn root(world: &World) -> std::path::PathBuf {
    world
        .resource::<crate::game::GameAssets>()
        .map(|a| a.root.clone())
        .unwrap_or_default()
}

/// Loads a sky by its path under the asset root: cooked, for a world that draws it.
pub fn load(asset_root: &Path, path: &str) -> Result<Arc<CookedSky>, String> {
    ackee_asset::load_sky(asset_root.join(path))
        .map(Arc::new)
        .map_err(|e| e.to_string())
}

/// A sky by its path: cooked where the world draws it, and only what it does to the sun light
/// where nothing draws it (a headless run cooks no lighting).
pub fn entry(world: &World, path: Option<&str>) -> Result<SkyEntry, String> {
    let Some(path) = path else {
        return Ok(SkyEntry::default());
    };
    let root = root(world);
    match ackee_render::is_headless(world) {
        true => Ok(SkyEntry {
            path: Some(path.to_owned()),
            sky: None,
            light: ackee_asset::load_sky_light(root.join(path)).map_err(|e| e.to_string())?,
        }),
        false => {
            let sky = load(&root, path)?;
            Ok(SkyEntry {
                path: Some(path.to_owned()),
                light: sky.light,
                sky: Some(sky),
            })
        }
    }
}

/// The scene's sun light: the first directional light flagged `sun`.
fn sun_light(world: &World) -> Option<(Entity, SunState)> {
    world
        .query_ref::<(Entity, &Transform, &DirectionalLight)>()
        .find(|(.., light)| light.sun)
        .map(|(entity, transform, light)| {
            (
                entity,
                SunState {
                    rotation: transform.rotation,
                    color: light.color,
                    intensity: light.intensity,
                },
            )
        })
}

/// A light's rotation shining from `towards_sun`.
fn light_rotation(towards_sun: Vec3) -> Quat {
    Transform::default()
        .looking_to(-towards_sun.normalize_or(Vec3::Y), Vec3::Y)
        .rotation
}

/// What a sky makes of the sun light it finds: its own sun turned by the sky's run-time
/// rotation, the light gone out, or the light as it was.
fn side_state(light: SkyLight, found: SunState, rotation_degrees: f32) -> SunState {
    match light {
        SkyLight::Sun(sun) => SunState {
            // The renderer reads the image at the world direction turned by the rotation, so
            // the image's sun is seen at its own direction turned back.
            rotation: light_rotation(
                Quat::from_rotation_y(-rotation_degrees.to_radians()) * sun.direction,
            ),
            color: sun.color.to_array(),
            intensity: sun.illuminance,
        },
        SkyLight::Dark => SunState {
            intensity: 0.0,
            ..found
        },
        SkyLight::Untouched => found,
    }
}

/// Puts `state` on the sun light. The direction only where the weather does not own it; the
/// world transform too, for a light at the root, so this frame draws it where it now is.
fn write_sun(world: &mut World, entity: Entity, state: SunState) {
    let weather = world.resource::<crate::weather::Weather>().is_some();
    if let Some(light) = world.get_mut::<DirectionalLight>(entity) {
        light.color = state.color;
        light.intensity = state.intensity;
    }
    if weather {
        return;
    }
    let root = world.get::<Parent>(entity).is_none();
    if let Some(transform) = world.get_mut::<Transform>(entity) {
        transform.rotation = state.rotation;
    }
    if root && let Some(global) = world.get_mut::<GlobalTransform>(entity) {
        global.0.rotation = state.rotation;
    }
}

/// Moves and re-lights the sun light for a sky that has arrived.
fn follow_sun(world: &mut World, light: SkyLight) {
    if light == SkyLight::Untouched {
        return;
    }
    let Some((entity, found)) = sun_light(world) else {
        return;
    };
    let rotation = world
        .resource::<SkyControls>()
        .map_or(0.0, |controls| controls.rotation);
    write_sun(world, entity, side_state(light, found, rotation));
}

/// Records the sky the renderer was given, and gives it to the renderer. `scene` makes it the
/// scene's own sky (gameplay's `sky_set`), which a save writes and a volume comes back to.
pub(crate) fn install(world: &mut World, entry: SkyEntry, scene: bool) {
    if let Some(renderer) = world.resource_mut::<Renderer>() {
        renderer.set_sky(entry.sky.as_deref());
    }
    world.insert_resource(crate::game::LoadedSky(entry.path.clone()));
    if scene && let Some(environment) = world.resource_mut::<crate::game::SceneEnvironment>() {
        environment.0.skybox = entry.path.clone();
    }
    world.insert_resource(CurrentSky(entry));
}

/// Swaps the sky at once, and makes it the scene's own. `None` removes it.
pub fn sky_set(world: &mut World, path: Option<&str>) -> Result<(), String> {
    let entry = entry(world, path)?;
    world.remove_resource::<SkyBlend>();
    let light = entry.light;
    install(world, entry, true);
    follow_sun(world, light);
    Ok(())
}

/// Crossfades to another sky over `seconds` (at once for 0), and makes it the scene's own.
pub fn sky_blend(world: &mut World, path: Option<&str>, seconds: f32) -> Result<(), String> {
    blend_to(world, path, seconds, true)
}

/// The blend gameplay and the profiles share. `scene` makes the sky arriving the scene's own,
/// as gameplay's calls do and a profile's does not.
fn blend_to(
    world: &mut World,
    path: Option<&str>,
    seconds: f32,
    scene: bool,
) -> Result<(), String> {
    // Not more than nothing, NaN included: at once.
    if seconds.is_nan() || seconds <= 0.0 {
        return match scene {
            true => sky_set(world, path),
            false => {
                let entry = entry(world, path)?;
                world.remove_resource::<SkyBlend>();
                let light = entry.light;
                install(world, entry, false);
                follow_sun(world, light);
                Ok(())
            }
        };
    }
    if scene && let Some(environment) = world.resource_mut::<crate::game::SceneEnvironment>() {
        environment.0.skybox = path.map(str::to_owned);
    }
    // A blend going back where it came from turns round where it stands: nothing is uploaded,
    // and the weight runs back to 0 at the rate the new one asks for.
    if let Some(blend) = world.resource_mut::<SkyBlend>()
        && blend.from.path.as_deref() == path
        && blend.end >= 0.5
    {
        let weight = blend.weight();
        blend.start = weight;
        blend.end = 0.0;
        blend.elapsed = 0.0;
        blend.seconds = seconds * weight;
        return Ok(());
    }
    let to = entry(world, path)?;
    // A blend that is asked for a third sky ends where it stands, keeping the nearer of its
    // two, and the new one starts from that.
    let from = match world.remove_resource::<SkyBlend>() {
        Some(blend) => {
            let keep = blend.weight() >= 0.5;
            if let Some(renderer) = world.resource_mut::<Renderer>() {
                renderer.end_sky_blend(keep);
            }
            let kept = match keep {
                true => blend.to,
                false => blend.from,
            };
            world.insert_resource(CurrentSky(kept.clone()));
            world.insert_resource(crate::game::LoadedSky(kept.path.clone()));
            kept
        }
        None => world
            .resource::<CurrentSky>()
            .map(|current| current.0.clone())
            .unwrap_or_default(),
    };
    if let Some(renderer) = world.resource_mut::<Renderer>() {
        renderer.blend_sky_to(to.sky.as_deref());
    }
    let sun_before = sun_light(world).map(|(_, state)| state);
    world.insert_resource(SkyBlend {
        from,
        to,
        start: 0.0,
        end: 1.0,
        elapsed: 0.0,
        seconds,
        sun_before,
    });
    Ok(())
}

/// Turns the sky and its lighting around +Y by `degrees`, and the sun light with them where
/// the sky has a sun.
pub fn sky_rotation(world: &mut World, degrees: f32) {
    let mut controls = world.resource::<SkyControls>().copied().unwrap_or_default();
    controls.rotation = degrees;
    world.insert_resource(controls);
    if let Some(renderer) = world.resource_mut::<Renderer>() {
        renderer.set_environment_rotation(degrees);
    }
    // Through a blend the next step turns it; otherwise the sky in force does.
    if world.resource::<SkyBlend>().is_none() {
        let light = world
            .resource::<CurrentSky>()
            .map_or(SkyLight::Untouched, |current| current.0.light);
        if let SkyLight::Sun(_) = light {
            follow_sun(world, light);
        }
    }
}

/// Scales the sky and its lighting by `ev` stops over the scene's `sky_intensity`.
pub fn sky_exposure(world: &mut World, ev: f32) {
    let mut controls = world.resource::<SkyControls>().copied().unwrap_or_default();
    controls.exposure = ev;
    world.insert_resource(controls);
    // The render volumes push the intensity; make them push it again. The profile they apply
    // names the scene's own sky, which gameplay's blend made the one it is going to, so this
    // never turns a blend round.
    world.remove_resource::<crate::render_volumes::ActiveRenderSettings>();
}

/// Shows `weight` (0 to 1) of the scene's sky image under the computed sky (ABI 1.49): the
/// scene's `image_sky_weight`, which a render volume's profile may still override.
pub fn sky_image_weight(world: &mut World, weight: f32) {
    if let Some(environment) = world.resource_mut::<crate::game::SceneEnvironment>() {
        environment.0.image_sky_weight = weight;
    }
    // The render volumes push the weight; make them push it again, as for the exposure.
    world.remove_resource::<crate::render_volumes::ActiveRenderSettings>();
}

/// The night over the computed sky (ABI 1.49): the Milky Way's brightness and whether the moon
/// is lit by its phase. [`update_night_sky`] reads both every frame (and builds the night's map
/// again when the Milky Way comes or goes). Nothing for a scene without a computed sky.
pub fn sky_night(world: &mut World, milky_way: f32, moon_phase: bool) {
    if let Some(atmosphere) = world.resource_mut::<SceneAtmosphere>() {
        atmosphere.0.milky_way = milky_way;
        atmosphere.0.moon_phase = moon_phase;
    }
}

/// Advances a blend by the frame's time, gives the renderer its weight and the sun light its
/// mix, and ends it when it gets there. A system, after the render volumes (which may start
/// one).
pub fn update_sky(world: &mut World) {
    let Some(mut blend) = world.remove_resource::<SkyBlend>() else {
        return;
    };
    let delta = world.resource::<Time>().map_or(0.0, |t| t.delta_secs());
    blend.elapsed += delta;
    let weight = blend.weight();
    if let Some(renderer) = world.resource_mut::<Renderer>() {
        renderer.set_sky_blend(weight);
    }
    // The sun light between the two skies' suns.
    let drives = blend.from.light != SkyLight::Untouched || blend.to.light != SkyLight::Untouched;
    if drives && let (Some((entity, _)), Some(before)) = (sun_light(world), blend.sun_before) {
        let rotation = world
            .resource::<SkyControls>()
            .map_or(0.0, |controls| controls.rotation);
        let a = side_state(blend.from.light, before, rotation);
        let b = side_state(blend.to.light, before, rotation);
        write_sun(world, entity, a.lerp(b, weight));
    }
    if blend.progress() >= 1.0 {
        let keep = blend.end >= 0.5;
        if let Some(renderer) = world.resource_mut::<Renderer>() {
            renderer.end_sky_blend(keep);
        }
        let kept = match keep {
            true => blend.to,
            false => blend.from,
        };
        world.insert_resource(crate::game::LoadedSky(kept.path.clone()));
        world.insert_resource(CurrentSky(kept));
        return;
    }
    world.insert_resource(blend);
}

/// Starts the blend a profile's `sky` asks for, unless the sky is already that one or on its
/// way to it. A profile's sky is the scene's while the profile holds and never becomes the
/// scene's own.
pub(crate) fn follow_profile(world: &mut World, wanted: Option<&str>) {
    let heading = match world.resource::<SkyBlend>() {
        Some(blend) => blend.heading().path.clone(),
        None => world
            .resource::<CurrentSky>()
            .and_then(|current| current.0.path.clone()),
    };
    if heading.as_deref() == wanted {
        return;
    }
    if let Err(error) = blend_to(world, wanted, PROFILE_BLEND_SECONDS, false) {
        ackee_core::log::error!(%error, "cannot blend to the profile's sky");
    }
}

/// The computed sky's settings, as the scene's `sky_atmosphere` gave them: what the night is
/// drawn from (Phase 50e).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SceneAtmosphere(pub ackee_scene::format::AtmosphereDesc);

/// The night sky's map the renderer has, by what it was built from: the catalogue's path and
/// whether it has the Milky Way.
#[derive(Debug, Clone, Default, PartialEq)]
struct NightSkyBuilt(Option<(Option<String>, bool)>);

/// Texels across a face of the night sky's map: a texel is a sixth of a degree, about the size
/// the hashed field draws a star, and the map is 12 MB of half floats.
pub const NIGHT_SKY_SIZE: u32 = 512;

/// Where a scene with no weather is, for the night sky's turn: 45 degrees north, day 172, at
/// midnight (the baker's default place and day).
const NIGHT_DEFAULT: (f32, u32, f32) = (45.0, 172, 0.0);

/// The night over the computed sky (Phase 50e): the map of a star catalogue and the Milky Way,
/// built when what it is built from changes, and every frame its turn by the latitude and the
/// sidereal time and the moon's phase, from the weather's clock. A system, after the sun and
/// moon have been turned. A scene that asks for none of it gives the renderer the default
/// night, which is the hashed star field and a flat moon.
pub fn update_night_sky(world: &mut World) {
    if world.resource::<Renderer>().is_none() {
        return;
    }
    let atmosphere = world.resource::<SceneAtmosphere>().map(|a| a.0);
    let catalogue = world
        .resource::<crate::game::SceneEnvironment>()
        .and_then(|e| e.0.star_catalogue.clone());
    let wanted = atmosphere.and_then(|a| {
        let milky_way = a.milky_way > 0.0;
        (catalogue.is_some() || milky_way).then(|| (catalogue.clone(), milky_way))
    });
    let built = world
        .resource::<NightSkyBuilt>()
        .cloned()
        .unwrap_or_default();
    let mut has_catalogue = built.0.as_ref().is_some_and(|(c, _)| c.is_some());
    if built.0 != wanted {
        let map = wanted.as_ref().map(|(path, milky_way)| {
            let stars = path.as_ref().and_then(|path| {
                let file = root(world).join(path);
                let text = ackee_vfs::read(&file)
                    .map_err(|e| e.to_string())
                    .and_then(|bytes| String::from_utf8(bytes).map_err(|e| e.to_string()))
                    .and_then(|text| ackee_scene::night::StarCatalogue::parse_bsc5(&text));
                match text {
                    Ok(catalogue) => Some(catalogue),
                    Err(error) => {
                        ackee_core::log::error!(%error, path = %path, "cannot read the star catalogue");
                        None
                    }
                }
            });
            has_catalogue = stars.is_some();
            ackee_scene::night::night_sky_map(stars.as_ref(), *milky_way, NIGHT_SKY_SIZE)
        });
        if map.is_none() {
            has_catalogue = false;
        }
        if let Some(renderer) = world.resource_mut::<Renderer>() {
            renderer.set_night_sky(map.as_ref());
        }
        world.insert_resource(NightSkyBuilt(wanted));
    }
    let Some(atmosphere) = atmosphere else {
        return;
    };
    let weather = world.resource::<crate::weather::Weather>();
    let (latitude, date, time) =
        weather.map_or(NIGHT_DEFAULT, |w| (w.latitude, w.date, w.time_of_day));
    let frame = ackee_render::atmosphere::NightSkyFrame {
        catalogue: has_catalogue,
        milky_way: atmosphere.milky_way.max(0.0),
        to_equatorial: ackee_scene::night::equatorial_to_world(latitude, date, time).inverse(),
        moon_phase: atmosphere.moon_phase.then(|| {
            let (sun, moon) = match weather {
                Some(w) => (w.sun_direction(), w.moon_direction()),
                None => (
                    ackee_scene::weather::sun_direction(time, latitude, date),
                    ackee_scene::weather::moon_direction(time, latitude, date),
                ),
            };
            (
                ackee_scene::night::moon_lit_from(sun, moon, date, time),
                ackee_scene::night::moon_lit_fraction(date, time),
            )
        }),
        earthshine: atmosphere.earthshine,
    };
    if let Some(renderer) = world.resource_mut::<Renderer>() {
        renderer.set_night_sky_frame(frame);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blend_runs_its_weight_and_turns_back_where_it_stands() {
        let mut blend = SkyBlend {
            from: SkyEntry::default(),
            to: SkyEntry::default(),
            start: 0.0,
            end: 1.0,
            elapsed: 0.5,
            seconds: 2.0,
            sun_before: None,
        };
        assert_eq!(blend.weight(), 0.25);
        // Turned back a quarter of the way: from a quarter to nothing.
        blend.start = blend.weight();
        blend.end = 0.0;
        blend.elapsed = 0.0;
        assert_eq!(blend.weight(), 0.25);
        blend.elapsed = blend.seconds;
        assert_eq!(blend.weight(), 0.0);
        assert!(std::ptr::eq(blend.heading(), &blend.from));
    }

    #[test]
    fn a_sky_with_a_sun_turns_the_light_with_it() {
        let found = SunState {
            rotation: Quat::IDENTITY,
            color: [1.0; 3],
            intensity: 5.0,
        };
        let sun = ackee_asset::sky::SkySun {
            direction: Vec3::new(0.0, 0.5, -0.866).normalize(),
            color: Vec3::new(1.0, 0.9, 0.8),
            illuminance: 80.0,
        };
        let state = side_state(SkyLight::Sun(sun), found, 90.0);
        // Shining along the sun's direction turned back by the sky's rotation.
        let forward = state.rotation * Vec3::NEG_Z;
        let expected = -(Quat::from_rotation_y(-90f32.to_radians()) * sun.direction);
        assert!(forward.distance(expected) < 1e-4, "{forward} {expected}");
        assert_eq!(state.intensity, 80.0);
        assert_eq!(side_state(SkyLight::Dark, found, 0.0).intensity, 0.0);
        assert_eq!(side_state(SkyLight::Untouched, found, 30.0), found);
    }
}
