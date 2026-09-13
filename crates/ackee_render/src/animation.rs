//! Playing skeletal animations on skinned meshes, and sprite sheet animations.

use std::sync::Arc;

use crate::{MAX_JOINTS, SkinnedMeshRenderer, Sprite};
use ackee_asset::animation::{AnimationClip, JointPose, Skeleton};
use ackee_core::math::Mat4;
use ackee_ecs::{Component, World};
use ackee_scene::format::SpriteAnimationDesc;

#[derive(Debug, Clone, Copy, PartialEq)]
struct Playback {
    clip: usize,
    time: f32,
    looping: bool,
}

/// Plays a skinned model's animation clips, cross-fading between them.
#[derive(Debug, Clone)]
pub struct Animator {
    skeleton: Arc<Skeleton>,
    clips: Arc<Vec<AnimationClip>>,
    current: Option<Playback>,
    /// The clip being faded out, how long it has been fading, and the fade length.
    fading: Option<(Playback, f32, f32)>,
    pub speed: f32,
    pub playing: bool,
}

impl Component for Animator {}

impl Animator {
    pub fn new(skeleton: Arc<Skeleton>, clips: Arc<Vec<AnimationClip>>) -> Self {
        Self {
            skeleton,
            clips,
            current: None,
            fading: None,
            speed: 1.0,
            playing: true,
        }
    }

    pub fn clip_names(&self) -> impl Iterator<Item = &str> {
        self.clips.iter().map(|c| c.name.as_str())
    }

    /// Starts a clip by name, cross-fading from the current one over `blend` seconds.
    /// Playing the clip that is already playing does nothing. Returns false for unknown clips.
    pub fn play(&mut self, name: &str, blend: f32, looping: bool) -> bool {
        let Some(clip) = self.clips.iter().position(|c| c.name == name) else {
            return false;
        };
        if let Some(current) = &mut self.current
            && current.clip == clip
        {
            current.looping = looping;
            return true;
        }
        let next = Playback {
            clip,
            time: 0.0,
            looping,
        };
        self.fading = match (self.current.replace(next), blend > 0.0) {
            (Some(previous), true) => Some((previous, 0.0, blend)),
            _ => None,
        };
        self.playing = true;
        true
    }

    /// Name of the current clip.
    pub fn current(&self) -> Option<&str> {
        self.current.map(|p| self.clips[p.clip].name.as_str())
    }

    /// Seconds into the current clip.
    pub fn time(&self) -> f32 {
        self.current.map_or(0.0, |p| p.time)
    }

    /// Whether a non-looping clip has reached its end.
    pub fn finished(&self) -> bool {
        self.current
            .is_some_and(|p| !p.looping && p.time >= self.clips[p.clip].duration)
    }

    fn advance(&self, playback: &mut Playback, delta: f32) {
        let duration = self.clips[playback.clip].duration;
        playback.time += delta;
        if duration <= 0.0 {
            playback.time = 0.0;
        } else if playback.looping {
            playback.time = playback.time.rem_euclid(duration);
        } else {
            playback.time = playback.time.min(duration);
        }
    }

    /// Advances playback by `delta` seconds and returns the skinning matrices.
    pub fn update(&mut self, delta: f32) -> Vec<Mat4> {
        let delta = if self.playing {
            delta * self.speed
        } else {
            0.0
        };
        if let Some(mut current) = self.current {
            self.advance(&mut current, delta);
            self.current = Some(current);
        }
        if let Some((mut previous, elapsed, duration)) = self.fading {
            self.advance(&mut previous, delta);
            let elapsed = elapsed + delta.abs();
            self.fading = (elapsed < duration).then_some((previous, elapsed, duration));
        }

        let mut pose = self.skeleton.rest_pose();
        if let Some(current) = self.current {
            self.clips[current.clip].sample(current.time, &mut pose);
        }
        if let Some((previous, elapsed, duration)) = self.fading {
            let mut old: Vec<JointPose> = self.skeleton.rest_pose();
            self.clips[previous.clip].sample(previous.time, &mut old);
            let t = (elapsed / duration).clamp(0.0, 1.0);
            for (joint, from) in pose.iter_mut().zip(&old) {
                *joint = from.lerp(joint, t);
            }
        }
        let mut palette = self.skeleton.palette(&pose);
        palette.truncate(MAX_JOINTS);
        palette
    }
}

/// Advances every animator and writes its joint matrices into the skinned mesh.
pub fn update_animations(world: &mut World, delta: f32) {
    for (animator, renderer) in world.query::<(&mut Animator, &mut SkinnedMeshRenderer)>() {
        renderer.joints = animator.update(delta);
    }
}

/// Plays named runs of frames from a sprite sheet.
#[derive(Debug, Clone, PartialEq)]
pub struct SpriteAnimator {
    /// Columns and rows of the sheet.
    pub sheet: [u32; 2],
    pub animations: Vec<SpriteAnimationDesc>,
    current: Option<usize>,
    time: f32,
    /// The frame shown.
    pub frame: u32,
}

impl Component for SpriteAnimator {}

impl SpriteAnimator {
    pub fn new(sheet: [u32; 2], frame: u32, animations: Vec<SpriteAnimationDesc>) -> Self {
        Self {
            sheet: [sheet[0].max(1), sheet[1].max(1)],
            animations,
            current: None,
            time: 0.0,
            frame,
        }
    }

    /// Starts an animation by name (restarting only if it isn't already playing).
    pub fn play(&mut self, name: &str) -> bool {
        let Some(index) = self.animations.iter().position(|a| a.name == name) else {
            return false;
        };
        if self.current != Some(index) {
            self.current = Some(index);
            self.time = 0.0;
            self.frame = self.animations[index].first;
        }
        true
    }

