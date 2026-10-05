//! BVH (Biovision hierarchy) sources: motion capture, read by hand. The format is a few dozen
//! lines of grammar, which no library is worth a dependency for.
//!
//! A BVH is a skeleton and one take of motion. Its `HIERARCHY` nests `ROOT` and `JOINT` blocks,
//! each with an `OFFSET` from its parent in the pose where every rotation is zero and a
//! `CHANNELS` line naming the values the motion gives it; an `End Site` ends a chain with the
//! offset of its tip. Its `MOTION` gives the frame count, the time between frames, and then a
//! line per frame holding every joint's channels in the order the hierarchy declared them. An
//! import makes that a skeleton with no mesh and one clip, at the file's own frame rate, which
//! a character's `animations` list retargets onto its own skeleton by body part as it does an
//! FBX's clips.
//!
//! # Rotations
//!
//! A joint's rotation channels are Euler angles in degrees, applied in the order the file
//! lists them: `Zrotation Xrotation Yrotation` is `Rz · Rx · Ry`, rotating a child's offset
//! about Y first, then X, then Z. Every joint keeps its own order, so a file whose root turns
//! ZYX and whose limbs turn ZXY reads as written, and a joint with fewer than three rotation
//! channels turns about only those axes.
//!
//! # Positions
//!
//! A position channel is the joint's whole translation from its parent along that axis, not
//! an amount added to its `OFFSET`, as Blender and MotionBuilder read it; an axis without a
//! channel keeps the `OFFSET`'s. Usually only the root has them.
//!
//! # Units
//!
//! A BVH declares no unit. It is read as **centimetres** — the unit MotionBuilder and many
//! capture tools write — and converted to metres in every joint's offset and every key, so
//! joint translations are metres as an FBX's are. A file in another unit is scaled with the
//! import's `scale`, which multiplies on top as it does for every format (above the skeleton)
//! and is recorded in the model's settings: 2.54 for inches, 100 for metres, and 5.644 for the
//! conversions of the CMU motion-capture database that are in wide circulation, which keep the
//! ASF's own unit of 1/0.45 inch (the `cmu_bvh` preset). Nothing in a file says which it is,
//! so nothing guesses; a skeleton that stands less than half a metre or more than three metres
//! tall is warned about with these numbers.
//! A retarget does not mind either way — it scales the hips' travel by the ratio of the two
//! skeletons' hip heights — but anything that plays the clip on the BVH's own skeleton does.
//!
//! # Rest pose
//!
//! The zero-rotation pose the `OFFSET`s describe is the rest pose, with every joint's frame the
//! file's, so the retargeter lines each bone up by the direction its offsets give. The
//! retargeter assumes two more things of a rest pose, which a capture skeleton's need not
//! satisfy, so they are brought into line:
//!
//! - **It stands on the ground its clips are played on.** The retargeter moves the target's
//!   hips by how far the source's are from their rest, scaled by the ratio of the two hips'
//!   heights above y = 0. A CMU file's root `OFFSET` is zero, which puts the hips on the floor
//!   at rest and makes that ratio meaningless, and its motion stands on whatever floor the
//!   capture volume had. So the root's rest is raised until the rest's lowest point — joint or
//!   end site — is at y = 0, and the root's position keys are moved down by the lowest point the
//!   motion reaches, the floor its feet were captured on. A file already standing on y = 0
//!   keeps its numbers.
//! - **It stands.** The CMU database's skeleton splays the thighs twenty degrees outwards at
//!   zero rotation (its ASF does) and every frame takes the splay out again, so its rest is
//!   shorter than it stands and a target would float by the difference. The rest rotations of
//!   each leg the humanoid names find — thigh, shin and foot, where all three are turned by the
//!   motion — are set so the leg points straight down and the foot as it did ([`stand_legs`]).
//!   Every key of those joints is a whole rotation, so the clip itself is unchanged.
//!
//! An `End Site` becomes a joint named after its parent with `_end`, so the last bone of a
//! chain keeps its length and its direction.

use std::fmt;
use std::path::Path;

use ackee_asset::ModelData;
use ackee_asset::animation::{
    AnimationClip, Channel, Joint, JointPose, Keyframes, MAX_JOINTS, Skeleton,
};
use glam::{DMat4, DQuat, DVec3, Mat4, Quat, Vec3};

use crate::{ImportError, ImportSettings, SourceFormat, SourceModel};

