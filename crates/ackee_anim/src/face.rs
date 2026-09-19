//! Facial performances: fifty-two ARKit curves and the head's and eyes' rotations, where
//! they come from, and how they reach a character that may not have every shape.
//!
//! Everything a performance passes through is free and replaceable. Capture is a CSV: the
//! one Live Link Face records, or the plain one `tools/face_capture.py` writes from
//! MediaPipe's Face Landmarker, or anything else with ARKit column names. Lip sync is the
//! text Rhubarb Lip Sync prints. Nothing here links to any of them; they are file formats.
//!
//! - [`FacePerformance`] -- a clip (`*.facecap.ron`): frames at a fixed rate, stored as
//!   8-bit run-length curves so a minute of face fits in a few tens of kilobytes of text.
//! - [`FaceMap`] -- `*.facemap.ron`: which of a character's morph targets each ARKit shape
//!   drives, and through what curve, for rigs that lack shapes or name them differently.
//! - [`visemes_to_performance`] -- Rhubarb's mouth cues as a performance.
//! - [`encode_weights`] / [`decode_weights`] -- the face on the wire: 52 weights at 6 bits.

use std::collections::BTreeMap;
use std::path::Path;

use ackee_asset::face::{ARKIT_SHAPES, arkit_index};
use glam::{EulerRot, Quat};
use serde::{Deserialize, Serialize};

/// The suffix of a facial performance clip.
pub const FACECAP_SUFFIX: &str = ".facecap.ron";
/// The suffix of a face map.
pub const FACEMAP_SUFFIX: &str = ".facemap.ron";
/// The rate performances are stored at, frames per second.
pub const FACECAP_RATE: f32 = 60.0;

const SHAPES: usize = ARKIT_SHAPES.len();

/// One instant of a face.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FaceFrame {
    pub weights: [f32; SHAPES],
    /// Relative to the head's rest, in the character's space.
    pub head: Quat,
    pub left_eye: Quat,
    pub right_eye: Quat,
}

impl Default for FaceFrame {
    fn default() -> Self {
        Self {
            weights: [0.0; SHAPES],
            head: Quat::IDENTITY,
            left_eye: Quat::IDENTITY,
            right_eye: Quat::IDENTITY,
        }
    }
}

impl FaceFrame {
    fn lerp(&self, other: &Self, t: f32) -> Self {
        let mut weights = self.weights;
        for (weight, target) in weights.iter_mut().zip(&other.weights) {
            *weight += (target - *weight) * t;
        }
        Self {
            weights,
            head: self.head.slerp(other.head, t),
            left_eye: self.left_eye.slerp(other.left_eye, t),
            right_eye: self.right_eye.slerp(other.right_eye, t),
        }
    }
}

/// A recorded face.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FacePerformance {
    /// Frames per second.
    pub rate: f32,
    pub frames: Vec<FaceFrame>,
}

/// The file form of a [`FacePerformance`].
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FacecapFile {
    version: u32,
    rate: f32,
    frames: u32,
    /// Per ARKit shape, in [`ARKIT_SHAPES`] order: base64 of run-length pairs
    /// (count, value), 8 bits each. Shapes that never leave zero are empty strings.
    curves: Vec<String>,
    /// Base64 of yaw, pitch and roll per frame as little-endian `i16` hundredths of a
    /// degree; empty when the rotation never leaves identity.
    head: String,
    left_eye: String,
    right_eye: String,
}

impl FacePerformance {
    pub fn duration(&self) -> f32 {
        if self.rate > 0.0 {
            self.frames.len().saturating_sub(1) as f32 / self.rate
        } else {
            0.0
        }
    }

    /// The face at `time` seconds, held at the ends.
    pub fn sample(&self, time: f32) -> FaceFrame {
        let Some(last) = self.frames.len().checked_sub(1) else {
            return FaceFrame::default();
        };
        let position = (time * self.rate).clamp(0.0, last as f32);
        let index = position.floor() as usize;
        let next = (index + 1).min(last);
        self.frames[index].lerp(&self.frames[next], position - index as f32)
    }