    /// Shows a frame and stops animating.
    pub fn set_frame(&mut self, frame: u32) {
        self.current = None;
        self.frame = frame;
    }

    pub fn current(&self) -> Option<&str> {
        self.current.map(|i| self.animations[i].name.as_str())
    }

    pub fn update(&mut self, delta: f32) {
        let Some(animation) = self.current.map(|i| &self.animations[i]) else {
            return;
        };
        self.time += delta;
        let count = animation.last.saturating_sub(animation.first) + 1;
        let step = (self.time * animation.fps.max(0.0)) as u32;
        self.frame = animation.first
            + if animation.looping {
                step % count
            } else {
                step.min(count - 1)
            };
    }

    /// The texture region of the current frame.
    pub fn uv_rect(&self) -> [f32; 4] {
        frame_uv(self.sheet, self.frame)
    }
}

/// Texture coordinates of a frame in a sheet of `[columns, rows]` (left to right, top to bottom).
pub fn frame_uv(sheet: [u32; 2], frame: u32) -> [f32; 4] {
    let [columns, rows] = [sheet[0].max(1), sheet[1].max(1)];
    let frame = frame % (columns * rows);
    let (x, y) = (frame % columns, frame / columns);
    let (w, h) = (1.0 / columns as f32, 1.0 / rows as f32);
    [
        x as f32 * w,
        y as f32 * h,
        (x + 1) as f32 * w,
        (y + 1) as f32 * h,
    ]
}

/// Advances sprite animations and updates the sprites' texture regions.
pub fn update_sprite_animations(world: &mut World, delta: f32) {
    for (animator, sprite) in world.query::<(&mut SpriteAnimator, &mut Sprite)>() {
        animator.update(delta);
        sprite.uv_rect = animator.uv_rect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_asset::animation::{Channel, Joint, Keyframes};
    use ackee_core::math::{Quat, Vec3};

    fn animator() -> Animator {
        let skeleton = Skeleton {
            joints: vec![Joint {
                name: "root".into(),
                parent: None,
                rest: JointPose::default(),
            }],
            inverse_bind: vec![Mat4::IDENTITY],
            root: Mat4::IDENTITY,
        };
        let slide = |name: &str, x: f32| AnimationClip {
            name: name.into(),
            duration: 1.0,
            channels: vec![Channel {
                joint: 0,
                times: vec![0.0, 1.0],
                values: Keyframes::Translation(vec![Vec3::ZERO, Vec3::new(x, 0.0, 0.0)]),
                step: false,
            }],
        };
        let spin = AnimationClip {
            name: "Spin".into(),
            duration: 1.0,
            channels: vec![Channel {
                joint: 0,
                times: vec![0.0],
                values: Keyframes::Rotation(vec![Quat::from_rotation_y(1.0)]),
                step: true,
            }],
        };
        Animator::new(
            Arc::new(skeleton),
            Arc::new(vec![slide("Left", -2.0), slide("Right", 2.0), spin]),
        )
    }

    fn x(palette: &[Mat4]) -> f32 {
        palette[0].w_axis.x
    }

    #[test]
    fn plays_loops_and_stops_clips() {
        let mut a = animator();
        assert!(!a.play("Missing", 0.0, true));
        assert!(a.play("Right", 0.0, true));
        assert!((x(&a.update(0.5)) - 1.0).abs() < 1e-5);
        assert!((x(&a.update(0.75)) - 0.5).abs() < 1e-5, "looped to 0.25");
        a.play("Right", 0.0, false);
        assert!(
            (a.time() - 0.25).abs() < 1e-5,
            "replaying the current clip continues it"
        );
        a.update(5.0);
        assert!(a.finished());
        assert!(
            (x(&a.update(0.1)) - 2.0).abs() < 1e-5,
            "held on the last frame"
        );
        a.playing = false;
        a.play("Left", 0.0, true);
        assert_eq!(a.current(), Some("Left"));
        a.speed = 2.0;
        assert!((x(&a.update(0.25)) + 1.0).abs() < 1e-5, "double speed");
    }

    #[test]
    fn cross_fades_between_clips() {
        let mut a = animator();
        a.play("Right", 0.0, true);
        a.update(0.5); // Right at +1.0
        a.play("Left", 1.0, true);
        let palette = a.update(0.25);
        // Right: 0.75 -> +1.5; Left: 0.25 -> -0.5; 25% faded towards Left.
        assert!(
            (x(&palette) - (1.5 * 0.75 + -0.5 * 0.25)).abs() < 1e-4,
            "{}",
            x(&palette)
        );
        let palette = a.update(1.0);
        assert!(
            (x(&palette) - (-0.5)).abs() < 1e-4,
            "fade finished: {}",
            x(&palette)
        );
    }

    #[test]
    fn sprite_sheets_animate_frames() {
        assert_eq!(frame_uv([4, 2], 5), [0.25, 0.5, 0.5, 1.0]);
        let mut sprite = SpriteAnimator::new(
            [4, 2],
            0,
            vec![
                SpriteAnimationDesc {
                    name: "Run".into(),
                    first: 4,
                    last: 7,
                    fps: 10.0,
                    looping: true,
                },
                SpriteAnimationDesc {
                    name: "Die".into(),
                    first: 1,
                    last: 3,
                    fps: 10.0,
                    looping: false,
                },
            ],
        );
        assert!(sprite.play("Run"));
        sprite.update(0.25);
        assert_eq!(sprite.frame, 6);
        sprite.update(0.2);
        assert_eq!(sprite.frame, 4, "looped");
        sprite.play("Die");
        sprite.update(10.0);
        assert_eq!(sprite.frame, 3, "held on the last frame");
        sprite.set_frame(2);
        sprite.update(1.0);
        assert_eq!((sprite.frame, sprite.current()), (2, None));
    }
}
