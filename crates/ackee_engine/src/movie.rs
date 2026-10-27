//! The movie render (Phase 81c): what `ackee render --sequence` writes besides its PNG frames.
//!
//! [`App::run_movie`](crate::App::run_movie) accumulates each frame from its sub-frames as
//! [`App::run_capture`](crate::App::run_capture) does -- anti-aliasing and motion blur in one,
//! by averaging real steps of the simulation jittered inside their pixels -- and hands every
//! finished frame here:
//!
//! - **EXR** ([`write_exr`]), half or full float, one file a frame: the scene's linear light
//!   before the post chain (`R`, `G`, `B`, `A`), the finished frame in linear light
//!   (`display.R`, `display.G`, `display.B`), and the passes asked for: `Z` (view depth in
//!   metres, always full float), `normal.X`/`Y`/`Z` (world space), `motion.X`/`Y` (pixels
//!   over the frame, x right and y down, as compositors take them) and `id` (an unsigned id
//!   per object, the FNV-1a hash of its path; [`ObjectIds`] keeps the names). Written without
//!   threads and with sorted channels, so the same frame is the same bytes.
//! - **Burn-ins** ([`burn_in`]): the title, shot, lens, frame and timecode drawn into the PNG
//!   with a bitmap font of the engine's own, after the accumulation, so they are sharp and the
//!   EXR stays clean.
//!
//! Nothing reads a clock: the step is fixed, the jitter is a function of the sample, and the
//! files are written in a fixed order, so two renders of the same sequence are the same bytes.

use std::collections::BTreeMap;
use std::path::Path;

use ackee_asset::ImageData;
use ackee_ecs::{Entity, World};
use ackee_render::{CapturePassSet, CapturePasses};

/// The precision an EXR's colours, normals and motion are written at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExrPrecision {
    Half,
    Float,
}

impl ExrPrecision {
    /// `half` or `float` (`full` and `f32` too), as `ackee render --exr` takes it.
    pub fn named(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "half" | "f16" => Some(Self::Half),
            "float" | "full" | "f32" => Some(Self::Float),
            _ => None,
        }
    }
}

/// What a movie render writes and how.
#[derive(Debug, Clone, PartialEq)]
pub struct MovieOptions {
    /// Sub-frames each frame is accumulated from.
    pub samples: u32,
    /// Frames a second: the step each frame moves the game by.
    pub fps: f32,
    /// EXR frames beside the PNGs, at this precision.
    pub exr: Option<ExrPrecision>,
    /// The passes read beside the frame (read on the middle sub-frame).
    pub passes: CapturePassSet,
    /// Burn-ins on the PNGs, under this title.
    pub burn_in: Option<String>,
}

impl Default for MovieOptions {
    fn default() -> Self {
        Self {
            samples: 1,
            fps: 60.0,
            exr: None,
            passes: CapturePassSet::default(),
            burn_in: None,
        }
    }
}

/// Parses a pass list as `ackee render --passes` takes it: `depth`, `normals`, `motion`, `id`
/// (or `all`), separated by commas. `beauty` is always written and is accepted.
pub fn parse_passes(list: &str) -> Result<CapturePassSet, String> {
    let mut set = CapturePassSet::default();
    for name in list.split(',').map(str::trim).filter(|n| !n.is_empty()) {
        match name.to_ascii_lowercase().as_str() {
            "beauty" => {}
            "depth" | "z" => set.depth = true,
            "normals" | "normal" | "n" => set.normals = true,
            "motion" | "velocity" => set.motion = true,
            "id" | "ids" | "object_id" | "object_ids" => set.object_ids = true,
            "all" => {
                set = CapturePassSet {
                    depth: true,
                    normals: true,
                    motion: true,
                    object_ids: true,
                }
            }
            other => {
                return Err(format!(
                    "no pass `{other}`; there are beauty, depth, normals, motion and id"
                ));
            }
        }
    }
    Ok(set)
}

/// What a frame showed, for its burn-ins and its passes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FrameInfo {
    /// The frame's index from the start of the render.
    pub index: u64,
    /// Frames a second.
    pub fps: f32,
    /// The playing sequence's time, where one plays.
    pub sequence_time: Option<f32>,
    /// The shot the sequence is in.
    pub shot: Option<String>,
    /// The active camera's lens, as a burn-in says it.
    pub lens: Option<String>,
    /// The active camera's near and far planes, for turning depth into metres.
    pub planes: Option<(f32, f32)>,
}