    /// The file's text. Weights are rounded to 8 bits and rotations to hundredths of a
    /// degree here, so a saved and reloaded performance is the quantized one; saving that
    /// again gives the same text.
    pub fn to_ron(&self) -> String {
        let curves = (0..SHAPES)
            .map(|shape| {
                let values: Vec<u8> = self
                    .frames
                    .iter()
                    .map(|f| (f.weights[shape].clamp(0.0, 1.0) * 255.0).round() as u8)
                    .collect();
                if values.iter().all(|&v| v == 0) {
                    String::new()
                } else {
                    base64_encode(&run_lengths(&values))
                }
            })
            .collect();
        let rotations = |pick: fn(&FaceFrame) -> Quat| {
            if self
                .frames
                .iter()
                .all(|f| pick(f).abs_diff_eq(Quat::IDENTITY, 1e-6))
            {
                return String::new();
            }
            let bytes: Vec<u8> = self
                .frames
                .iter()
                .flat_map(|f| {
                    let (yaw, pitch, roll) = pick(f).to_euler(EulerRot::YXZ);
                    [yaw, pitch, roll]
                        .map(|angle| (angle.to_degrees() * 100.0).round() as i16)
                        .into_iter()
                        .flat_map(i16::to_le_bytes)
                })
                .collect();
            base64_encode(&bytes)
        };
        let file = FacecapFile {
            version: 1,
            rate: self.rate,
            frames: self.frames.len() as u32,
            curves,
            head: rotations(|f| f.head),
            left_eye: rotations(|f| f.left_eye),
            right_eye: rotations(|f| f.right_eye),
        };
        let config = ron::ser::PrettyConfig::new().struct_names(false);
        ron::ser::to_string_pretty(&file, config).expect("performances always serialize")
    }

    pub fn parse(text: &str, path: &Path) -> Result<Self, String> {
        let fail = |message: String| format!("`{}`: {message}", path.display());
        let file: FacecapFile = ron::from_str(text).map_err(|e| fail(e.to_string()))?;
        if file.version != 1 {
            return Err(fail(format!(
                "facecap version {} is not supported",
                file.version
            )));
        }
        if file.curves.len() != SHAPES {
            return Err(fail(format!(
                "{} curves, expected {SHAPES}",
                file.curves.len()
            )));
        }
        if file.rate.is_nan() || file.rate <= 0.0 {
            return Err(fail("the rate must be above zero".into()));
        }
        let count = file.frames as usize;
        let mut frames = vec![FaceFrame::default(); count];
        for (shape, curve) in file.curves.iter().enumerate() {
            if curve.is_empty() {
                continue;
            }
            let runs =
                base64_decode(curve).map_err(|e| fail(format!("{}: {e}", ARKIT_SHAPES[shape])))?;
            let mut frame = 0;
            for run in runs.as_chunks::<2>().0 {
                for _ in 0..run[0] {
                    if let Some(slot) = frames.get_mut(frame) {
                        slot.weights[shape] = f32::from(run[1]) / 255.0;
                    }
                    frame += 1;
                }
            }
            if frame != count {
                return Err(fail(format!(
                    "{} has {frame} frames, expected {count}",
                    ARKIT_SHAPES[shape]
                )));
            }
        }
        let mut rotations = |text: &str, put: fn(&mut FaceFrame, Quat)| -> Result<(), String> {
            if text.is_empty() {
                return Ok(());
            }
            let bytes = base64_decode(text).map_err(&fail)?;
            if bytes.len() != count * 6 {
                return Err(fail(
                    "a rotation track is not three angles per frame".into(),
                ));
            }
            for (frame, angles) in frames.iter_mut().zip(bytes.as_chunks::<6>().0) {
                let angle = |k: usize| {
                    (f32::from(i16::from_le_bytes([angles[k * 2], angles[k * 2 + 1]])) / 100.0)
                        .to_radians()
                };
                put(
                    frame,
                    Quat::from_euler(EulerRot::YXZ, angle(0), angle(1), angle(2)),
                );
            }
            Ok(())
        };
        rotations(&file.head, |f, q| f.head = q)?;
        rotations(&file.left_eye, |f, q| f.left_eye = q)?;
        rotations(&file.right_eye, |f, q| f.right_eye = q)?;
        Ok(Self {
            rate: file.rate,
            frames,
        })
    }