/// What a unit of a BVH is taken as, in metres.
pub const UNIT: f64 = 0.01;

/// A skeleton shorter or taller than this, in metres, is probably not in centimetres.
const PLAUSIBLE_HEIGHT: std::ops::RangeInclusive<f64> = 0.5..=3.0;

pub(crate) fn read(path: &Path, settings: &ImportSettings) -> Result<SourceModel, ImportError> {
    let bytes = std::fs::read(path).map_err(|e| ImportError::io(path, e))?;
    let text = String::from_utf8_lossy(&bytes);
    let bvh = parse(&text).map_err(|error| ImportError::source(path, error.to_string()))?;
    let name = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "take".into());
    let scale = if settings.scale.is_finite() && settings.scale > 0.0 {
        f64::from(settings.scale)
    } else {
        1.0
    };
    let (model, warnings) =
        convert(&bvh, &name, scale).map_err(|reason| ImportError::unsupported(path, reason))?;
    Ok(SourceModel {
        format: SourceFormat::Bvh,
        model,
        lods: Vec::new(),
        collision: Vec::new(),
        sockets: Vec::new(),
        warnings,
        copy_as_is: false,
    })
}

/// An axis of a channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    X,
    Y,
    Z,
}

impl Axis {
    fn index(self) -> usize {
        match self {
            Self::X => 0,
            Self::Y => 1,
            Self::Z => 2,
        }
    }

    fn unit(self) -> DVec3 {
        match self {
            Self::X => DVec3::X,
            Self::Y => DVec3::Y,
            Self::Z => DVec3::Z,
        }
    }
}

/// One value a frame gives a joint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelKind {
    Position(Axis),
    Rotation(Axis),
}

impl ChannelKind {
    fn parse(word: &str) -> Option<Self> {
        let lower = word.to_ascii_lowercase();
        let (axis, rest) = lower.split_at_checked(1)?;
        let axis = match axis {
            "x" => Axis::X,
            "y" => Axis::Y,
            "z" => Axis::Z,
            _ => return None,
        };
        match rest {
            "position" => Some(Self::Position(axis)),
            "rotation" => Some(Self::Rotation(axis)),
            _ => None,
        }
    }
}

/// A joint of the hierarchy, or an end site.
#[derive(Debug, Clone, PartialEq)]
pub struct BvhJoint {
    pub name: String,
    pub parent: Option<usize>,
    /// From the parent, in the pose where every rotation is zero, in the file's units.
    pub offset: DVec3,
    /// In the order the file lists them, which is the order of the frame's values and, for
    /// rotations, the order they are applied in.
    pub channels: Vec<ChannelKind>,
    /// An `End Site`: a chain's tip, with no channels.
    pub end_site: bool,
    /// Where the joint was declared, for messages.
    pub line: usize,
}

/// A parsed file, before anything is converted.
#[derive(Debug, Clone, PartialEq)]
pub struct Bvh {
    /// Parents before children, in the file's order.
    pub joints: Vec<BvhJoint>,
    /// Seconds between frames.
    pub frame_time: f64,
    /// Each frame's values, every joint's channels in the hierarchy's order.
    pub frames: Vec<Vec<f64>>,
    /// Lines after the last frame the `Frames` line promised, which are not read.
    pub extra_frames: usize,
}

impl Bvh {
    /// Every channel of every joint, in the order a frame lists them.
    pub fn channel_count(&self) -> usize {
        self.joints.iter().map(|j| j.channels.len()).sum()
    }

    /// Frames a second.
    pub fn frame_rate(&self) -> f64 {
        1.0 / self.frame_time
    }

    /// Each joint's local pose (translation in the file's units, rotation) at a frame. Joints
    /// without channels keep their offset and no rotation.
    pub fn local_poses(&self, frame: &[f64]) -> Vec<(DVec3, DQuat)> {
        let mut values = frame.iter().copied();
        self.joints
            .iter()
            .map(|joint| {
                let mut translation = joint.offset;
                let mut rotation = DQuat::IDENTITY;
                for channel in &joint.channels {
                    let value = values.next().unwrap_or(0.0);
                    match channel {
                        ChannelKind::Position(axis) => translation[axis.index()] = value,
                        ChannelKind::Rotation(axis) => {
                            rotation *= DQuat::from_axis_angle(axis.unit(), value.to_radians());
                        }
                    }
                }
                (translation, rotation.normalize())
            })
            .collect()
    }

