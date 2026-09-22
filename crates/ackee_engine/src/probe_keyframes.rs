//! Baked light probes that follow the clock: the keyframes a volume with
//! [`LightProbesDesc::times`] was baked into, and the two of them the current time of day
//! falls between.
//!
//! A baked probe volume is the scene's indirect light frozen at one sun position. That is all
//! a scene with a fixed sun ever needs, and it is exactly wrong for a scene whose sun moves:
//! the bounce light in a courtyard at six in the morning comes off the west wall and at six in
//! the evening off the east one. `ackee bake` answers by baking the volume once per hour the
//! scene names ([`ackee_bake::bake_scene_at`]), into one file per keyframe, and this module is
//! the other half: it loads them all at spawn and hands the renderer the light for the hour
//! the weather's clock is at.
//!
//! **All of them, at spawn.** A keyframe is L1 spherical harmonics: fourteen floats a probe,
//! fifty-six bytes, so the twenty-by-three-by-twenty volume a courtyard gets is sixty-seven
//! kilobytes and a whole day of them at six keyframes is four hundred. That is smaller than
//! one of the textures on the wall, and loading them together means the clock can jump --- a
//! scrubber in the editor, a save restored at dusk --- without a file read in the frame.
//!
//! **What the renderer is handed today.** The GPU holds one volume ([`Renderer::set_light_probes`]),
//! so this module gives it the *nearer* of the two keyframes and swaps at the midpoint between
//! them: once per keyframe boundary, not once a frame. The pair and the weight are computed
//! all the same, by [`ProbeKeyframes::current`], and go through [`push_to_renderer`], which is
//! the one place that has to change when the renderer grows a blend.

use std::path::{Path, PathBuf};

use ackee_asset::probes::ProbeVolumeData;
use ackee_ecs::World;
use ackee_render::Renderer;
use ackee_scene::format::LightProbesDesc;

use crate::weather::Weather;

/// The hour a scene with no weather is lit for: noon.
///
/// A scene without a [`Weather`] has no clock at all, so it has one hour forever, and noon is
/// the hour a level designer means by "the lighting". A keyframed volume in such a scene is
/// therefore the keyframe nearest twelve, chosen once and never changed again.
pub const DEFAULT_HOUR: f32 = 12.0;

/// One baked hour of the day.
#[derive(Debug, Clone, PartialEq)]
pub struct Keyframe {
    /// Local solar time the volume was baked at, in `[0, 24)`.
    pub hour: f32,
    /// The file it was loaded from, for a reload after a bake.
    pub path: PathBuf,
    pub volume: ProbeVolumeData,
}

/// A scene's baked light probe keyframes, sorted by hour.
///
/// One resource, not one per entity, for the same reason [`crate::game::LoadedLightProbes`] is
/// one: the renderer holds one volume, so a scene holds one keyframed volume. The last
/// `light_probes` entity to spawn is the one that lights the scene.
#[derive(Debug, Clone, PartialEq)]
pub struct ProbeKeyframes {
    frames: Vec<Keyframe>,
    /// Which keyframe the renderer is holding, so a frame that changes nothing uploads
    /// nothing.
    pushed: Option<usize>,
}

impl ProbeKeyframes {
    /// The keyframes, in the day's order.
    pub fn frames(&self) -> &[Keyframe] {
        &self.frames
    }