    /// Imports a capture CSV: Live Link Face's, or any with ARKit shape names as column
    /// headers (spelled any way [`arkit_index`] accepts) and a time column. Time is read
    /// from `time` or `seconds` (seconds), `timestamp_ms`, a `frame` column (at `rate`), or a
    /// Live Link `Timecode` (`HH:MM:SS:FF.fff`, at `rate`); without any, rows are `rate`
    /// apart. `rate` defaults to 60. Head and eye rotations are read from
    /// `HeadYaw`/`HeadPitch`/`HeadRoll` and the `LeftEye*`/`RightEye*` triples (spelled as
    /// loosely as the shapes; an angle that is missing is zero). They are radians, which is
    /// what ARKit reports -- unless any of them is larger than a full turn, in which case
    /// the whole file is read as degrees, because capture apps disagree and a head cannot
    /// turn six radians. A cell that is not a number is an error naming its row, not a face
    /// snapping to rest. The result is resampled to [`FACECAP_RATE`].
    pub fn from_csv(text: &str, rate: Option<f32>) -> Result<Self, String> {
        let source_rate = rate.unwrap_or(60.0);
        let mut lines = text.lines().filter(|line| !line.trim().is_empty());
        let header: Vec<String> = lines
            .next()
            .ok_or("the CSV is empty")?
            .trim_start_matches('\u{feff}')
            .split(',')
            .map(fold_header)
            .collect();
        let column = |name: &str| header.iter().position(|cell| cell == name);
        let shapes: Vec<(usize, usize)> = header
            .iter()
            .enumerate()
            .filter_map(|(at, cell)| arkit_index(cell).map(|shape| (at, shape)))
            .collect();
        if shapes.is_empty() {
            return Err("no column is named after an ARKit blendshape".into());
        }
        let triple = |prefix: &str| {
            let angles = ["yaw", "pitch", "roll"].map(|angle| column(&format!("{prefix}{angle}")));
            angles.iter().any(Option::is_some).then_some(angles)
        };
        let (head, left_eye, right_eye) = (triple("head"), triple("lefteye"), triple("righteye"));
        let rotation_columns: Vec<usize> = [head, left_eye, right_eye]
            .iter()
            .flatten()
            .flatten()
            .flatten()
            .copied()
            .collect();

        // Times in f64 until the start is taken off: a timecode is a time of day, and at ten
        // in the morning an f32 second is already four milliseconds coarse.
        let mut keys: Vec<(f64, FaceFrame)> = Vec::new();
        let rows: Vec<Vec<&str>> = lines
            .map(|line| {
                line.split(',')
                    .map(|cell| cell.trim().trim_matches('"'))
                    .collect()
            })
            .collect();
        // Every cell that will be read is a finite number, or the row is named.
        for (row, cells) in rows.iter().enumerate() {
            for &(at, _) in &shapes {
                check_cell(cells, at, row)?;
            }
            for &at in &rotation_columns {
                check_cell(cells, at, row)?;
            }
        }
        let degrees = rows.iter().any(|cells| {
            rotation_columns.iter().any(|&at| {
                cells
                    .get(at)
                    .and_then(|cell| cell.parse::<f32>().ok())
                    .is_some_and(|angle| angle.abs() > std::f32::consts::TAU)
            })
        });
        for (row, cells) in rows.iter().enumerate() {
            let number = |at: usize| cells.get(at).and_then(|cell| cell.parse::<f32>().ok());
            let precise = |at: usize| cells.get(at).and_then(|cell| cell.parse::<f64>().ok());
            let rate = f64::from(source_rate);
            let time = if let Some(seconds) = column("time").or(column("seconds")).and_then(precise)
            {
                seconds
            } else if let Some(ms) = column("timestampms").and_then(precise) {
                ms / 1000.0
            } else if let Some(frame) = column("frame").and_then(precise) {
                frame / rate
            } else if let Some(timecode) = column("timecode").and_then(|at| cells.get(at)) {
                timecode_seconds(timecode, rate)
                    .ok_or_else(|| format!("row {}: `{timecode}` is not a timecode", row + 2))?
            } else {
                row as f64 / rate
            };
            let mut frame = FaceFrame::default();
            for &(at, shape) in &shapes {
                frame.weights[shape] = number(at).unwrap_or(0.0).clamp(0.0, 1.0);
            }
            let rotation = |columns: Option<[Option<usize>; 3]>| {
                columns.map_or(Quat::IDENTITY, |[yaw, pitch, roll]| {
                    let angle = |at: Option<usize>| {
                        let value = at.and_then(number).unwrap_or(0.0);
                        if degrees { value.to_radians() } else { value }
                    };
                    Quat::from_euler(EulerRot::YXZ, angle(yaw), angle(pitch), angle(roll))
                })
            };
            frame.head = rotation(head);
            frame.left_eye = rotation(left_eye);
            frame.right_eye = rotation(right_eye);
            keys.push((time, frame));
        }
        if keys.is_empty() {
            return Err("the CSV has a header and no rows".into());
        }
        // Timecodes start at the time of day; performances start at zero.
        keys.sort_by(|a, b| a.0.total_cmp(&b.0));
        let start = keys[0].0;
        let keys: Vec<(f32, FaceFrame)> = keys
            .into_iter()
            .map(|(time, frame)| ((time - start) as f32, frame))
            .collect();
        Ok(Self::resample(&keys, FACECAP_RATE))
    }

