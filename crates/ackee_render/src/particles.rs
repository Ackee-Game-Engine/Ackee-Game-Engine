//! Particle emitters: simulation (deterministic, seeded) and the billboards they draw.

use ackee_core::Handle;
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::Component;
use ackee_scene::format::ParticlesDesc;
use ackee_scene::{Rng, Transform};

use crate::renderer::GpuTexture;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Particle {
    pub position: Vec3,
    pub velocity: Vec3,
    pub age: f32,
    pub lifetime: f32,
}

/// Emits and simulates particles at its entity's position. The engine updates it each
/// frame; the renderer draws the live particles as camera-facing quads.
#[derive(Debug, Clone)]
pub struct ParticleEmitter {
    pub desc: ParticlesDesc,
    /// `None` uses the built-in soft dot.
    pub texture: Option<Handle<GpuTexture>>,
    pub particles: Vec<Particle>,
    pub emitting: bool,
    /// Seconds since the emitter started.
    pub elapsed: f32,
    spawn_debt: f32,
    pending_burst: u32,
    rng: Rng,
}

impl Component for ParticleEmitter {}

impl ParticleEmitter {
    pub fn new(desc: ParticlesDesc, texture: Option<Handle<GpuTexture>>, seed: u64) -> Self {
        Self {
            emitting: desc.emitting,
            pending_burst: desc.burst,
            particles: Vec::new(),
            elapsed: 0.0,
            spawn_debt: 0.0,
            rng: Rng::new(seed),
            texture,
            desc,
        }
    }

    /// Emits `count` particles on the next update.
    pub fn burst(&mut self, count: u32) {
        self.pending_burst = self.pending_burst.saturating_add(count);
    }

    /// Stopped emitting, nothing waiting to burst, and every particle has died.
    pub fn is_finished(&self) -> bool {
        !self.emitting && self.pending_burst == 0 && self.particles.is_empty()
    }

    /// Advances the simulation by `delta` seconds with the emitter at `transform`.
    pub fn update(&mut self, delta: f32, transform: &Transform) {
        let delta = delta.max(0.0);
        let gravity = Vec3::from(self.desc.gravity);
        let drag = (1.0 - self.desc.drag * delta).clamp(0.0, 1.0);
        for particle in &mut self.particles {
            particle.age += delta;
            particle.velocity = (particle.velocity + gravity * delta) * drag;
            particle.position += particle.velocity * delta;
        }
        self.particles.retain(|p| p.age < p.lifetime);

        self.elapsed += delta;
        if let Some(duration) = self.desc.duration
            && self.elapsed >= duration
        {
            self.emitting = false;
        }
        let mut count = std::mem::take(&mut self.pending_burst);
        if self.emitting && self.desc.rate > 0.0 {
            self.spawn_debt += self.desc.rate * delta;
            let whole = self.spawn_debt.floor();
            self.spawn_debt -= whole;
            count = count.saturating_add(whole as u32);
        }
        let room = (self.desc.max_particles as usize).saturating_sub(self.particles.len());
        for _ in 0..(count as usize).min(room) {
            let particle = self.spawn(transform);
            self.particles.push(particle);
        }
    }

    fn spawn(&mut self, transform: &Transform) -> Particle {
        let direction = transform.rotation * Vec3::from(self.desc.direction).normalize_or(Vec3::Y);
        let spread = self.desc.spread_degrees.clamp(0.0, 180.0).to_radians();
        let heading = if self.desc.flat {
            let angle = self.rng.range(-spread, spread);
            let flat = Vec3::new(direction.x, direction.y, 0.0).normalize_or(Vec3::Y);
            Quat::from_rotation_z(angle) * flat
        } else {
            // Uniform over the spherical cap around `direction`.
            let cos_theta = self.rng.range(spread.cos(), 1.0);
            let sin_theta = (1.0 - cos_theta * cos_theta).max(0.0).sqrt();
            let phi = self.rng.range(0.0, std::f32::consts::TAU);
            let (tangent, bitangent) = direction.any_orthonormal_pair();
            direction * cos_theta + (tangent * phi.cos() + bitangent * phi.sin()) * sin_theta
        };
        let [min_speed, max_speed] = self.desc.speed;
        let [min_life, max_life] = self.desc.lifetime;
        let [ax, ay, az] = self.desc.area;
        let offset = Vec3::new(
            self.rng.range(-ax, ax),
            self.rng.range(-ay, ay),
            if self.desc.flat {
                0.0
            } else {
                self.rng.range(-az, az)
            },
        );
        Particle {
            position: transform.translation + transform.rotation * offset,
            velocity: heading * self.rng.range(min_speed, max_speed),
            age: 0.0,
            lifetime: self.rng.range(min_life, max_life).max(0.01),
        }
    }