    /// The hours that were baked, in the day's order.
    pub fn hours(&self) -> impl Iterator<Item = f32> + '_ {
        self.frames.iter().map(|frame| frame.hour)
    }

    /// Which keyframe the renderer is holding, if any.
    pub fn pushed(&self) -> Option<usize> {
        self.pushed
    }

    /// The two keyframes `hours` falls between and how far it has got from the first to the
    /// second: `(a, b, t)` with `t` in `[0, 1]`, `a == b` and `t == 0` when there is only one.
    ///
    /// The day wraps: an hour before the first keyframe or after the last one is inside the
    /// segment that runs from the last keyframe through midnight to the first, and its `t`
    /// measures along that segment. `None` when nothing was baked.
    pub fn current(&self, hours: f32) -> Option<(usize, usize, f32)> {
        let count = self.frames.len();
        if count == 0 {
            return None;
        }
        if count == 1 {
            return Some((0, 0, 0.0));
        }
        let hours = if hours.is_finite() {
            hours.rem_euclid(24.0)
        } else {
            0.0
        };
        // The last keyframe at or before the hour, or --- for an hour earlier than every
        // keyframe --- the last one of the day before.
        let a = self
            .frames
            .iter()
            .rposition(|frame| frame.hour <= hours)
            .unwrap_or(count - 1);
        let b = (a + 1) % count;
        let span = (self.frames[b].hour - self.frames[a].hour).rem_euclid(24.0);
        if span <= 0.0 {
            return Some((a, b, 0.0));
        }
        let elapsed = (hours - self.frames[a].hour).rem_euclid(24.0);
        Some((a, b, (elapsed / span).clamp(0.0, 1.0)))
    }

    /// Which of the two keyframes at `hours` is the nearer: what the renderer is given while
    /// it holds one volume. Ties go to the later one, so the choice moves forward with the
    /// day rather than sticking at a midpoint.
    pub fn nearest(&self, hours: f32) -> Option<usize> {
        self.current(hours)
            .map(|(a, b, t)| if t < 0.5 { a } else { b })
    }
}

/// Loads every keyframe of a volume into a [`ProbeKeyframes`] resource, replacing whatever was
/// there. Does nothing for a volume that names no hours --- that one goes through
/// [`crate::game::load_light_probes`] as it always did.
///
/// A keyframe that will not load is left out with a line in the log rather than taken as a
/// failure: a day missing its six o'clock is a day that jumps from three to nine, which is
/// visible and survivable, and refusing to light the scene at all would not be.
pub fn load_probe_keyframes(world: &mut World, asset_root: &Path, desc: &LightProbesDesc) {
    let hours = desc.keyframe_hours();
    if hours.is_empty() || world.resource::<Renderer>().is_none() {
        return;
    }
    let mut frames = Vec::with_capacity(hours.len());
    for hour in hours {
        let path = asset_root.join(desc.keyframe_file(hour));
        match ackee_asset::load_light_probes(&path) {
            Ok(volume) => frames.push(Keyframe { hour, path, volume }),
            Err(error) => ackee_core::log::warn!(
                %error,
                path = %path.display(),
                "no baked light probes for this hour; bake the lighting (`ackee bake`)",
            ),
        }
    }
    if frames.is_empty() {
        ackee_core::log::warn!(
            "a light probe volume names keyframe hours but none of them are baked; \
             the scene has no baked light",
        );
        world.remove_resource::<ProbeKeyframes>();
        return;
    }
    world.insert_resource(ProbeKeyframes {
        frames,
        pushed: None,
    });
    // The clock has not run yet, so this is the hour the scene opens at.
    update_probe_keyframes(world);
}

/// Reloads every keyframe from the files it came from, after a bake.
pub fn reload_probe_keyframes(world: &mut World) {
    let Some(keyframes) = world.resource::<ProbeKeyframes>() else {
        return;
    };
    let paths: Vec<(f32, PathBuf)> = keyframes
        .frames
        .iter()
        .map(|frame| (frame.hour, frame.path.clone()))
        .collect();
    let mut frames = Vec::with_capacity(paths.len());
    for (hour, path) in paths {
        match ackee_asset::load_light_probes(&path) {
            Ok(volume) => frames.push(Keyframe { hour, path, volume }),
            Err(error) => {
                ackee_core::log::warn!(%error, path = %path.display(), "cannot reload a keyframe")
            }
        }
    }
    if frames.is_empty() {
        return;
    }
    world.insert_resource(ProbeKeyframes {
        frames,
        pushed: None,
    });
    update_probe_keyframes(world);
}