    /// Frames at `rate` from keys at any times (sorted, starting at zero).
    pub fn resample(keys: &[(f32, FaceFrame)], rate: f32) -> Self {
        let duration = keys.last().map_or(0.0, |(time, _)| *time);
        let count = (duration * rate).round() as usize + 1;
        let mut next = 0;
        let frames = (0..count)
            .map(|index| {
                let time = index as f32 / rate;
                while next < keys.len() && keys[next].0 <= time {
                    next += 1;
                }
                match (next.checked_sub(1), keys.get(next)) {
                    (Some(before), Some(after)) => {
                        let span = after.0 - keys[before].0;
                        let t = if span > 0.0 {
                            (time - keys[before].0) / span
                        } else {
                            0.0
                        };
                        keys[before].1.lerp(&after.1, t)
                    }
                    (Some(before), None) => keys[before].1,
                    (None, _) => keys[0].1,
                }
            })
            .collect();
        Self { rate, frames }
    }
}

/// A header cell as the columns are looked up: lower case, without quotes, and without the
/// `_ - . space` that tools put between words (`Head_Yaw`, `head yaw` and `HeadYaw` are one
/// column, as `jaw_open` and `jawOpen` are one shape).
fn fold_header(cell: &str) -> String {
    cell.trim()
        .trim_matches('"')
        .chars()
        .filter(|c| !matches!(c, '_' | '-' | '.' | ' '))
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// An error unless the cell is a finite number. An empty cell is allowed and reads as zero:
/// capture apps leave cells empty for frames where tracking dropped out.
fn check_cell(cells: &[&str], at: usize, row: usize) -> Result<(), String> {
    match cells.get(at) {
        None => Err(format!("row {}: has fewer cells than the header", row + 2)),
        Some(cell) if cell.is_empty() => Ok(()),
        Some(cell) => match cell.parse::<f32>() {
            Ok(value) if value.is_finite() => Ok(()),
            _ => Err(format!("row {}: `{cell}` is not a number", row + 2)),
        },
    }
}

/// `HH:MM:SS:FF` with an optional fraction of a frame, as seconds.
fn timecode_seconds(timecode: &str, rate: f64) -> Option<f64> {
    let mut parts = timecode.trim_matches('"').split([':', ';']);
    let hours: f64 = parts.next()?.parse().ok()?;
    let minutes: f64 = parts.next()?.parse().ok()?;
    let seconds: f64 = parts.next()?.parse().ok()?;
    let frames: f64 = parts.next()?.parse().ok()?;
    Some(hours * 3600.0 + minutes * 60.0 + seconds + frames / rate)
}

fn run_lengths(values: &[u8]) -> Vec<u8> {
    let mut runs = Vec::new();
    let mut iter = values.iter().copied().peekable();
    while let Some(value) = iter.next() {
        let mut count = 1u8;
        while count < u8::MAX && iter.peek() == Some(&value) {
            iter.next();
            count += 1;
        }
        runs.extend_from_slice(&[count, value]);
    }
    runs
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let word = chunk.iter().enumerate().fold(0u32, |word, (i, &byte)| {
            word | u32::from(byte) << (16 - 8 * i)
        });
        for k in 0..4 {
            if k <= chunk.len() {
                out.push(BASE64[(word >> (18 - 6 * k) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn base64_decode(text: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut word, mut bits) = (0u32, 0u32);
    for symbol in text.bytes().filter(|&b| b != b'=') {
        let value = BASE64
            .iter()
            .position(|&b| b == symbol)
            .ok_or_else(|| format!("`{}` is not base64", symbol as char))?;
        word = word << 6 | value as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((word >> bits) as u8);
        }
    }
    Ok(out)
}

/// One way an ARKit shape drives a character's morph target.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FaceDrive {
    /// The morph target's name in the character's model.
    pub target: String,
    /// The target's weight for ARKit weights 0 and 1; between them it is linear, unless
    /// `curve` says otherwise. A rig whose smile needs only half the weight has `to: 0.5`.
    #[serde(default)]
    pub from: f32,
    #[serde(default = "one")]
    pub to: f32,
    /// A calibration curve: (ARKit weight, target weight) points, sorted, interpolated
    /// linearly. When present it replaces `from` and `to`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub curve: Vec<(f32, f32)>,
}

fn one() -> f32 {
    1.0
}

impl FaceDrive {
    fn evaluate(&self, weight: f32) -> f32 {
        if self.curve.is_empty() {
            return self.from + (self.to - self.from) * weight;
        }
        let first = self.curve[0];
        let last = self.curve[self.curve.len() - 1];
        if weight <= first.0 {
            return first.1;
        }
        if weight >= last.0 {
            return last.1;
        }
        let after = self.curve.partition_point(|point| point.0 <= weight);
        let (a, b) = (self.curve[after - 1], self.curve[after]);
        a.1 + (b.1 - a.1) * (weight - a.0) / (b.0 - a.0).max(1e-6)
    }
}

/// `*.facemap.ron`: what each ARKit shape drives on one character. A shape the map does not
/// mention drives the morph target of its own name, if the model has one.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FaceMap {
    pub shapes: BTreeMap<String, Vec<FaceDrive>>,
}

impl FaceMap {
    pub fn parse(text: &str, path: &Path) -> Result<Self, String> {
        let map: Self = ron::from_str(text).map_err(|e| format!("`{}`: {e}", path.display()))?;
        if let Some(name) = map.shapes.keys().find(|name| arkit_index(name).is_none()) {
            return Err(format!(
                "`{}`: `{name}` is not an ARKit blendshape",
                path.display()
            ));
        }
        Ok(map)
    }

    pub fn to_ron(&self) -> String {
        let config = ron::ser::PrettyConfig::new().struct_names(false);
        ron::ser::to_string_pretty(self, config).expect("face maps always serialize")
    }

    /// Resolves the map against a model's morph names: for each ARKit shape, the (morph
    /// index, drive) pairs it feeds.
    pub fn resolve(&self, morph_names: &[String]) -> ResolvedFaceMap {
        let index = |name: &str| morph_names.iter().position(|n| n == name);
        let mut drives = vec![Vec::new(); SHAPES];
        for (shape, name) in ARKIT_SHAPES.iter().enumerate() {
            let mapped = self
                .shapes
                .iter()
                .find(|(key, _)| arkit_index(key) == Some(shape));
            match mapped {
                Some((_, list)) => {
                    for drive in list {
                        if let Some(target) = index(&drive.target) {
                            drives[shape].push((target, drive.clone()));
                        }
                    }
                }
                None => {
                    // The model's own spelling of the shape's name.
                    let own = morph_names
                        .iter()
                        .position(|n| arkit_index(n) == Some(shape));
                    if let Some(target) = own {
                        drives[shape].push((
                            target,
                            FaceDrive {
                                target: (*name).to_owned(),
                                from: 0.0,
                                to: 1.0,
                                curve: Vec::new(),
                            },
                        ));
                    }
                }
            }
        }
        ResolvedFaceMap { drives }
    }
}

/// A [`FaceMap`] against one model.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedFaceMap {
    drives: Vec<Vec<(usize, FaceDrive)>>,
}

impl ResolvedFaceMap {
    /// The ARKit shapes nothing on this character answers to.
    pub fn missing(&self) -> Vec<&'static str> {
        (0..SHAPES)
            .filter(|&shape| self.drives[shape].is_empty())
            .map(|shape| ARKIT_SHAPES[shape])
            .collect()
    }

    /// Writes a frame's weights into a model's morph weights. Targets the face drives are
    /// overwritten (several shapes feeding one target add up); the rest are left alone, so
    /// a body shape set by the character creator survives a performance.
    pub fn apply(&self, frame: &[f32; SHAPES], morphs: &mut [f32], strength: f32) {
        let mut driven = vec![None::<f32>; morphs.len()];
        for (shape, drives) in self.drives.iter().enumerate() {
            for (target, drive) in drives {
                if let Some(slot) = driven.get_mut(*target) {
                    *slot = Some(slot.unwrap_or(0.0) + drive.evaluate(frame[shape]));
                }
            }
        }
        for (morph, value) in morphs.iter_mut().zip(driven) {
            if let Some(value) = value {
                *morph += (value.clamp(0.0, 1.0) - *morph) * strength.clamp(0.0, 1.0);
            }
        }
    }
}

/// A mouth shape of Rhubarb Lip Sync's: `A` to `H`, and `X` for rest.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MouthCue {
    /// Seconds from the start of the recording.
    pub start: f32,
    pub shape: char,
}