    /// Each joint's position at a frame, in the file's frame and units.
    pub fn positions(&self, locals: &[(DVec3, DQuat)]) -> Vec<DVec3> {
        let mut globals: Vec<DMat4> = Vec::with_capacity(self.joints.len());
        for (joint, &(translation, rotation)) in self.joints.iter().zip(locals) {
            let local = DMat4::from_rotation_translation(rotation, translation);
            let global = match joint.parent {
                Some(parent) => globals[parent] * local,
                None => local,
            };
            globals.push(global);
        }
        globals
            .iter()
            .map(|m| m.transform_point3(DVec3::ZERO))
            .collect()
    }

    /// The zero-rotation pose's positions, roots at their offsets.
    pub fn rest_positions(&self) -> Vec<DVec3> {
        let locals: Vec<(DVec3, DQuat)> = self
            .joints
            .iter()
            .map(|joint| (joint.offset, DQuat::IDENTITY))
            .collect();
        self.positions(&locals)
    }

    /// The lowest point the motion reaches: the floor the feet were captured on.
    pub fn floor(&self) -> Option<f64> {
        self.frames
            .iter()
            .flat_map(|frame| self.positions(&self.local_poses(frame)))
            .map(|p| p.y)
            .reduce(f64::min)
    }
}

/// Why a file is not a BVH, and on which line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for ParseError {}

#[derive(Debug, Clone, Copy)]
struct Token<'a> {
    text: &'a str,
    line: usize,
}

/// Whitespace-separated words with their line numbers (from 1), braces split off the words
/// they touch. `str::lines` takes `\r\n` and `\n` alike.
fn tokenize(text: &str) -> Vec<Token<'_>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut tokens = Vec::new();
    for (index, line) in text.lines().enumerate() {
        for word in line.split_whitespace() {
            let mut rest = word;
            while let Some(at) = rest.find(['{', '}']) {
                if at > 0 {
                    tokens.push(Token {
                        text: &rest[..at],
                        line: index + 1,
                    });
                }
                tokens.push(Token {
                    text: &rest[at..at + 1],
                    line: index + 1,
                });
                rest = &rest[at + 1..];
            }
            if !rest.is_empty() {
                tokens.push(Token {
                    text: rest,
                    line: index + 1,
                });
            }
        }
    }
    tokens
}

struct Parser<'a> {
    tokens: Vec<Token<'a>>,
    at: usize,
    /// The last line of the file, for an error at its end.
    last_line: usize,
}

impl<'a> Parser<'a> {
    fn error<T>(&self, line: usize, message: impl Into<String>) -> Result<T, ParseError> {
        Err(ParseError {
            line,
            message: message.into(),
        })
    }

    fn peek(&self) -> Option<Token<'a>> {
        self.tokens.get(self.at).copied()
    }

    fn next(&mut self, wanted: &str) -> Result<Token<'a>, ParseError> {
        match self.tokens.get(self.at).copied() {
            Some(token) => {
                self.at += 1;
                Ok(token)
            }
            None => self.error(
                self.last_line,
                format!("the file ends where {wanted} was expected"),
            ),
        }
    }

    fn expect(&mut self, word: &str) -> Result<Token<'a>, ParseError> {
        let token = self.next(&format!("`{word}`"))?;
        if token.text.eq_ignore_ascii_case(word) {
            Ok(token)
        } else {
            self.error(
                token.line,
                format!("expected `{word}`, found `{}`", token.text),
            )
        }
    }

    fn number(&mut self, what: &str) -> Result<f64, ParseError> {
        let token = self.next(what)?;
        parse_number(token, what)
    }

    /// A keyword written either as one word with its colon (`Frames:`) or two.
    fn label(&mut self, words: &[&str]) -> Result<(), ParseError> {
        let wanted = format!("`{}:`", words.join(" "));
        for (index, word) in words.iter().enumerate() {
            let token = self.next(&wanted)?;
            let last = index + 1 == words.len();
            let text = token.text;
            let matches = if last {
                text.strip_suffix(':')
                    .is_some_and(|t| t.eq_ignore_ascii_case(word))
                    || text.eq_ignore_ascii_case(word)
            } else {
                text.eq_ignore_ascii_case(word)
            };
            if !matches {
                return self.error(token.line, format!("expected {wanted}, found `{text}`"));
            }
            if last && !text.ends_with(':') {
                // The colon on its own.
                if self.peek().is_some_and(|t| t.text == ":") {
                    self.at += 1;
                }
            }
        }
        Ok(())
    }
}