/// Follows the clock: picks the two keyframes around [`Weather::time_of_day`] and hands them
/// to the renderer.
///
/// A post-update system, after `sun and moon`, so that the probes are chosen for the same hour
/// the frame's sun was turned to. Without a [`Weather`] the hour is [`DEFAULT_HOUR`], which
/// settles on one keyframe on the first frame and never moves again.
pub fn update_probe_keyframes(world: &mut World) {
    if world.resource::<ProbeKeyframes>().is_none() || world.resource::<Renderer>().is_none() {
        return;
    }
    let hours = world
        .resource::<Weather>()
        .map_or(DEFAULT_HOUR, |weather| weather.time_of_day);
    world.resource_scope(|world, keyframes: &mut ProbeKeyframes| {
        let Some((a, b, t)) = keyframes.current(hours) else {
            return;
        };
        let nearer = if t < 0.5 { a } else { b };
        if keyframes.pushed == Some(nearer) {
            return;
        }
        let Some(renderer) = world.resource_mut::<Renderer>() else {
            return;
        };
        push_to_renderer(
            renderer,
            &keyframes.frames[a].volume,
            &keyframes.frames[b].volume,
            t,
        );
        keyframes.pushed = Some(nearer);
    });
}

/// Hands the renderer the light for an hour that lies `t` of the way from keyframe `a` to
/// keyframe `b`.
///
/// TODO(21j renderer): the renderer holds one probe volume, so this uploads the nearer of the
/// two and the weight is thrown away, which makes a day of lighting a series of cuts at the
/// midpoints rather than a fade. Replace the body with
/// `renderer.set_light_probes_blend(a, b, t)` --- two volumes and a weight, mixed per probe on
/// the GPU --- once `ackee_render::probes` grows it; nothing else here has to change, because
/// the pair and the weight are already what [`ProbeKeyframes::current`] computes.
pub fn push_to_renderer(renderer: &mut Renderer, a: &ProbeVolumeData, b: &ProbeVolumeData, t: f32) {
    let nearer = if t < 0.5 { a } else { b };
    renderer.set_light_probes(Some(nearer));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keyframes(hours: &[f32]) -> ProbeKeyframes {
        ProbeKeyframes {
            frames: hours
                .iter()
                .map(|&hour| Keyframe {
                    hour,
                    path: PathBuf::new(),
                    volume: ProbeVolumeData {
                        min: [0.0; 3],
                        max: [1.0; 3],
                        counts: [1; 3],
                        probes: Vec::new(),
                    },
                })
                .collect(),
            pushed: None,
        }
    }

    #[test]
    fn an_hour_between_two_keyframes_is_a_weight_along_the_segment() {
        let day = keyframes(&[6.0, 12.0, 18.0]);
        assert_eq!(day.current(6.0), Some((0, 1, 0.0)));
        assert_eq!(day.current(9.0), Some((0, 1, 0.5)));
        assert_eq!(day.current(15.0), Some((1, 2, 0.5)));
        assert_eq!(day.current(18.0), Some((2, 0, 0.0)));
    }

    #[test]
    fn the_last_keyframe_runs_through_midnight_to_the_first() {
        let day = keyframes(&[6.0, 12.0, 18.0]);
        // Eighteen to six is twelve hours; midnight is halfway along it.
        assert_eq!(day.current(0.0), Some((2, 0, 0.5)));
        assert_eq!(day.current(21.0), Some((2, 0, 0.25)));
        assert_eq!(day.current(3.0), Some((2, 0, 0.75)));
    }

    #[test]
    fn one_keyframe_is_the_whole_day_and_none_is_nothing() {
        assert_eq!(keyframes(&[7.0]).current(19.0), Some((0, 0, 0.0)));
        assert_eq!(keyframes(&[]).current(12.0), None);
    }

    #[test]
    fn the_nearer_keyframe_changes_at_the_midpoint() {
        let day = keyframes(&[6.0, 12.0, 18.0]);
        assert_eq!(day.nearest(6.0), Some(0));
        assert_eq!(day.nearest(8.9), Some(0));
        assert_eq!(day.nearest(9.1), Some(1));
        // Across midnight: still nearer to six in the evening until half past midnight.
        assert_eq!(day.nearest(23.0), Some(2));
        assert_eq!(day.nearest(1.0), Some(0));
    }
}