/// Parses Rhubarb's default (TSV) output: one `<seconds>\t<shape>` per line.
pub fn parse_rhubarb(text: &str) -> Result<Vec<MouthCue>, String> {
    let mut cues = Vec::new();
    for (number, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let mut cells = line.split_whitespace();
        let cue = cells
            .next()
            .and_then(|time| time.parse::<f32>().ok())
            .zip(cells.next().and_then(|shape| shape.chars().next()))
            .filter(|(_, shape)| matches!(shape, 'A'..='H' | 'X'))
            .ok_or_else(|| format!("line {}: expected `<seconds> <A-H or X>`", number + 1))?;
        cues.push(MouthCue {
            start: cue.0,
            shape: cue.1,
        });
    }
    Ok(cues)
}

/// What each Rhubarb mouth shape is in ARKit's terms. Rhubarb's shapes are the classic
/// animation mouth chart (A: closed for P, B, M; D: wide open; F: puckered; G: teeth on
/// the lip for F and V; H: tongue up for L); these weights are what reproduces them on a
/// face rigged to ARKit's shapes.
pub fn viseme_weights(shape: char) -> &'static [(&'static str, f32)] {
    match shape {
        'A' => &[
            ("mouthClose", 0.35),
            ("mouthPressLeft", 0.4),
            ("mouthPressRight", 0.4),
        ],
        'B' => &[
            ("jawOpen", 0.12),
            ("mouthStretchLeft", 0.35),
            ("mouthStretchRight", 0.35),
        ],
        'C' => &[
            ("jawOpen", 0.38),
            ("mouthLowerDownLeft", 0.2),
            ("mouthLowerDownRight", 0.2),
        ],
        'D' => &[
            ("jawOpen", 0.72),
            ("mouthLowerDownLeft", 0.3),
            ("mouthLowerDownRight", 0.3),
        ],
        'E' => &[("jawOpen", 0.3), ("mouthFunnel", 0.45)],
        'F' => &[("jawOpen", 0.1), ("mouthPucker", 0.8), ("mouthFunnel", 0.2)],
        'G' => &[
            ("jawOpen", 0.06),
            ("mouthRollLower", 0.55),
            ("mouthUpperUpLeft", 0.25),
            ("mouthUpperUpRight", 0.25),
        ],
        'H' => &[
            ("jawOpen", 0.28),
            ("tongueOut", 0.15),
            ("mouthShrugUpper", 0.15),
        ],
        _ => &[],
    }
}

