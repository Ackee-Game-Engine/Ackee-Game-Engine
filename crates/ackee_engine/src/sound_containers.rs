//! Sound containers (Phase 40d): one name for a set of variations, played with a little
//! randomness and a limit on how many play at once.
//!
//! A `*.sound.ron` asset lists files and how to choose among them:
//!
//! ```ron
//! (
//!     variations: [(path: "sounds/step1.wav"), (path: "sounds/step2.wav", weight: 2.0)],
//!     mode: Random,           // Random, Sequence or Shuffle
//!     avoid_repeat: true,     // Random: never the same file twice running
//!     volume: (0.8, 1.0),     // drawn evenly between the two
//!     pitch: (0.95, 1.05),
//!     bus: "sfx",
//!     voice_limit: 4,         // mixed at once; past it the lowest priority goes virtual
//!     priority: 128,          // 0 to 255: higher keeps playing
//!     spatial: Some((min_distance: 1.0, max_distance: 30.0, rolloff: Inverse)),
//!     looping: false,
//! )
//! ```
//!
//! # Randomness
//!
//! The draws come from [`SoundRandom`], a stream of its own seeded from the scene's seed beside
//! gameplay's [`GameRandom`](ackee_scene::GameRandom), so a game that adds a footstep does not
//! change what every later random number in its gameplay comes out as. For each voice, in order:
//! the variation (one draw for `Random`, none for `Sequence`, a whole shuffle when a `Shuffle`
//! bag empties), then the volume, then the pitch. Requests are applied in the order they were
//! made, so the same seed and the same calls give the same voices in C++, Rust and graphs.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_scene::Rng;
use serde::Deserialize;

use crate::audio::{Audio, Bus, ContainerVoice, Rolloff, SoundHandle, Spatial};

/// The random numbers sound containers draw from: see the module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoundRandom(pub Rng);

impl SoundRandom {
    /// The stream for a scene's seed: its own, so it does not move gameplay's.
    pub fn for_seed(seed: u64) -> Self {
        Self(Rng::new(seed ^ 0x5eed_50d0_c0de_a0d1))
    }
}

/// One file a container can play.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Variation {
    pub path: String,
    /// How often it is chosen against the others, in `Random` mode.
    #[serde(default = "one")]
    pub weight: f32,
}

fn one() -> f32 {
    1.0
}

/// How a container chooses its next file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
pub enum ContainerMode {
    /// By weight, at random.
    #[default]
    Random,
    /// In the order listed, round and round.
    Sequence,
    /// Every file once in a random order, then again in another.
    Shuffle,
}

/// A container's `spatial`.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct SpatialDesc {
    #[serde(default = "one")]
    pub min_distance: f32,
    #[serde(default = "fifty")]
    pub max_distance: f32,
    #[serde(default)]
    pub rolloff: RolloffDesc,
}

fn fifty() -> f32 {
    50.0
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
pub enum RolloffDesc {
    #[default]
    Inverse,
    Linear,
}

/// A `*.sound.ron` asset.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SoundContainer {
    pub variations: Vec<Variation>,
    #[serde(default)]
    pub mode: ContainerMode,
    #[serde(default)]
    pub avoid_repeat: bool,
    #[serde(default = "unit_range")]
    pub volume: (f32, f32),
    #[serde(default = "unit_range")]
    pub pitch: (f32, f32),
    #[serde(default)]
    pub bus: Option<String>,
    #[serde(default = "four")]
    pub voice_limit: u32,
    #[serde(default = "middling")]
    pub priority: u8,
    #[serde(default)]
    pub spatial: Option<SpatialDesc>,
    #[serde(default)]
    pub looping: bool,
}

fn unit_range() -> (f32, f32) {
    (1.0, 1.0)
}
fn four() -> u32 {
    4
}
fn middling() -> u8 {
    128
}

impl SoundContainer {
    /// Reads and checks a container's text.
    pub fn parse(text: &str) -> Result<Self, String> {
        // `bus: "ambience"` as the module docs write it, not `bus: Some("ambience")`.
        let container: Self = ron::Options::default()
            .with_default_extension(ron::extensions::Extensions::IMPLICIT_SOME)
            .from_str(text)
            .map_err(|e| e.to_string())?;
        if container.variations.is_empty() {
            return Err("a sound container needs at least one variation".into());
        }
        if container
            .variations
            .iter()
            .any(|v| !(v.weight.is_finite() && v.weight >= 0.0))
            || container.variations.iter().all(|v| v.weight <= 0.0)
        {
            return Err("variation weights are numbers of 0 or more, not all 0".into());
        }
        if let Some(bus) = &container.bus
            && Bus::parse(bus).is_none()
        {
            return Err(format!("bus `{bus}` is not one of the project's buses"));
        }
        Ok(container)
    }
}

