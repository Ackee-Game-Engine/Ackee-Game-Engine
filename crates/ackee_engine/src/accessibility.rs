//! Accessibility (Phase 59e): captions, colour-vision filters, the UI scale, and the
//! settings games read for reduced motion and hold-to-toggle. They live in the player's
//! settings (`player_settings.ron`), by these names, so an options menu sets them with the
//! settings calls every game already has:
//!
//! | Setting | Meaning |
//! | --- | --- |
//! | `accessibility.captions` | 1 (the default) shows captions, 0 hides them |
//! | `accessibility.caption_size` | caption text size in UI units (default 28) |
//! | `accessibility.caption_background` | the caption box's opacity, 0 to 1 (default 0.6) |
//! | `accessibility.color_vision` | 0 normal, 1 protanopia, 2 deuteranopia, 3 tritanopia |
//! | `accessibility.color_vision_simulate` | 1 shows what the deficiency sees instead of correcting for it |
//! | `accessibility.color_vision_strength` | 0 to 1 (default 1) |
//! | `accessibility.ui_scale` | every canvas's scale (default 1, from 0.5 to 2) |
//! | `accessibility.reduce_motion` | 1 asks the game for less motion (shake, flashes, parallax) |
//! | `accessibility.hold_to_toggle` | 1 asks the game to turn holds into toggles |
//!
//! Captions come from `captions.ron` beside the scene, a map of sound files to the line each
//! one says (`(speaker: Some("Ada"), text: "dialogue.ada.1", seconds: 2.5)`, the text a string
//! key or the line itself), shown whenever the sound plays; and from gameplay
//! (`caption_show`, ABI 1.40).

use std::collections::BTreeMap;
use std::path::Path;

use ackee_ecs::World;
use ackee_render::Renderer;
use ackee_render::color_vision::{ColorVision, VisionFilter};
use ackee_scene::PlayerSettings;
use ackee_scene::ui::{TextAlign, UiCanvas};
use serde::{Deserialize, Serialize};

/// The captions file, beside the scene.
pub const CAPTIONS_FILE: &str = "captions.ron";

/// One sound's caption.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CaptionDesc {
    #[serde(default)]
    pub speaker: Option<String>,
    /// A string key, or the line itself.
    pub text: String,
    /// How long it shows.
    pub seconds: f32,
}

/// A caption on screen.
#[derive(Debug, Clone, PartialEq)]
pub struct ActiveCaption {
    pub speaker: Option<String>,
    pub text: String,
    pub remaining: f32,
}

/// The run's captions: the table, what is showing, and every line shown so far (for reports).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Captions {
    pub table: BTreeMap<String, CaptionDesc>,
    pub active: Vec<ActiveCaption>,
    pub shown: Vec<String>,
    /// How many of the audio's played sounds have been looked at.
    seen: usize,
}

impl Captions {
    /// Shows a line for `seconds`: the text a string key or the line itself, in the run's
    /// locale.
    pub fn show(
        &mut self,
        strings: Option<&mut ackee_scene::strings::Strings>,
        speaker: Option<String>,
        text: &str,
        seconds: f32,
    ) {
        let text = match strings {
            Some(strings)
                if strings
                    .tables
                    .values()
                    .any(|t| t.entries.contains_key(text)) =>
            {
                strings.get(text, &[])
            }
            _ => text.to_owned(),
        };
        self.shown.push(match &speaker {
            Some(speaker) => format!("{speaker}: {text}"),
            None => text.clone(),
        });
        self.active.push(ActiveCaption {
            speaker,
            text,
            remaining: seconds.max(0.0),
        });
    }
}

fn setting(world: &World, name: &str, default: f64) -> f64 {
    world
        .resource::<PlayerSettings>()
        .and_then(|s| s.values.get(name).copied())
        .unwrap_or(default)
}

/// Reads the captions table beside the scene, once.
pub fn install(world: &mut World, asset_root: &Path) {
    if world.resource::<Captions>().is_some() {
        return;
    }
    let path = asset_root.join(CAPTIONS_FILE);
    let table = match ackee_vfs::read_to_string(&path) {
        Ok(text) => ron::from_str::<BTreeMap<String, CaptionDesc>>(&text).unwrap_or_else(|error| {
            ackee_core::log::error!(%error, "captions.ron not read");
            BTreeMap::new()
        }),
        Err(_) => BTreeMap::new(),
    };
    world.insert_resource(Captions {
        table,
        ..Default::default()
    });
}