impl FrameInfo {
    /// What the world shows now: the first playing sequence's time and shot, and the active
    /// camera's lens and planes.
    pub fn of(world: &World, index: u64, fps: f32) -> Self {
        let sequence = world
            .resource::<crate::sequences::Sequences>()
            .and_then(|s| s.playing.first());
        let camera = world
            .query_ref::<(Entity, &ackee_render::Camera)>()
            .find(|(_, c)| c.active)
            .map(|(_, c)| *c);
        Self {
            index,
            fps,
            sequence_time: sequence.map(|s| s.time),
            shot: sequence.and_then(|s| s.desc.shot_at(s.time).map(|shot| shot.name.clone())),
            lens: camera.map(|c| match c.physical {
                Some(lens) => format!(
                    "{:.0}MM F/{:.1} FOCUS {:.2}M",
                    lens.focal_length, lens.aperture, lens.focus_distance
                ),
                None => format!("FOV {:.1}", c.fov_y().to_degrees()),
            }),
            planes: camera.map(|c| (c.near, c.far)),
        }
    }

    /// `HH:MM:SS:FF` at the render's rate.
    pub fn timecode(&self) -> String {
        let rate = self.fps.round().max(1.0) as u64;
        let (frames, seconds) = (self.index % rate, self.index / rate);
        format!(
            "{:02}:{:02}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60,
            frames
        )
    }
}

/// One finished frame of a movie render.
#[derive(Debug)]
pub struct MovieFrame<'a> {
    pub info: FrameInfo,
    /// The finished frame, sRGB, as the PNG is written (before burn-ins).
    pub display: &'a ImageData,
    /// The same in linear light, RGBA.
    pub display_linear: &'a [f32],
    /// The scene's linear light before the post chain, accumulated, where an EXR is written.
    pub hdr: Option<&'a [[f32; 4]]>,
    /// The passes read on the middle sub-frame.
    pub passes: CapturePasses,
    /// Each pixel's object id (see [`ObjectIds`]), where ids were asked for.
    pub ids: Option<Vec<u32>>,
}

/// Object ids as an EXR's `id` channel holds them: the FNV-1a hash of each entity's path
/// (its name and its ancestors', as a sequence names it), never 0, so an object keeps its id
/// from frame to frame and from render to render; and the names, for a compositor.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ObjectIds {
    pub names: BTreeMap<u32, String>,
}

impl ObjectIds {
    /// The ids of a frame's pixels, remembering each id's name.
    pub fn assign(&mut self, world: &World, pixels: &[Option<Entity>]) -> Vec<u32> {
        let mut cache: BTreeMap<u64, u32> = BTreeMap::new();
        pixels
            .iter()
            .map(|pixel| {
                let Some(entity) = pixel else {
                    return 0;
                };
                if let Some(&id) = cache.get(&entity.to_bits()) {
                    return id;
                }
                let path = entity_path(world, *entity)
                    .unwrap_or_else(|| format!("entity {}", entity.to_bits()));
                let id = fnv1a(path.as_bytes()).max(1);
                self.names.entry(id).or_insert(path);
                cache.insert(entity.to_bits(), id);
                id
            })
            .collect()
    }

    /// The names as JSON: `{ "<id>": "<path>", ... }` in id order.
    pub fn to_json(&self) -> String {
        let map: serde_json::Map<String, serde_json::Value> = self
            .names
            .iter()
            .map(|(id, name)| (id.to_string(), serde_json::Value::String(name.clone())))
            .collect();
        serde_json::to_string_pretty(&map).unwrap_or_default()
    }
}

fn fnv1a(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c_9dc5u32, |h, &b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    })
}

/// An entity's path: its name and its ancestors', from the top, joined by `/`.
fn entity_path(world: &World, entity: Entity) -> Option<String> {
    let mut names = Vec::new();
    let mut current = Some(entity);
    while let Some(e) = current {
        names.push(world.get::<ackee_scene::Name>(e)?.0.clone());
        current = ackee_scene::hierarchy::parent(world, e);
    }
    names.reverse();
    Some(names.join("/"))
}

/// The depth buffer's value as metres along the view, for a perspective camera's planes;
/// [`BACKGROUND_DEPTH`] where nothing was drawn.
pub fn view_depth(depth: f32, near: f32, far: f32) -> f32 {
    if depth >= 1.0 {
        return BACKGROUND_DEPTH;
    }
    near * far / (far - depth * (far - near))
}

/// The `Z` of a pixel nothing was drawn at, as most renderers write it.
pub const BACKGROUND_DEPTH: f32 = 1.0e10;