fn parse_number(token: Token<'_>, what: &str) -> Result<f64, ParseError> {
    match token.text.parse::<f64>() {
        Ok(value) if value.is_finite() => Ok(value),
        _ => Err(ParseError {
            line: token.line,
            message: format!("expected {what}, found `{}`", token.text),
        }),
    }
}

/// Reads a BVH file's text.
pub fn parse(text: &str) -> Result<Bvh, ParseError> {
    let tokens = tokenize(text);
    let last_line = text.lines().count().max(1);
    let mut parser = Parser {
        tokens,
        at: 0,
        last_line,
    };
    parser.expect("HIERARCHY")?;
    let mut joints: Vec<BvhJoint> = Vec::new();
    loop {
        let token = parser.next("`ROOT` or `MOTION`")?;
        if token.text.eq_ignore_ascii_case("ROOT") {
            joint(&mut parser, &mut joints, None, token)?;
        } else if token.text.eq_ignore_ascii_case("MOTION") {
            if joints.is_empty() {
                return parser.error(token.line, "the hierarchy has no `ROOT`");
            }
            break;
        } else {
            return parser.error(
                token.line,
                format!("expected `ROOT` or `MOTION`, found `{}`", token.text),
            );
        }
    }

    parser.label(&["Frames"])?;
    let count_token = parser.next("the number of frames")?;
    let count: usize = count_token.text.parse().map_err(|_| ParseError {
        line: count_token.line,
        message: format!(
            "expected the number of frames, found `{}`",
            count_token.text
        ),
    })?;
    parser.label(&["Frame", "Time"])?;
    let time_token = parser.next("the time between frames")?;
    let frame_time = parse_number(time_token, "the time between frames, in seconds")?;
    if frame_time <= 0.0 {
        return parser.error(
            time_token.line,
            format!("the time between frames is {frame_time}; it must be more than zero"),
        );
    }

    // The values, a line a frame.
    let channels: usize = joints.iter().map(|j| j.channels.len()).sum();
    let rest = &parser.tokens[parser.at..];
    let mut lines: Vec<(usize, Vec<Token<'_>>)> = Vec::new();
    for token in rest {
        match lines.last_mut() {
            Some((line, values)) if *line == token.line => values.push(*token),
            _ => lines.push((token.line, vec![*token])),
        }
    }
    let mut frames = Vec::with_capacity(count);
    for (index, (line, values)) in lines.iter().enumerate().take(count) {
        if values.len() != channels {
            return Err(ParseError {
                line: *line,
                message: format!(
                    "frame {} has {} values, and the hierarchy has {channels} channels",
                    index + 1,
                    values.len()
                ),
            });
        }
        let frame = values
            .iter()
            .enumerate()
            .map(|(slot, token)| parse_number(*token, &format!("value {} of a frame", slot + 1)))
            .collect::<Result<Vec<f64>, _>>()?;
        frames.push(frame);
    }
    if frames.len() < count && channels > 0 {
        return Err(ParseError {
            line: last_line,
            message: format!(
                "the file ends after {} of the {count} frames its `Frames` line gives",
                frames.len()
            ),
        });
    }
    // A hierarchy with no channels has empty frames, which take no lines.
    frames.resize(count, Vec::new());
    let extra_frames = if channels > 0 {
        lines.len().saturating_sub(count)
    } else {
        lines.len()
    };
    Ok(Bvh {
        joints,
        frame_time,
        frames,
        extra_frames,
    })
}

/// A `ROOT` or `JOINT` block, its keyword already read.
fn joint(
    parser: &mut Parser<'_>,
    joints: &mut Vec<BvhJoint>,
    parent: Option<usize>,
    keyword: Token<'_>,
) -> Result<(), ParseError> {
    // The name is the rest of the keyword's line, spaces and all, up to a brace.
    let mut words = Vec::new();
    while let Some(token) = parser.peek() {
        if token.line != keyword.line || token.text == "{" {
            break;
        }
        words.push(token.text);
        parser.at += 1;
    }
    if words.is_empty() {
        return parser.error(
            keyword.line,
            format!("`{}` needs a joint name", keyword.text),
        );
    }
    let name = words.join(" ");
    parser.expect("{")?;
    let index = joints.len();
    joints.push(BvhJoint {
        name: name.clone(),
        parent,
        offset: DVec3::ZERO,
        channels: Vec::new(),
        end_site: false,
        line: keyword.line,
    });
    let (mut offset, mut channels) = (false, false);
    loop {
        let token = parser.next(&format!("`}}` closing `{name}`"))?;
        let word = token.text;
        if word == "}" {
            break;
        } else if word.eq_ignore_ascii_case("OFFSET") {
            if offset {
                return parser.error(token.line, format!("`{name}` has a second `OFFSET`"));
            }
            offset = true;
            joints[index].offset = vector(parser)?;
        } else if word.eq_ignore_ascii_case("CHANNELS") {
            if channels {
                return parser.error(token.line, format!("`{name}` has a second `CHANNELS`"));
            }
            channels = true;
            let count_token = parser.next("the number of channels")?;
            let count: usize = match count_token.text.parse() {
                Ok(count) if count <= 6 => count,
                _ => {
                    return parser.error(
                        count_token.line,
                        format!(
                            "expected the number of channels (up to 6), found `{}`",
                            count_token.text
                        ),
                    );
                }
            };
            for _ in 0..count {
                let channel = parser.next("a channel name")?;
                let Some(kind) = ChannelKind::parse(channel.text) else {
                    return parser.error(
                        channel.line,
                        format!(
                            "`{}` is not a channel (they are Xposition, Yposition, Zposition, \
                             Xrotation, Yrotation and Zrotation)",
                            channel.text
                        ),
                    );
                };
                if joints[index].channels.contains(&kind) {
                    return parser.error(
                        channel.line,
                        format!("`{name}` lists `{}` twice", channel.text),
                    );
                }
                joints[index].channels.push(kind);
            }
        } else if word.eq_ignore_ascii_case("JOINT") {
            joint(parser, joints, Some(index), token)?;
        } else if word.eq_ignore_ascii_case("End") {
            if parser
                .peek()
                .is_some_and(|t| t.text.eq_ignore_ascii_case("Site"))
            {
                parser.at += 1;
            }
            parser.expect("{")?;
            parser.expect("OFFSET")?;
            let tip = vector(parser)?;
            parser.expect("}")?;
            joints.push(BvhJoint {
                name: format!("{name}_end"),
                parent: Some(index),
                offset: tip,
                channels: Vec::new(),
                end_site: true,
                line: token.line,
            });
        } else {
            return parser.error(
                token.line,
                format!(
                    "expected `OFFSET`, `CHANNELS`, `JOINT`, `End Site` or `}}` in `{name}`, \
                     found `{word}`"
                ),
            );
        }
    }
    if !offset {
        return parser.error(keyword.line, format!("`{name}` has no `OFFSET`"));
    }
    Ok(())
}

fn vector(parser: &mut Parser<'_>) -> Result<DVec3, ParseError> {
    Ok(DVec3::new(
        parser.number("an offset's x")?,
        parser.number("an offset's y")?,
        parser.number("an offset's z")?,
    ))
}

/// The skeleton and its clip, in metres. `scale` is the import's, used only to judge whether
/// the skeleton's height looks like centimetres; it is applied with the other settings.
fn convert(bvh: &Bvh, clip_name: &str, scale: f64) -> Result<(ModelData, Vec<String>), String> {
    let mut warnings = Vec::new();
    if bvh.joints.len() > MAX_JOINTS {
        return Err(format!(
            "the skeleton has {} joints and end sites (the limit is {MAX_JOINTS})",
            bvh.joints.len()
        ));
    }

    // Joint names are unique in a skeleton; a repeated one gets a number.
    let mut names: Vec<String> = Vec::with_capacity(bvh.joints.len());
    for joint in &bvh.joints {
        let mut name = joint.name.clone();
        let mut n = 2;
        while names.contains(&name) {
            name = format!("{}.{n}", joint.name);
            n += 1;
        }
        if name != joint.name {
            warnings.push(format!(
                "two joints are called `{}`; the one on line {} is `{name}`",
                joint.name, joint.line
            ));
        }
        names.push(name);
    }

    let to_metres = |v: DVec3| (v * UNIT).as_vec3();
    let mut skeleton = Skeleton {
        joints: bvh
            .joints
            .iter()
            .enumerate()
            .map(|(index, joint)| Joint {
                name: names[index].clone(),
                parent: joint.parent,
                rest: JointPose {
                    translation: to_metres(joint.offset),
                    rotation: Quat::IDENTITY,
                    scale: Vec3::ONE,
                },
            })
            .collect(),
        inverse_bind: Vec::new(),
        root: Mat4::IDENTITY,
    };
    let turns = |index: usize| {
        bvh.joints[index]
            .channels
            .iter()
            .any(|c| matches!(c, ChannelKind::Rotation(_)))
    };
    stand_legs(&mut skeleton, &turns);

    // The rest stands on the ground, and so does the motion: the rest's lowest point and the
    // lowest point the motion reaches are both put at y = 0.
    let rest_heights: Vec<f32> = skeleton
        .global_poses(&skeleton.rest_pose())
        .iter()
        .map(|m| m.w_axis.y)
        .collect();
    let lowest = rest_heights.iter().copied().reduce(f32::min).unwrap_or(0.0);
    let highest = rest_heights.iter().copied().reduce(f32::max).unwrap_or(0.0);
    let floor = (bvh.floor().unwrap_or(0.0) * UNIT) as f32;
    for joint in skeleton.joints.iter_mut().filter(|j| j.parent.is_none()) {
        joint.rest.translation.y -= lowest;
    }
    skeleton.inverse_bind = skeleton
        .global_poses(&skeleton.rest_pose())
        .iter()
        .map(Mat4::inverse)
        .collect();

    let height = f64::from(highest - lowest) * scale;
    if bvh.joints.len() > 1 && !PLAUSIBLE_HEIGHT.contains(&height) {
        warnings.push(format!(
            "the skeleton stands {height:.2} m tall with the file read as centimetres; if it is \
             in another unit, set the import's scale (2.54 for inches, 100 for metres, 5.644 for \
             the CMU database's usual conversions, which keep its ASF unit of 1/0.45 inch: the \
             `cmu_bvh` preset)"
        ));
    }

    let mut model = ModelData::default();
    if bvh.extra_frames > 0 {
        warnings.push(format!(
            "the file has {} more lines of values than its `Frames` line gives; they are not \
             read",
            bvh.extra_frames
        ));
    }
    if bvh.frames.is_empty() {
        warnings.push("the file has no frames, so the skeleton has no clip".into());
        model.skeleton = Some(skeleton);
        return Ok((model, warnings));
    }

    let times: Vec<f32> = (0..bvh.frames.len())
        .map(|i| (i as f64 * bvh.frame_time) as f32)
        .collect();
    let poses: Vec<Vec<(DVec3, DQuat)>> = bvh
        .frames
        .iter()
        .map(|frame| bvh.local_poses(frame))
        .collect();
    let mut clip = AnimationClip {
        name: clip_name.to_owned(),
        duration: *times.last().unwrap_or(&0.0),
        ..Default::default()
    };
    for (index, joint) in bvh.joints.iter().enumerate() {
        let rest = skeleton.joints[index].rest;
        let moves = joint
            .channels
            .iter()
            .any(|c| matches!(c, ChannelKind::Position(_)));
        if moves {
            // A root's keys move down with the floor.
            let down = if joint.parent.is_none() { floor } else { 0.0 };
            let keys: Vec<Vec3> = poses
                .iter()
                .map(|pose| to_metres(pose[index].0) - Vec3::Y * down)
                .collect();
            if keys
                .iter()
                .any(|key| !key.abs_diff_eq(rest.translation, 1e-6))
            {
                clip.channels.push(Channel {
                    joint: index,
                    times: times.clone(),
                    values: Keyframes::Translation(keys),
                    step: false,
                });
            }
        }
        if turns(index) {
            let mut keys: Vec<Quat> = poses
                .iter()
                .map(|pose| pose[index].1.as_quat().normalize())
                .collect();
            // Keep the hemisphere from key to key, so interpolation takes the short way.
            for i in 1..keys.len() {
                if keys[i].dot(keys[i - 1]) < 0.0 {
                    keys[i] = -keys[i];
                }
            }
            if keys
                .iter()
                .any(|key| key.dot(rest.rotation).abs() < 1.0 - 1e-7)
            {
                clip.channels.push(Channel {
                    joint: index,
                    times: times.clone(),
                    values: Keyframes::Rotation(keys),
                    step: false,
                });
            }
        }
    }
    model.skeleton = Some(skeleton);
    model.animations.push(clip);
    Ok((model, warnings))
}

/// Turns each humanoid leg of the rest pose straight down: the thigh and the shin are turned
/// to point at the ground, and the foot back to how it pointed before, so its toes still point
/// where the file's do.
///
/// A capture skeleton's zero-rotation pose need not be a standing one. The CMU database's
/// splays the thighs twenty degrees outwards, as its ASF does, and every frame's hip rotations
/// take the splay out again. The retargeter turns the target's bones to point where the
/// source's do and scales the hips' travel by the ratio of the two skeletons' hip heights at
/// rest, so a source whose rest legs are splayed is a source shorter at rest than when it
/// stands, and the target would float by the difference. Standing the rest's legs up makes its
/// hip height the height the source stands at.
///
/// Only rest rotations change, and only of joints the motion turns, whose every key is a whole
/// rotation: the clip plays on this skeleton exactly as the file says. A leg any of whose three
/// joints has no rotation channel, or that the names do not find, is left as it is.
fn stand_legs(skeleton: &mut Skeleton, turns: &dyn Fn(usize) -> bool) {
    use ackee_anim::humanoid::{HumanoidRole, Side};
    let profile = ackee_anim::retarget::RetargetProfile::detect(skeleton);
    let joint = |role: HumanoidRole| {
        profile
            .roles
            .get(&role.to_string())
            .and_then(|name| skeleton.joint_index(name))
    };
    let legs: Vec<[usize; 3]> = [Side::Left, Side::Right]
        .into_iter()
        .filter_map(|side| {
            Some([
                joint(HumanoidRole::UpperLeg(side))?,
                joint(HumanoidRole::LowerLeg(side))?,
                joint(HumanoidRole::Foot(side))?,
            ])
        })
        .filter(|leg| leg.iter().all(|&j| turns(j)))
        .collect();
    for [upper, lower, foot] in legs {
        let foot_rotation = rotation_of(&skeleton.global_poses(&skeleton.rest_pose())[foot]);
        for (bone, next) in [(upper, lower), (lower, foot)] {
            let globals = skeleton.global_poses(&skeleton.rest_pose());
            let along = globals[next].w_axis.truncate() - globals[bone].w_axis.truncate();
            let Some(along) = along.try_normalize() else {
                continue;
            };
            let turned = Quat::from_rotation_arc(along, Vec3::NEG_Y) * rotation_of(&globals[bone]);
            let parent = parent_rotation(skeleton, &globals, bone);
            skeleton.joints[bone].rest.rotation = (parent.inverse() * turned).normalize();
        }
        let globals = skeleton.global_poses(&skeleton.rest_pose());
        let parent = parent_rotation(skeleton, &globals, foot);
        skeleton.joints[foot].rest.rotation = (parent.inverse() * foot_rotation).normalize();
    }
}

fn rotation_of(matrix: &Mat4) -> Quat {
    matrix.to_scale_rotation_translation().1
}

fn parent_rotation(skeleton: &Skeleton, globals: &[Mat4], joint: usize) -> Quat {
    skeleton.joints[joint]
        .parent
        .map_or(rotation_of(&skeleton.root), |parent| {
            rotation_of(&globals[parent])
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const TWO_BONES: &str = "HIERARCHY\r\nROOT Hips\r\n{\r\n\tOFFSET 0 0 0\r\n\tCHANNELS 6 \
        Xposition Yposition Zposition Zrotation Yrotation Xrotation\r\n\tJOINT Leg\r\n\t{\r\n\t\t\
        OFFSET 0 -40 0\r\n\t\tCHANNELS 3 Zrotation Xrotation Yrotation\r\n\t\tEnd Site\r\n\t\t\
        {\r\n\t\t\tOFFSET 0 -45 0\r\n\t\t}\r\n\t}\r\n}\r\nMOTION\r\nFrames: 2\r\nFrame Time: \
        0.04\r\n0 90 0 0 0 0 0 0 0\r\n10 85 -5 10 20 30 40 50 60\r\n";

    #[test]
    fn the_hierarchy_channels_and_motion_are_read() {
        let bvh = parse(TWO_BONES).unwrap();
        let names: Vec<&str> = bvh.joints.iter().map(|j| j.name.as_str()).collect();
        assert_eq!(names, ["Hips", "Leg", "Leg_end"]);
        assert_eq!(bvh.joints[1].parent, Some(0));
        assert_eq!(bvh.joints[2].parent, Some(1));
        assert!(bvh.joints[2].end_site);
        use Axis::*;
        use ChannelKind::*;
        assert_eq!(
            bvh.joints[0].channels,
            [
                Position(X),
                Position(Y),
                Position(Z),
                Rotation(Z),
                Rotation(Y),
                Rotation(X)
            ]
        );
        assert_eq!(
            bvh.joints[1].channels,
            [Rotation(Z), Rotation(X), Rotation(Y)]
        );
        assert_eq!(bvh.channel_count(), 9);
        assert_eq!(bvh.frames.len(), 2);
        assert!((bvh.frame_rate() - 25.0).abs() < 1e-9);
    }

    #[test]
    fn each_joint_turns_in_its_own_order() {
        let bvh = parse(TWO_BONES).unwrap();
        let pose = bvh.local_poses(&bvh.frames[1]);
        let r = |axis: DVec3, degrees: f64| DQuat::from_axis_angle(axis, degrees.to_radians());
        // The root: Z, then Y, then X, as listed.
        let root = r(DVec3::Z, 10.0) * r(DVec3::Y, 20.0) * r(DVec3::X, 30.0);
        assert!(pose[0].1.abs_diff_eq(root, 1e-12));
        assert_eq!(pose[0].0, DVec3::new(10.0, 85.0, -5.0));
        // The leg: Z, then X, then Y.
        let leg = r(DVec3::Z, 40.0) * r(DVec3::X, 50.0) * r(DVec3::Y, 60.0);
        assert!(pose[1].1.abs_diff_eq(leg, 1e-12));
        // Not the same rotation as the other order, so the order is really used.
        let other = r(DVec3::Z, 40.0) * r(DVec3::Y, 60.0) * r(DVec3::X, 50.0);
        assert!(!pose[1].1.abs_diff_eq(other, 1e-3));
        // Rz·Rx·Ry turns a vector about Y first: (1, 0, 0) about Y by 90 is (0, 0, -1), then
        // about X by 90 is (0, 1, 0), then about Z by 90 is (-1, 0, 0).
        let q = r(DVec3::Z, 90.0) * r(DVec3::X, 90.0) * r(DVec3::Y, 90.0);
        assert!((q * DVec3::X).abs_diff_eq(DVec3::new(-1.0, 0.0, 0.0), 1e-12));
    }

    #[test]
    fn the_rest_stands_on_the_floor_in_metres() {
        let bvh = parse(TWO_BONES).unwrap();
        let (model, warnings) = convert(&bvh, "take", 1.0).unwrap();
        let skeleton = model.skeleton.unwrap();
        // The tip is 85 cm below the root at rest, so the root rests 85 cm up.
        assert!(
            skeleton.joints[0]
                .rest
                .translation
                .abs_diff_eq(Vec3::new(0.0, 0.85, 0.0), 1e-6)
        );
        assert_eq!(
            skeleton.joints[1].rest.translation,
            Vec3::new(0.0, -0.4, 0.0)
        );
        let clip = &model.animations[0];
        assert_eq!(clip.name, "take");
        assert!((clip.duration - 0.04).abs() < 1e-7);
        // The root moves and turns, the leg turns.
        assert_eq!(clip.channels.len(), 3);
        let Keyframes::Translation(keys) = &clip.channels[0].values else {
            panic!("the root's first channel is its translation");
        };
        // The lowest the motion reaches is the tip at frame 0, at 90 - 85 = 5 cm, and the
        // root's keys come down by it, so that floor is the ground.
        assert!(keys[0].abs_diff_eq(Vec3::new(0.0, 0.85, 0.0), 1e-6));
        assert!(keys[1].abs_diff_eq(Vec3::new(0.1, 0.8, -0.05), 1e-6));
        // 85 cm from the root to the tip, which is a plausible height.
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn a_malformed_file_names_its_line() {
        let cases = [
            (
                TWO_BONES.replace("Zrotation Xrotation", "Zrotation Wrotation"),
                9,
            ),
            (TWO_BONES.replace("OFFSET 0 -40 0", "OFFSET 0 -forty 0"), 8),
            (TWO_BONES.replace("10 85 -5 10", "10 85 10"), 20),
            (TWO_BONES.replace("Frames: 2", "Frames: 3"), 20),
            (TWO_BONES.replace("Frame Time: 0.04", "Frame Time: 0"), 18),
            (TWO_BONES.replace("CHANNELS 3", "CHANNELS 7"), 9),
            (TWO_BONES.replace("\t}\r\n}\r\nMOTION", "\t}\r\nMOTION"), 15),
            ("ROOT Hips".to_string(), 1),
        ];
        for (text, line) in cases {
            let error = parse(&text).unwrap_err();
            assert_eq!(error.line, line, "{error}");
        }
    }
}