/// A container once loaded: the asset, its files' lengths, and where its choosing is.
#[derive(Debug, Clone)]
struct Loaded {
    container: SoundContainer,
    /// Its number among the containers loaded, which is its voice group.
    group: u32,
    lengths: Vec<f64>,
    /// The next file in `Sequence`, the files left in a `Shuffle` bag, the last one chosen.
    next: usize,
    bag: Vec<usize>,
    last: Option<usize>,
}

/// The containers loaded so far, by asset path.
#[derive(Debug, Default)]
pub struct SoundContainers {
    loaded: BTreeMap<String, Loaded>,
}

/// What a voice of a container came out as.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Choice {
    pub variation: usize,
    pub volume: f32,
    pub pitch: f32,
}

/// Chooses a container's next voice from `rng`, moving its sequence or bag along.
fn choose(loaded: &mut Loaded, rng: &mut Rng) -> Choice {
    let container = &loaded.container;
    let count = container.variations.len();
    let variation = match container.mode {
        ContainerMode::Sequence => {
            let at = loaded.next % count;
            loaded.next = (at + 1) % count;
            at
        }
        ContainerMode::Shuffle => {
            if loaded.bag.is_empty() {
                let mut bag: Vec<usize> = (0..count).collect();
                for i in (1..count).rev() {
                    let j = (rng.next_u64() % (i as u64 + 1)) as usize;
                    bag.swap(i, j);
                }
                // The bag is drawn from its end; a new bag never starts with the last played.
                if count > 1 && bag.last().copied() == loaded.last {
                    bag.swap(0, count - 1);
                }
                loaded.bag = bag;
            }
            loaded.bag.pop().unwrap_or(0)
        }
        ContainerMode::Random => {
            let weights: Vec<f32> = container
                .variations
                .iter()
                .enumerate()
                .map(|(i, v)| {
                    if container.avoid_repeat && count > 1 && Some(i) == loaded.last {
                        0.0
                    } else {
                        v.weight
                    }
                })
                .collect();
            let total: f32 = weights.iter().sum();
            let mut pick = rng.next_f64() as f32 * total;
            let mut chosen = count - 1;
            for (i, w) in weights.iter().enumerate() {
                if *w > 0.0 && pick < *w {
                    chosen = i;
                    break;
                }
                pick -= w;
            }
            // Rounding at the very top lands on the last file with weight.
            if weights[chosen] <= 0.0 {
                chosen = weights.iter().rposition(|w| *w > 0.0).unwrap_or(0);
            }
            chosen
        }
    };
    loaded.last = Some(variation);
    let between = |(a, b): (f32, f32), rng: &mut Rng| {
        let t = rng.next_f64() as f32;
        a + (b - a) * t
    };
    let volume = between(container.volume, rng).max(0.0);
    let pitch = between(container.pitch, rng);
    Choice {
        variation,
        volume,
        pitch,
    }
}

/// Loads a container (once) and gives it back, or why not.
fn load<'a>(
    containers: &'a mut SoundContainers,
    root: &Path,
    asset: &str,
) -> Result<&'a mut Loaded, String> {
    if !containers.loaded.contains_key(asset) {
        let text = ackee_vfs::read_to_string(root.join(asset)).map_err(|e| e.to_string())?;
        let container = SoundContainer::parse(&text)?;
        let lengths = container
            .variations
            .iter()
            .map(|v| {
                ackee_audio::clip_seconds(&root.join(&v.path))
                    .map_err(|e| format!("{}: {e}", v.path))
            })
            .collect::<Result<Vec<f64>, String>>()?;
        let group = containers.loaded.len() as u32 + 1;
        containers.loaded.insert(
            asset.to_owned(),
            Loaded {
                container,
                group,
                lengths,
                next: 0,
                bag: Vec::new(),
                last: None,
            },
        );
    }
    Ok(containers.loaded.get_mut(asset).expect("inserted above"))
}