    /// Position, size and color of each live particle.
    pub fn instances(&self) -> impl Iterator<Item = ParticleInstance> + '_ {
        let [size_start, size_end] = self.desc.size;
        self.particles.iter().map(move |p| {
            let t = (p.age / p.lifetime).clamp(0.0, 1.0);
            let color = std::array::from_fn(|i| {
                self.desc.color_start[i] + (self.desc.color_end[i] - self.desc.color_start[i]) * t
            });
            ParticleInstance {
                center: p.position.to_array(),
                size: size_start + (size_end - size_start) * t,
                color,
            }
        })
    }
}

/// Per-particle GPU data.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ParticleInstance {
    pub center: [f32; 3],
    pub size: f32,
    pub color: [f32; 4],
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desc() -> ParticlesDesc {
        ParticlesDesc {
            rate: 10.0,
            burst: 5,
            max_particles: 12,
            lifetime: [1.0, 1.0],
            speed: [2.0, 2.0],
            direction: [0.0, 1.0, 0.0],
            spread_degrees: 0.0,
            gravity: [0.0, -1.0, 0.0],
            ..Default::default()
        }
    }

    #[test]
    fn bursts_emits_at_rate_and_respects_the_cap() {
        let mut emitter = ParticleEmitter::new(desc(), None, 1);
        let at = Transform::from_xyz(0.0, 1.0, 0.0);
        emitter.update(0.0, &at);
        assert_eq!(emitter.particles.len(), 5, "the start burst");
        emitter.update(0.25, &at);
        assert_eq!(
            emitter.particles.len(),
            7,
            "2.5 per quarter second, the half carried over"
        );
        emitter.update(0.25, &at);
        assert_eq!(emitter.particles.len(), 10);
        emitter.burst(100);
        emitter.update(0.0, &at);
        assert_eq!(emitter.particles.len(), 12, "capped");
    }

    #[test]
    fn particles_move_age_and_die() {
        let mut emitter = ParticleEmitter::new(
            ParticlesDesc {
                rate: 0.0,
                ..desc()
            },
            None,
            1,
        );
        let at = Transform::from_xyz(0.0, 1.0, 0.0);
        emitter.update(0.0, &at);
        emitter.update(0.5, &at);
        let p = emitter.particles[0];
        assert!(
            (p.velocity.y - 1.5).abs() < 1e-5,
            "gravity slows the rise: {p:?}"
        );
        assert!((p.position.y - 1.75).abs() < 1e-5, "{p:?}");
        let instance = emitter.instances().next().unwrap();
        assert!(
            (instance.size - 0.125).abs() < 1e-5,
            "halfway between 0.2 and 0.05"
        );
        assert!((instance.color[3] - 0.5).abs() < 1e-5, "halfway faded");
        emitter.emitting = false;
        emitter.update(0.6, &at);
        assert!(emitter.particles.is_empty());
        assert!(emitter.is_finished());
    }

    #[test]
    fn emission_is_seeded_and_stays_in_the_cone() {
        let wide = ParticlesDesc {
            spread_degrees: 30.0,
            burst: 50,
            max_particles: 50,
            ..desc()
        };
        let rotated = Transform::default().looking_to(Vec3::X, Vec3::Y);
        let mut a = ParticleEmitter::new(wide.clone(), None, 9);
        let mut b = ParticleEmitter::new(wide.clone(), None, 9);
        a.update(0.0, &rotated);
        b.update(0.0, &rotated);
        assert_eq!(a.particles, b.particles, "same seed, same particles");
        let axis = rotated.rotation * Vec3::Y;
        for p in &a.particles {
            let angle = p.velocity.normalize().angle_between(axis).to_degrees();
            assert!(angle <= 30.01, "{angle}");
        }

        let mut flat = ParticleEmitter::new(
            ParticlesDesc {
                flat: true,
                spread_degrees: 180.0,
                ..wide
            },
            None,
            3,
        );
        flat.update(0.0, &Transform::default());
        assert!(flat.particles.iter().all(|p| p.velocity.z == 0.0));
        emitter_duration_stops();
    }

    fn emitter_duration_stops() {
        let mut emitter = ParticleEmitter::new(
            ParticlesDesc {
                duration: Some(0.5),
                ..desc()
            },
            None,
            1,
        );
        emitter.update(0.3, &Transform::default());
        assert!(emitter.emitting);
        emitter.update(0.3, &Transform::default());
        assert!(!emitter.emitting);
    }
}