/// Mouth cues as a performance lasting `duration` seconds: each cue's shape is held until
/// the next, with `blend` seconds of cross-fade into it (0.06 reads as speech; 0 pops).
pub fn visemes_to_performance(cues: &[MouthCue], duration: f32, blend: f32) -> FacePerformance {
    let frame_of = |shape: char| {
        let mut frame = FaceFrame::default();
        for (name, weight) in viseme_weights(shape) {
            if let Some(index) = arkit_index(name) {
                frame.weights[index] = *weight;
            }
        }
        frame
    };
    let count = (duration.max(0.0) * FACECAP_RATE).round() as usize + 1;
    let frames = (0..count)
        .map(|index| {
            let time = index as f32 / FACECAP_RATE;
            let current = cues.partition_point(|cue| cue.start <= time);
            let Some(cue) = current.checked_sub(1).map(|i| cues[i]) else {
                return FaceFrame::default();
            };
            let previous = current
                .checked_sub(2)
                .map_or_else(FaceFrame::default, |i| frame_of(cues[i].shape));
            let t = if blend > 0.0 {
                ((time - cue.start) / blend).clamp(0.0, 1.0)
            } else {
                1.0
            };
            previous.lerp(&frame_of(cue.shape), t * t * (3.0 - 2.0 * t))
        })
        .collect();
    FacePerformance {
        rate: FACECAP_RATE,
        frames,
    }
}

/// Bytes of a face on the wire: 52 weights at 6 bits.
pub const FACE_WIRE_BYTES: usize = (SHAPES * 6).div_ceil(8);

/// Packs the weights at 6 bits each.
pub fn encode_weights(weights: &[f32; SHAPES]) -> [u8; FACE_WIRE_BYTES] {
    let mut out = [0u8; FACE_WIRE_BYTES];
    for (shape, weight) in weights.iter().enumerate() {
        let value = (weight.clamp(0.0, 1.0) * 63.0).round() as u16;
        let bit = shape * 6;
        let word = value << (bit % 8);
        out[bit / 8] |= word as u8;
        if let Some(next) = out.get_mut(bit / 8 + 1) {
            *next |= (word >> 8) as u8;
        }
    }
    out
}