/// Plays a voice of the container at `asset` (relative to `root`) under `handle`: chooses its
/// file, volume and pitch from [`SoundRandom`] and hands it to the audio. `volume` multiplies
/// what the container chose. An asset that does not load is logged and plays nothing.
pub fn play(
    world: &mut World,
    root: &Path,
    handle: SoundHandle,
    asset: &str,
    position: Option<Vec3>,
    volume: f32,
) {
    if world.resource::<SoundContainers>().is_none() {
        world.insert_resource(SoundContainers::default());
    }
    if world.resource::<SoundRandom>().is_none() {
        world.insert_resource(SoundRandom::for_seed(1));
    }
    let mut rng = world.resource::<SoundRandom>().expect("inserted above").0;
    let voice = {
        let containers = world
            .resource_mut::<SoundContainers>()
            .expect("inserted above");
        let loaded = match load(containers, root, asset) {
            Ok(loaded) => loaded,
            Err(error) => {
                ackee_core::log::error!(%error, asset, "cannot play the sound container");
                return;
            }
        };
        let choice = choose(loaded, &mut rng);
        let container = &loaded.container;
        let place = match (container.spatial, position) {
            (Some(desc), Some(at)) => Some((at, spatial(desc))),
            (None, Some(at)) => Some((at, Spatial::default())),
            (_, None) => None,
        };
        ContainerVoice {
            handle,
            container: asset.to_owned(),
            group: loaded.group,
            limit: container.voice_limit,
            priority: container.priority,
            bus: container
                .bus
                .as_deref()
                .and_then(Bus::parse)
                .unwrap_or(Bus::Sfx),
            path: root.join(&container.variations[choice.variation].path),
            volume: choice.volume * volume.max(0.0),
            pitch: choice.pitch,
            place,
            looping: container.looping,
            length: loaded.lengths[choice.variation],
        }
    };
    world
        .resource_mut::<SoundRandom>()
        .expect("inserted above")
        .0 = rng;
    if let Some(audio) = world.resource_mut::<Audio>() {
        audio.play_container(voice);
    }
}

fn spatial(desc: SpatialDesc) -> Spatial {
    Spatial {
        min_distance: desc.min_distance,
        max_distance: desc.max_distance,
        rolloff: match desc.rolloff {
            RolloffDesc::Inverse => Rolloff::Inverse,
            RolloffDesc::Linear => Rolloff::Linear,
        },
    }
}

/// The file a container chose for a voice, relative to the asset directory: for tools.
pub fn variation_path(world: &World, asset: &str, variation: usize) -> Option<PathBuf> {
    let loaded = world.resource::<SoundContainers>()?.loaded.get(asset)?;
    Some(PathBuf::from(
        &loaded.container.variations.get(variation)?.path,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loaded(text: &str) -> Loaded {
        Loaded {
            container: SoundContainer::parse(text).unwrap(),
            group: 1,
            lengths: vec![1.0; 4],
            next: 0,
            bag: Vec::new(),
            last: None,
        }
    }

    const FOUR: &str =
        r#"(variations: [(path: "a.wav"), (path: "b.wav"), (path: "c.wav"), (path: "d.wav")],"#;

    #[test]
    fn the_same_seed_gives_the_same_choices_and_another_does_not() {
        let run = |seed: u64| {
            let mut container = loaded(&format!("{FOUR} pitch: (0.9, 1.1), volume: (0.5, 1.0))"));
            let mut rng = SoundRandom::for_seed(seed).0;
            (0..20)
                .map(|_| choose(&mut container, &mut rng))
                .collect::<Vec<_>>()
        };
        assert_eq!(run(7), run(7));
        assert_ne!(run(7), run(8));
        for choice in run(7) {
            assert!((0.9..=1.1).contains(&choice.pitch));
            assert!((0.5..=1.0).contains(&choice.volume));
        }
    }

    #[test]
    fn modes_choose_as_they_say() {
        let mut rng = Rng::new(3);
        let mut sequence = loaded(&format!("{FOUR} mode: Sequence)"));
        let order: Vec<usize> = (0..6)
            .map(|_| choose(&mut sequence, &mut rng).variation)
            .collect();
        assert_eq!(order, [0, 1, 2, 3, 0, 1]);
        let mut shuffle = loaded(&format!("{FOUR} mode: Shuffle)"));
        let picks: Vec<usize> = (0..12)
            .map(|_| choose(&mut shuffle, &mut rng).variation)
            .collect();
        for bag in picks.chunks(4) {
            let mut sorted = bag.to_vec();
            sorted.sort();
            assert_eq!(sorted, [0, 1, 2, 3], "every file once a bag: {picks:?}");
        }
        assert!(
            picks.windows(2).all(|w| w[0] != w[1]),
            "no repeat across bags"
        );
        let mut random = loaded(&format!("{FOUR} avoid_repeat: true)"));
        let picks: Vec<usize> = (0..200)
            .map(|_| choose(&mut random, &mut rng).variation)
            .collect();
        assert!(picks.windows(2).all(|w| w[0] != w[1]));
        let mut weighted =
            loaded(r#"(variations: [(path: "a.wav", weight: 0.0), (path: "b.wav", weight: 3.0)])"#);
        assert!((0..50).all(|_| choose(&mut weighted, &mut rng).variation == 1));
    }

    #[test]
    fn bad_containers_say_why() {
        assert!(
            SoundContainer::parse("(variations: [])")
                .unwrap_err()
                .contains("at least one")
        );
        assert!(
            SoundContainer::parse(r#"(variations: [(path: "a.wav")], bus: "nowhere")"#)
                .unwrap_err()
                .contains("nowhere")
        );
    }
}