/// Every frame: the player's settings applied (the colour filter, the UI scale), sounds that
/// just played captioned, captions aged, and those still showing drawn.
pub fn update_accessibility(world: &mut World) {
    let vision = ColorVision::from_setting(setting(world, "accessibility.color_vision", 0.0));
    let filter = if setting(world, "accessibility.color_vision_simulate", 0.0) > 0.5 {
        VisionFilter::Simulate
    } else {
        VisionFilter::Correct
    };
    let strength = setting(world, "accessibility.color_vision_strength", 1.0) as f32;
    let matrix = vision.matrix(filter, strength);
    if let Some(renderer) = world.resource_mut::<Renderer>() {
        renderer.set_color_vision(matrix);
    }
    let scale = setting(world, "accessibility.ui_scale", 1.0).clamp(0.5, 2.0) as f32;
    if let Some(canvas) = world.resource_mut::<UiCanvas>() {
        canvas.ui_scale = scale;
    }

    let dt = world
        .resource::<ackee_core::Time>()
        .map_or(0.0, |t| t.delta_secs());
    if world.resource::<Captions>().is_none() {
        return;
    }
    // Sounds that played since the last frame, by their paths relative to the asset root.
    let played: Vec<String> = world
        .resource::<ackee_audio::Audio>()
        .map(|audio| {
            let seen = world.resource::<Captions>().map_or(0, |c| c.seen);
            audio
                .played()
                .iter()
                .skip(seen)
                .map(|s| s.path.to_string_lossy().replace('\\', "/"))
                .collect()
        })
        .unwrap_or_default();
    let mut captions = world.remove_resource::<Captions>().expect("checked above");
    // Gameplay's own (ABI 1.40), in the order it asked.
    let requested = world
        .resource_mut::<ackee_script_host::CaptionRequests>()
        .map(|r| std::mem::take(&mut r.0))
        .unwrap_or_default();
    for (speaker, text, seconds) in requested {
        captions.show(
            world.resource_mut::<ackee_scene::strings::Strings>(),
            speaker,
            &text,
            seconds,
        );
    }
    captions.seen += played.len();
    for path in played {
        let found = captions
            .table
            .iter()
            .find(|(file, _)| path.ends_with(file.as_str()))
            .map(|(_, desc)| desc.clone());
        if let Some(desc) = found {
            captions.show(
                world.resource_mut::<ackee_scene::strings::Strings>(),
                desc.speaker,
                &desc.text,
                desc.seconds,
            );
        }
    }
    for caption in &mut captions.active {
        caption.remaining -= dt;
    }
    captions.active.retain(|c| c.remaining > 0.0);
    if setting(world, "accessibility.captions", 1.0) > 0.5 {
        draw(world, &captions);
    }
    world.insert_resource(captions);
}

/// The captions still showing, newest at the bottom, in a box across the bottom of the screen.
fn draw(world: &mut World, captions: &Captions) {
    if captions.active.is_empty() {
        return;
    }
    let size = setting(world, "accessibility.caption_size", 28.0).clamp(12.0, 72.0) as f32;
    let background = setting(world, "accessibility.caption_background", 0.6).clamp(0.0, 1.0) as f32;
    let Some(canvas) = world.resource_mut::<UiCanvas>() else {
        return;
    };
    let [width, height] = canvas.screen_size();
    let line = size * 1.3;
    let lines = captions.active.len() as f32;
    let top = height - 40.0 - line * lines;
    canvas.rounded_rect(
        [width * 0.15, top - 10.0, width * 0.7, line * lines + 20.0],
        8.0,
        [0.0, 0.0, 0.0, background],
    );
    for (i, caption) in captions.active.iter().enumerate() {
        let text = match &caption.speaker {
            Some(speaker) => format!("{speaker}: {}", caption.text),
            None => caption.text.clone(),
        };
        canvas.text_box(
            [width * 0.5, top + line * i as f32],
            size,
            [1.0, 1.0, 1.0, 1.0],
            TextAlign::Center,
            0,
            width * 0.68,
            text,
        );
    }
}