/// Writes one frame's EXR: its colours and its passes, as the module says.
pub fn write_exr(
    path: &Path,
    frame: &MovieFrame<'_>,
    precision: ExrPrecision,
) -> Result<(), String> {
    use exr::prelude::*;
    let (width, height) = (frame.display.width as usize, frame.display.height as usize);
    let pixels = width * height;
    let samples = |values: Vec<f32>| match precision {
        ExrPrecision::Half => FlatSamples::F16(values.into_iter().map(f16::from_f32).collect()),
        ExrPrecision::Float => FlatSamples::F32(values),
    };
    let mut channels: Vec<AnyChannel<FlatSamples>> = Vec::new();
    // The scene's light, or the finished frame's where the scene's was not read.
    let hdr: Vec<[f32; 4]> = match frame.hdr {
        Some(hdr) => hdr.to_vec(),
        None => frame
            .display_linear
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| [c[0], c[1], c[2], 1.0])
            .collect(),
    };
    if hdr.len() != pixels {
        return Err(format!("the frame has {} pixels, not {pixels}", hdr.len()));
    }
    for (c, name) in ["R", "G", "B"].iter().enumerate() {
        channels.push(AnyChannel::new(
            *name,
            samples(hdr.iter().map(|p| p[c]).collect()),
        ));
    }
    channels.push(AnyChannel::new("A", samples(vec![1.0; pixels])));
    for (c, name) in ["display.R", "display.G", "display.B"].iter().enumerate() {
        channels.push(AnyChannel::new(
            *name,
            samples(
                frame
                    .display_linear
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|p| p[c])
                    .collect(),
            ),
        ));
    }
    let passes = &frame.passes;
    let same_size = passes.width as usize == width && passes.height as usize == height;
    if let (Some(depth), true) = (&passes.depth, same_size) {
        let (near, far) = frame.info.planes.unwrap_or((0.1, 1000.0));
        channels.push(AnyChannel::new(
            "Z",
            FlatSamples::F32(depth.iter().map(|&d| view_depth(d, near, far)).collect()),
        ));
    }
    if let (Some(normals), true) = (&passes.normals, same_size) {
        let drawn = |i: usize| passes.depth.as_ref().is_none_or(|d| d[i] < 1.0);
        for (c, name) in ["normal.X", "normal.Y", "normal.Z"].iter().enumerate() {
            channels.push(AnyChannel::new(
                *name,
                samples(
                    normals
                        .iter()
                        .enumerate()
                        .map(|(i, n)| if drawn(i) { n[c] } else { 0.0 })
                        .collect(),
                ),
            ));
        }
    }
    if let (Some(motion), true) = (&passes.motion, same_size) {
        let (half_w, half_h) = (width as f32 * 0.5, height as f32 * 0.5);
        channels.push(AnyChannel::new(
            "motion.X",
            samples(motion.iter().map(|m| m[0] * half_w).collect()),
        ));
        channels.push(AnyChannel::new(
            "motion.Y",
            samples(motion.iter().map(|m| -m[1] * half_h).collect()),
        ));
    }
    if let (Some(ids), true) = (&frame.ids, same_size) {
        channels.push(AnyChannel::new("id", FlatSamples::U32(ids.clone())));
    }
    let attributes = LayerAttributes {
        software_name: Some(Text::from("Ackee Engine")),
        ..LayerAttributes::default()
    };
    let layer = Layer::new(
        (width, height),
        attributes,
        Encoding::SMALL_LOSSLESS,
        AnyChannels::sort(SmallVec::from_vec(channels)),
    );
    Image::from_layer(layer)
        .write()
        .non_parallel()
        .to_file(path)
        .map_err(|e| format!("cannot write {}: {e}", path.display()))
}

/// Draws the burn-ins into a frame: the title and shot top left, the lens top right, the
/// frame number bottom left and the timecode bottom right, white on a darkened band.
pub fn burn_in(image: &mut ImageData, title: &str, info: &FrameInfo) {
    let scale = (image.height / 360).max(1);
    let line = (GLYPH_H + 4) * scale;
    let band = line + 2 * scale;
    let (w, h) = (image.width, image.height);
    if h < band * 2 + 1 || w < 8 {
        return;
    }
    darken(image, 0, band);
    darken(image, h - band, h);
    let mut top_left = title.to_owned();
    if let Some(shot) = &info.shot {
        top_left = format!("{top_left}  {shot}");
    }
    let margin = 4 * scale;
    let y_top = 2 * scale + scale;
    let y_bottom = h - band + 2 * scale + scale;
    draw_text(image, margin, y_top, scale, &top_left);
    if let Some(lens) = &info.lens {
        let x = w.saturating_sub(margin + text_width(lens, scale));
        draw_text(image, x, y_top, scale, lens);
    }
    let frame = match info.sequence_time {
        Some(time) => format!("FRAME {:05}  SEQ {time:.3}S", info.index),
        None => format!("FRAME {:05}", info.index),
    };
    draw_text(image, margin, y_bottom, scale, &frame);
    let timecode = format!("TC {}", info.timecode());
    let x = w.saturating_sub(margin + text_width(&timecode, scale));
    draw_text(image, x, y_bottom, scale, &timecode);
}