pub fn decode_weights(bytes: &[u8; FACE_WIRE_BYTES]) -> [f32; SHAPES] {
    std::array::from_fn(|shape| {
        let bit = shape * 6;
        let low = u16::from(bytes[bit / 8]);
        let high = bytes.get(bit / 8 + 1).map_or(0, |&b| u16::from(b));
        f32::from(((low | high << 8) >> (bit % 8)) & 63) / 63.0
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index(name: &str) -> usize {
        arkit_index(name).unwrap()
    }

    fn wave() -> FacePerformance {
        let frames = (0..150)
            .map(|i| {
                let mut frame = FaceFrame::default();
                frame.weights[index("jawOpen")] = ((i as f32 * 0.1).sin() * 0.5 + 0.5) * 0.8;
                frame.weights[index("eyeBlinkLeft")] =
                    if (60..66).contains(&i) { 1.0 } else { 0.0 };
                frame.head = Quat::from_euler(EulerRot::YXZ, i as f32 * 0.002, -0.1, 0.0);
                frame
            })
            .collect();
        FacePerformance {
            rate: FACECAP_RATE,
            frames,
        }
    }

    #[test]
    fn performances_save_small_and_reload_as_what_was_saved() {
        let performance = wave();
        let text = performance.to_ron();
        let path = Path::new("hello.facecap.ron");
        let loaded = FacePerformance::parse(&text, path).unwrap();
        assert_eq!(loaded.frames.len(), 150);
        for (a, b) in loaded.frames.iter().zip(&performance.frames) {
            for (x, y) in a.weights.iter().zip(&b.weights) {
                assert!((x - y).abs() <= 0.5 / 255.0 + 1e-6);
            }
            // Twice the vector part is the angle, without acos's noise near zero.
            let apart = (a.head * b.head.inverse()).xyz().length() * 2.0;
            assert!(apart < 0.0004, "hundredths of a degree: {apart}");
        }
        assert_eq!(
            loaded.to_ron(),
            text,
            "saving what was loaded changes nothing"
        );
        // Fifty idle shapes cost nothing, and a blink is a handful of runs.
        assert!(text.len() < 3_000, "{} bytes", text.len());
        assert!((loaded.duration() - 149.0 / 60.0).abs() < 1e-6);
        let between = loaded.sample(0.5 / 60.0);
        let expected = (loaded.frames[0].weights[index("jawOpen")]
            + loaded.frames[1].weights[index("jawOpen")])
            / 2.0;
        assert!((between.weights[index("jawOpen")] - expected).abs() < 1e-6);

        let broken = text.replacen("frames: 150", "frames: 149", 1);
        let error = FacePerformance::parse(&broken, path).unwrap_err();
        assert!(error.contains("expected 149"), "{error}");
    }

    #[test]
    fn a_live_link_csv_and_a_plain_arkit_csv_give_the_same_weights() {
        // Live Link Face: PascalCase shapes, a timecode at 30 frames a second, head angles.
        let live_link = "Timecode,BlendShapeCount,EyeBlinkLeft,JawOpen,MouthSmileLeft,HeadYaw,HeadPitch,HeadRoll\n\
            10:15:00:12.000,61,0.0,0.10,0.0,0.00,0.0,0.0\n\
            10:15:00:13.000,61,0.5,0.20,0.1,0.05,0.0,0.0\n\
            10:15:00:14.000,61,1.0,0.30,0.2,0.10,0.0,0.0\n";
        // The capture tool: camel case, seconds.
        let plain = "time,jawOpen,eyeBlinkLeft,mouthSmileLeft\n\
            0.0,0.10,0.0,0.0\n0.0333333,0.20,0.5,0.1\n0.0666667,0.30,1.0,0.2\n";
        let a = FacePerformance::from_csv(live_link, Some(30.0)).unwrap();
        let b = FacePerformance::from_csv(plain, None).unwrap();
        assert_eq!(
            a.frames.len(),
            5,
            "two thirtieths of a second at sixty a second"
        );
        assert_eq!(a.frames.len(), b.frames.len());
        for (x, y) in a.frames.iter().zip(&b.frames) {
            for (p, q) in x.weights.iter().zip(&y.weights) {
                assert!((p - q).abs() < 1e-4, "{p} vs {q}");
            }
        }
        assert!(
            (a.frames[1].weights[index("jawOpen")] - 0.15).abs() < 1e-4,
            "resampled"
        );
        assert!((a.frames[4].head.to_euler(EulerRot::YXZ).0 - 0.10).abs() < 1e-5);
        assert_eq!(b.frames[4].head, Quat::IDENTITY);
        assert!(FacePerformance::from_csv("time,speed\n0,1\n", None).is_err());

        // A byte-order mark, loosely spelled angle columns with one missing, degrees, and
        // an empty cell where tracking dropped out.
        let loose =
            "\u{feff}Time,Jaw_Open,Head_Yaw,HEAD PITCH\n0.0,0.5,20.0,-10.0\n0.1,,20.0,-10.0\n";
        let c = FacePerformance::from_csv(loose, None).unwrap();
        let (yaw, pitch, roll) = c.frames[0].head.to_euler(EulerRot::YXZ);
        assert!(
            (yaw - 20f32.to_radians()).abs() < 1e-5 && (pitch + 10f32.to_radians()).abs() < 1e-5
        );
        assert!(roll.abs() < 1e-6, "the missing angle is zero");
        assert_eq!(c.frames.last().unwrap().weights[index("jawOpen")], 0.0);
        let error = FacePerformance::from_csv("time,jawOpen\n0,0.1\n0.1,0;2\n", None).unwrap_err();
        assert!(
            error.contains("row 3") && error.contains("`0;2`"),
            "{error}"
        );
        let error = FacePerformance::from_csv("time,jawOpen,HeadYaw\n0,0.1\n", None).unwrap_err();
        assert!(error.contains("fewer cells"), "{error}");
    }

    #[test]
    fn a_face_map_covers_for_missing_shapes() {
        let morphs: Vec<String> = ["Body_Heavy", "jaw_open", "Smile", "eyeBlinkLeft"]
            .map(String::from)
            .to_vec();
        let map = FaceMap::parse(
            "(shapes: {
                \"mouthSmileLeft\": [(target: \"Smile\", to: 0.5)],
                \"mouthSmileRight\": [(target: \"Smile\", to: 0.5)],
                \"jawOpen\": [(target: \"jaw_open\", curve: [(0.0, 0.0), (0.5, 0.8), (1.0, 1.0)])],
            })",
            Path::new("hero.facemap.ron"),
        )
        .unwrap();
        let resolved = map.resolve(&morphs);
        assert_eq!(resolved.missing().len(), 52 - 4);
        assert!(
            !resolved.missing().contains(&"eyeBlinkLeft"),
            "found under its own name"
        );

        let mut frame = [0.0; 52];
        frame[index("mouthSmileLeft")] = 1.0;
        frame[index("mouthSmileRight")] = 0.6;
        frame[index("jawOpen")] = 0.25;
        let mut weights = vec![0.3, 0.0, 0.0, 0.9];
        resolved.apply(&frame, &mut weights, 1.0);
        assert_eq!(weights[0], 0.3, "the body shape is not the face's to touch");
        assert!(
            (weights[1] - 0.4).abs() < 1e-6,
            "through the calibration curve"
        );
        assert!(
            (weights[2] - 0.8).abs() < 1e-6,
            "two halves of one smile add up"
        );
        assert_eq!(weights[3], 0.0, "the performance says the eye is open");

        let error = FaceMap::parse("(shapes: {\"grin\": []})", Path::new("x.facemap.ron"));
        assert!(
            error
                .unwrap_err()
                .contains("`grin` is not an ARKit blendshape")
        );
        assert_eq!(FaceMap::parse(&map.to_ron(), Path::new("x")).unwrap(), map);
    }

    #[test]
    fn lip_sync_follows_the_cues() {
        let cues = parse_rhubarb("0.00\tX\n0.10\tD\n0.30\tA\n0.45\tF\n0.60\tX\n").unwrap();
        let performance = visemes_to_performance(&cues, 0.7, 0.06);
        let jaw = |time: f32| performance.sample(time).weights[index("jawOpen")];
        let pucker = |time: f32| performance.sample(time).weights[index("mouthPucker")];
        assert_eq!(jaw(0.05), 0.0);
        assert!((jaw(0.25) - 0.72).abs() < 1e-6, "wide open on D");
        assert!(jaw(0.13) > 0.0 && jaw(0.13) < 0.72, "blending in");
        assert_eq!(jaw(0.40), 0.0, "closed on A");
        assert!((pucker(0.55) - 0.8).abs() < 1e-6);
        assert_eq!(pucker(0.69), 0.0);
        // The expected viseme sequence, read back off the curves.
        let read: String = [0.05, 0.25, 0.40, 0.55, 0.69]
            .iter()
            .map(|&time| {
                let frame = performance.sample(time);
                ['A', 'B', 'C', 'D', 'E', 'F', 'G', 'H']
                    .into_iter()
                    .find(|&shape| {
                        viseme_weights(shape).iter().all(|(name, weight)| {
                            (frame.weights[index(name)] - weight).abs() < 1e-6
                        }) && frame.weights.iter().filter(|w| **w > 0.0).count()
                            == viseme_weights(shape).len()
                    })
                    .unwrap_or('X')
            })
            .collect();
        assert_eq!(read, "XDAFX");
        assert!(parse_rhubarb("0.0\tZ").is_err());
    }

    #[test]
    fn the_wire_form_round_trips_within_a_step() {
        let weights: [f32; 52] = std::array::from_fn(|i| (i as f32 * 0.37).fract());
        let bytes = encode_weights(&weights);
        assert_eq!(bytes.len(), 39);
        let decoded = decode_weights(&bytes);
        for (a, b) in weights.iter().zip(&decoded) {
            assert!((a - b).abs() <= 0.5 / 63.0 + 1e-6, "{a} vs {b}");
        }
        assert_eq!(
            encode_weights(&decoded),
            bytes,
            "and is stable once quantized"
        );
        assert_eq!(decode_weights(&encode_weights(&[1.0; 52])), [1.0; 52]);
    }
}
