//! Music on the beat from gameplay (Phase 40e): `*.music.ron` tracks, transitions, stingers
//! and intensity, through the request queue. The timing is the audio crate's
//! ([`ackee_audio::music`]).
//!
//! ```ron
//! (
//!     bpm: 120.0,
//!     beats_per_bar: 4,
//!     bus: "music",
//!     stems: [
//!         (path: "music/explore_pads.ogg"),                     // always at full
//!         (path: "music/explore_drums.ogg", fade: Some((0.2, 0.5))), // in as intensity rises
//!         (path: "music/combat_brass.ogg", fade: Some((0.6, 0.9))),
//!     ],
//! )
//! ```

use std::collections::BTreeMap;
use std::path::Path;

use ackee_ecs::World;
use serde::Deserialize;

use crate::audio::{Audio, Bus, MusicTrack, Quantize, Tempo};

/// One stem of a `*.music.ron` track.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct StemDesc {
    pub path: String,
    /// The intensities it fades in across (out, when the first is larger); always at full
    /// when left out.
    #[serde(default)]
    pub fade: Option<(f32, f32)>,
}

/// A `*.music.ron` asset.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct MusicDesc {
    pub bpm: f64,
    #[serde(default = "four")]
    pub beats_per_bar: u32,
    #[serde(default)]
    pub bus: Option<String>,
    pub stems: Vec<StemDesc>,
}

fn four() -> u32 {
    4
}

impl MusicDesc {
    /// Reads and checks a track's text.
    pub fn parse(text: &str) -> Result<Self, String> {
        let desc: Self = ron::from_str(text).map_err(|e| e.to_string())?;
        if !(desc.bpm.is_finite() && desc.bpm >= 1.0 && desc.bpm <= 1000.0) {
            return Err(format!("bpm {} is not between 1 and 1000", desc.bpm));
        }
        if desc.beats_per_bar == 0 {
            return Err("beats_per_bar is at least 1".into());
        }
        if desc.stems.is_empty() {
            return Err("a music track needs at least one stem".into());
        }
        if let Some(bus) = &desc.bus
            && Bus::parse(bus).is_none()
        {
            return Err(format!("bus `{bus}` is not one of the project's buses"));
        }
        Ok(desc)
    }

    /// The track the audio plays, its stems' paths under `root`.
    pub fn track(&self, name: &str, root: &Path) -> MusicTrack {
        MusicTrack {
            name: name.to_owned(),
            tempo: Tempo {
                bpm: self.bpm,
                beats_per_bar: self.beats_per_bar,
            },
            bus: self
                .bus
                .as_deref()
                .and_then(Bus::parse)
                .unwrap_or(Bus::Music),
            stems: self
                .stems
                .iter()
                .map(|stem| (root.join(&stem.path), stem.fade))
                .collect(),
        }
    }
}

/// The tracks loaded so far, by asset path.
#[derive(Debug, Default)]
pub struct MusicTracks(BTreeMap<String, MusicDesc>);

/// Plays the track at `asset` on `quantize` of what is playing; logs and plays nothing for an
/// asset that does not load.
pub fn play(world: &mut World, root: &Path, asset: &str, quantize: Quantize, fade: f32) {
    if world.resource::<MusicTracks>().is_none() {
        world.insert_resource(MusicTracks::default());
    }
    let tracks = world.resource_mut::<MusicTracks>().expect("inserted above");
    let first_time = !tracks.0.contains_key(asset);
    if first_time {
        let loaded = ackee_vfs::read_to_string(root.join(asset))
            .map_err(|e| e.to_string())
            .and_then(|text| MusicDesc::parse(&text));
        match loaded {
            Ok(desc) => {
                tracks.0.insert(asset.to_owned(), desc);
            }
            Err(error) => {
                ackee_core::log::error!(%error, asset, "cannot play the music");
                return;
            }
        }
    }
    let track = tracks.0[asset].track(asset, root);
    // A stem that streams is primed when its track is first loaded (Phase 83b): its first
    // half second read ahead, so the audio thread starts it without waiting on the disk.
    #[cfg(not(target_arch = "wasm32"))]
    if first_time && let Some(audio) = world.resource::<Audio>() {
        for (path, _) in &track.stems {
            if audio.will_stream(path)
                && let Err(error) = ackee_audio::prime_stream(path)
            {
                ackee_core::log::warn!(%error, path = %path.display(), "cannot prime a stream");
            }
        }
    }
    // The report's synth renders follow the music from the record (Phase 64).
    crate::synths::note_music(world, Some(track.tempo), quantize, fade);
    if let Some(audio) = world.resource_mut::<Audio>() {
        audio.music_play(track, quantize, fade);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_track_parses_and_bad_ones_say_why() {
        let desc = MusicDesc::parse(
            r#"(bpm: 96.0, stems: [(path: "a.ogg"), (path: "b.ogg", fade: Some((0.5, 0.9)))])"#,
        )
        .unwrap();
        assert_eq!(desc.beats_per_bar, 4);
        let track = desc.track("combat.music.ron", Path::new("assets"));
        assert_eq!(track.bus, Bus::Music);
        assert_eq!(
            track.stems[1],
            (Path::new("assets/b.ogg").to_path_buf(), Some((0.5, 0.9)))
        );
        assert!(MusicDesc::parse(r#"(bpm: 0.0, stems: [(path: "a.ogg")])"#).is_err());
        assert!(MusicDesc::parse(r#"(bpm: 90.0, stems: [])"#).is_err());
    }
}