/// Halves the light of rows `from..to`, so white text reads over anything.
fn darken(image: &mut ImageData, from: u32, to: u32) {
    let row = image.width as usize * 4;
    for y in from..to.min(image.height) {
        let start = y as usize * row;
        for px in image.rgba8[start..start + row].as_chunks_mut::<4>().0 {
            for c in &mut px[..3] {
                *c /= 2;
            }
        }
    }
}

const GLYPH_W: u32 = 5;
const GLYPH_H: u32 = 7;
/// Pixels from one glyph to the next, before scaling.
const ADVANCE: u32 = GLYPH_W + 1;

fn text_width(text: &str, scale: u32) -> u32 {
    text.chars().count() as u32 * ADVANCE * scale
}

fn draw_text(image: &mut ImageData, x: u32, y: u32, scale: u32, text: &str) {
    for (i, c) in text.chars().enumerate() {
        let rows = glyph(c);
        let left = x + i as u32 * ADVANCE * scale;
        for (row, bits) in rows.iter().enumerate() {
            for col in 0..GLYPH_W {
                if bits & (1 << (GLYPH_W - 1 - col)) == 0 {
                    continue;
                }
                for dy in 0..scale {
                    for dx in 0..scale {
                        let (px, py) = (left + col * scale + dx, y + row as u32 * scale + dy);
                        if px < image.width && py < image.height {
                            let at = (py as usize * image.width as usize + px as usize) * 4;
                            image.rgba8[at..at + 3].copy_from_slice(&[255, 255, 255]);
                        }
                    }
                }
            }
        }
    }
}

/// A 5 by 7 bitmap glyph, a row a byte with the leftmost pixel in bit 4. Lowercase letters
/// are drawn as capitals; a character the font has not got is a question mark.
fn glyph(c: char) -> [u8; 7] {
    match c.to_ascii_uppercase() {
        ' ' => [0; 7],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
        '3' => [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        'A' => [0x0E, 0x11, 0x11, 0x11, 0x1F, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x11, 0x19, 0x15, 0x13, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x15, 0x0A],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x11, 0x0A, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        ':' => [0x00, 0x0C, 0x0C, 0x00, 0x0C, 0x0C, 0x00],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        ',' => [0x00, 0x00, 0x00, 0x00, 0x0C, 0x04, 0x08],
        '/' => [0x00, 0x01, 0x02, 0x04, 0x08, 0x10, 0x00],
        '\\' => [0x00, 0x10, 0x08, 0x04, 0x02, 0x01, 0x00],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        '[' => [0x0E, 0x08, 0x08, 0x08, 0x08, 0x08, 0x0E],
        ']' => [0x0E, 0x02, 0x02, 0x02, 0x02, 0x02, 0x0E],
        '%' => [0x18, 0x19, 0x02, 0x04, 0x08, 0x13, 0x03],
        '#' => [0x0A, 0x0A, 0x1F, 0x0A, 0x1F, 0x0A, 0x0A],
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        '=' => [0x00, 0x00, 0x1F, 0x00, 0x1F, 0x00, 0x00],
        '|' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        '\'' => [0x0C, 0x04, 0x08, 0x00, 0x00, 0x00, 0x00],
        '!' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x00, 0x04],
        '&' => [0x0C, 0x12, 0x14, 0x08, 0x15, 0x12, 0x0D],
        _ => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x00, 0x04],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passes_parse_by_name() {
        let set = parse_passes("beauty, depth,id").unwrap();
        assert!(set.depth && set.object_ids && !set.normals && !set.motion);
        assert!(parse_passes("all").unwrap().motion);
        assert!(parse_passes("albedo").is_err());
    }

    #[test]
    fn timecode_counts_frames_at_the_rate() {
        let info = FrameInfo {
            index: 24 * 61 + 5,
            fps: 24.0,
            ..Default::default()
        };
        assert_eq!(info.timecode(), "00:01:01:05");
    }

    #[test]
    fn depth_turns_into_metres() {
        let (near, far) = (0.1, 100.0);
        assert!((view_depth(0.0, near, far) - near).abs() < 1e-6);
        assert!((view_depth(0.999_999, near, far) - far).abs() < 1.0);
        assert_eq!(view_depth(1.0, near, far), BACKGROUND_DEPTH);
    }

    #[test]
    fn burn_ins_draw_white_over_a_darkened_band_and_leave_the_middle() {
        let mut image = ImageData {
            width: 640,
            height: 360,
            rgba8: vec![200; 640 * 360 * 4],
        };
        let info = FrameInfo {
            index: 42,
            fps: 24.0,
            shot: Some("Close up".into()),
            lens: Some("35MM F/2.8".into()),
            ..Default::default()
        };
        burn_in(&mut image, "OPENING", &info);
        let pixel = |x: u32, y: u32| {
            let at = ((y * 640 + x) * 4) as usize;
            [image.rgba8[at], image.rgba8[at + 1], image.rgba8[at + 2]]
        };
        assert_eq!(pixel(320, 180), [200; 3], "the picture is left alone");
        assert_eq!(pixel(1, 1), [100; 3], "the band is darkened");
        let whites = image
            .rgba8
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[..3] == [255, 255, 255])
            .count();
        assert!(whites > 200, "{whites}");
    }

    #[test]
    fn an_exr_round_trips_its_channels_and_is_the_same_bytes_twice() {
        let (w, h) = (4u32, 3u32);
        let display = ImageData {
            width: w,
            height: h,
            rgba8: vec![128; (w * h * 4) as usize],
        };
        let linear: Vec<f32> = (0..w * h * 4).map(|i| i as f32 / 48.0).collect();
        let hdr: Vec<[f32; 4]> = (0..w * h).map(|i| [i as f32, 0.5, 2.0, 1.0]).collect();
        let passes = CapturePasses {
            width: w,
            height: h,
            depth: Some(vec![0.5; (w * h) as usize]),
            normals: Some(vec![[0.0, 1.0, 0.0]; (w * h) as usize]),
            motion: Some(vec![[0.5, -0.5]; (w * h) as usize]),
            object_ids: None,
        };
        let frame = MovieFrame {
            info: FrameInfo {
                planes: Some((0.1, 100.0)),
                ..Default::default()
            },
            display: &display,
            display_linear: &linear,
            hdr: Some(&hdr),
            passes,
            ids: Some((0..w * h).collect()),
        };
        let dir = std::env::temp_dir().join("ackee_movie_exr_test");
        std::fs::create_dir_all(&dir).unwrap();
        for precision in [ExrPrecision::Half, ExrPrecision::Float] {
            let (a, b) = (dir.join("a.exr"), dir.join("b.exr"));
            write_exr(&a, &frame, precision).unwrap();
            write_exr(&b, &frame, precision).unwrap();
            assert_eq!(std::fs::read(&a).unwrap(), std::fs::read(&b).unwrap());
            use exr::prelude::*;
            let image = read_all_flat_layers_from_file(&a).unwrap();
            let layer = &image.layer_data[0];
            let names: Vec<String> = layer
                .channel_data
                .list
                .iter()
                .map(|c| c.name.to_string())
                .collect();
            for want in [
                "R",
                "G",
                "B",
                "A",
                "display.R",
                "Z",
                "normal.Y",
                "motion.X",
                "motion.Y",
                "id",
            ] {
                assert!(names.iter().any(|n| n == want), "{want} in {names:?}");
            }
            let channel = |name: &str| {
                &layer
                    .channel_data
                    .list
                    .iter()
                    .find(|c| c.name.to_string() == name)
                    .unwrap()
                    .sample_data
            };
            match (precision, channel("R")) {
                (ExrPrecision::Half, FlatSamples::F16(r)) => assert_eq!(r[5].to_f32(), 5.0),
                (ExrPrecision::Float, FlatSamples::F32(r)) => assert_eq!(r[5], 5.0),
                (_, other) => panic!("{precision:?} wrote {other:?}"),
            }
            let FlatSamples::F32(z) = channel("Z") else {
                panic!("Z is full float");
            };
            assert!((z[0] - view_depth(0.5, 0.1, 100.0)).abs() < 1e-4);
            let FlatSamples::U32(ids) = channel("id") else {
                panic!("id is u32");
            };
            assert_eq!(ids[7], 7);
            // Motion in pixels, y down: half the frame's width to the right is two pixels.
            let mx = channel("motion.X").value_by_flat_index(0).to_f32();
            let my = channel("motion.Y").value_by_flat_index(0).to_f32();
            assert_eq!((mx, my), (1.0, 0.75));
        }
    }
}
