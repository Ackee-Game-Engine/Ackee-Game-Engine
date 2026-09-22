//! Particle emitters: emission (deterministic, seeded) and the billboards they draw.
//!
//! A particle's motion follows from where and how fast it was born and how old it is, so a
//! particle can be placed without stepping it: gravity accelerates it and drag slows it
//! exponentially ([`ParticleEmitter::motion`]). The CPU only ages particles, emits new ones and
//! drops dead ones. Placing them, sizing them and fading them is the work the Full tier's
//! compute pass does (`particles.wgsl`); the Downlevel tier does it on the CPU in
//! [`ParticleEmitter::instances`].

use ackee_core::Handle;
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::Component;
use ackee_scene::format::ParticlesDesc;
use ackee_scene::{Rng, Transform};

use crate::renderer::GpuTexture;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Particle {
    /// Where the particle was born.
    pub position: Vec3,
    /// How fast it left, before gravity and drag.
    pub velocity: Vec3,
    /// The velocity the wind adds to it for the whole of its life: the wind at the emitter
    /// when it was born, times how much this emitter's particles follow the wind
    /// ([`ParticlesDesc::wind`]). Read at birth and never again, so a gust that arrives after
    /// a puff of smoke has left does not overtake it.
    pub wind: Vec3,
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
    /// The wind at this emitter, in meters a second ([`ParticleEmitter::set_wind`]).
    wind: Vec3,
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
            wind: Vec3::ZERO,
            spawn_debt: 0.0,
            rng: Rng::new(seed),
            texture,
            desc,
        }
    }

    /// Sets the wind at this emitter, in meters a second, world space.
    ///
    /// Particles read it when they are born and carry it for the rest of their lives, so this
    /// changes where the next ones drift and leaves the ones already in the air alone. Still
    /// air -- the default -- is what every emitter had before there was weather, and an
    /// emitter whose [`ParticlesDesc::wind`] is zero ignores it either way.
    pub fn set_wind(&mut self, wind: Vec3) {
        self.wind = wind;
    }

    /// The wind at this emitter.
    pub fn wind(&self) -> Vec3 {
        self.wind
    }

    /// Emits `count` particles on the next update.
    pub fn burst(&mut self, count: u32) {
        self.pending_burst = self.pending_burst.saturating_add(count);
    }

    /// Stopped emitting, nothing waiting to burst, and every particle has died.
    pub fn is_finished(&self) -> bool {
        !self.emitting && self.pending_burst == 0 && self.particles.is_empty()
    }

    /// Where a particle born with `velocity` has moved to after `age` seconds, and how fast it
    /// is going: gravity accelerates it, and drag slows it exponentially (`v' = g - drag * v`).
    ///
    /// `wind` is the constant velocity the wind gives it ([`Particle::wind`]), which the
    /// closed form adds as `wind * age`: a drift downwind that neither gravity nor drag bends,
    /// so an emitter with [`ParticlesDesc::wind`] of 1 in a five-meter-a-second wind has moved
    /// its smoke five meters downwind a second later.
    pub fn motion(&self, velocity: Vec3, wind: Vec3, age: f32) -> (Vec3, Vec3) {
        let gravity = Vec3::from(self.desc.gravity);
        let drag = self.desc.drag.max(0.0);
        if drag <= 1e-4 {
            return (
                velocity * age + gravity * (0.5 * age * age) + wind * age,
                velocity + gravity * age + wind,
            );
        }
        // The speed drag alone would settle at, and how much of the difference is left.
        let terminal = gravity / drag;
        let decay = (-drag * age).exp();
        let difference = velocity - terminal;
        (
            terminal * age + difference * ((1.0 - decay) / drag) + wind * age,
            terminal + difference * decay + wind,
        )
    }

    /// Where a particle is now.
    pub fn position_of(&self, particle: &Particle) -> Vec3 {
        particle.position
            + self
                .motion(particle.velocity, particle.wind, particle.age)
                .0
    }

    /// How fast a particle is going now.
    pub fn velocity_of(&self, particle: &Particle) -> Vec3 {
        self.motion(particle.velocity, particle.wind, particle.age)
            .1
    }

    /// Ages the particles, drops the dead ones and emits new ones, with the emitter at
    /// `transform`. Particles are placed by their age, so nothing is stepped here.
    pub fn update(&mut self, delta: f32, transform: &Transform) {
        let delta = delta.max(0.0);
        for particle in &mut self.particles {
            particle.age += delta;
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
            // Folded here rather than at every step: how much a particle follows the wind is
            // decided once, at birth, so what it carries is a velocity and not two numbers.
            wind: self.wind * self.desc.wind,
            age: 0.0,
            lifetime: self.rng.range(min_life, max_life).max(0.01),
        }
    }

    /// Position, size and color of each live particle (what `particles.wgsl` computes on the
    /// Full tier).
    pub fn instances(&self) -> impl Iterator<Item = ParticleInstance> + '_ {
        let [size_start, size_end] = self.desc.size;
        self.particles.iter().map(move |p| {
            let t = (p.age / p.lifetime).clamp(0.0, 1.0);
            let color = std::array::from_fn(|i| {
                self.desc.color_start[i] + (self.desc.color_end[i] - self.desc.color_start[i]) * t
            });
            ParticleInstance {
                center: self.position_of(p).to_array(),
                size: size_start + (size_end - size_start) * t,
                color,
            }
        })
    }

    /// Each live particle's birth state and age, for the compute pass, with `emitter` as its
    /// index into the emitter parameters.
    pub(crate) fn states(&self, emitter: u32) -> impl Iterator<Item = ParticleState> + '_ {
        self.particles.iter().map(move |p| ParticleState {
            position_age: p.position.extend(p.age).to_array(),
            velocity_lifetime: p.velocity.extend(p.lifetime).to_array(),
            wind: p.wind.extend(0.0).to_array(),
            emitter: [emitter, 0, 0, 0],
        })
    }

    /// The emitter's simulation parameters for the compute pass.
    pub(crate) fn params(&self) -> EmitterParams {
        let [size_start, size_end] = self.desc.size;
        EmitterParams {
            gravity_drag: Vec3::from(self.desc.gravity)
                .extend(self.desc.drag.max(0.0))
                .to_array(),
            size: [size_start, size_end, 0.0, 0.0],
            color_start: self.desc.color_start,
            color_end: self.desc.color_end,
        }
    }
}

/// A particle's birth state, age and emitter, as the compute pass reads it.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct ParticleState {
    pub position_age: [f32; 4],
    pub velocity_lifetime: [f32; 4],
    /// xyz: the velocity the wind gives it, for the whole of its life.
    pub wind: [f32; 4],
    pub emitter: [u32; 4],
}

/// What the compute pass needs of an emitter: `xyz` gravity and `w` drag, the size at birth and
/// death, and the colors.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct EmitterParams {
    pub gravity_drag: [f32; 4],
    pub size: [f32; 4],
    pub color_start: [f32; 4],
    pub color_end: [f32; 4],
}

/// Per-particle GPU data.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ParticleInstance {
    pub center: [f32; 3],
    pub size: f32,
    pub color: [f32; 4],
}

/// The Full tier's particle simulation: a compute pass that turns every live particle's birth
/// state and age into the instance the billboard pipeline draws.
pub(crate) struct ParticleCompute {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::ComputePipeline,
    states: wgpu::Buffer,
    params: wgpu::Buffer,
    counts: wgpu::Buffer,
    /// The bind group and what it was built for: the instance buffer's generation and the
    /// capacities of the state and parameter buffers.
    bind_group: Option<(u64, usize, usize, wgpu::BindGroup)>,
    particles: u32,
}

impl ParticleCompute {
    pub fn new(device: &wgpu::Device, shader: &str, cache: Option<&wgpu::PipelineCache>) -> Self {
        let storage = |binding, read_only| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee particle simulation layout"),
            entries: &[
                storage(0, true),
                storage(1, true),
                storage(2, false),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let pipeline = Self::pipeline(device, &layout, shader, cache);
        Self {
            states: storage_buffer(device, "ackee particle states", size_of::<ParticleState>()),
            params: storage_buffer(
                device,
                "ackee particle emitters",
                size_of::<EmitterParams>(),
            ),
            counts: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee particle counts"),
                size: 16,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            layout,
            pipeline,
            bind_group: None,
            particles: 0,
        }
    }

    fn pipeline(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        shader: &str,
        cache: Option<&wgpu::PipelineCache>,
    ) -> wgpu::ComputePipeline {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee particle shader"),
            source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(shader)),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee particle simulation layout"),
            bind_group_layouts: &[Some(layout)],
            immediate_size: 0,
        });
        device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("ackee particle simulation"),
            layout: Some(&pipeline_layout),
            module: &module,
            entry_point: Some("cs_particles"),
            compilation_options: Default::default(),
            cache,
        })
    }

    pub fn rebuild_pipeline(
        &mut self,
        device: &wgpu::Device,
        shader: &str,
        cache: Option<&wgpu::PipelineCache>,
    ) {
        self.pipeline = Self::pipeline(device, &self.layout, shader, cache);
    }

    /// Uploads the frame's particles and emitters, ready for [`ParticleCompute::run`].
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        instances: &wgpu::Buffer,
        generation: u64,
        states: &[ParticleState],
        params: &[EmitterParams],
    ) {
        self.particles = states.len() as u32;
        if states.is_empty() {
            return;
        }
        let grow = |buffer: &mut wgpu::Buffer, label, needed: usize, stride: usize| {
            let capacity = (buffer.size() as usize / stride).max(1);
            if needed > capacity {
                *buffer = storage_buffer(device, label, needed.next_power_of_two() * stride);
                return true;
            }
            false
        };
        let grew = grow(
            &mut self.states,
            "ackee particle states",
            states.len(),
            size_of::<ParticleState>(),
        ) | grow(
            &mut self.params,
            "ackee particle emitters",
            params.len(),
            size_of::<EmitterParams>(),
        );
        let sizes = (self.states.size() as usize, self.params.size() as usize);
        let stale = self
            .bind_group
            .as_ref()
            .is_none_or(|&(built, states, params, _)| {
                (built, states, params) != (generation, sizes.0, sizes.1)
            });
        if grew || stale {
            fn entry(binding: u32, buffer: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
                wgpu::BindGroupEntry {
                    binding,
                    resource: buffer.as_entire_binding(),
                }
            }
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ackee particle simulation"),
                layout: &self.layout,
                entries: &[
                    entry(0, &self.states),
                    entry(1, &self.params),
                    entry(2, instances),
                    entry(3, &self.counts),
                ],
            });
            self.bind_group = Some((generation, sizes.0, sizes.1, group));
        }
        queue.write_buffer(&self.states, 0, bytemuck::cast_slice(states));
        queue.write_buffer(&self.params, 0, bytemuck::cast_slice(params));
        queue.write_buffer(
            &self.counts,
            0,
            bytemuck::cast_slice(&[self.particles, 0, 0, 0]),
        );
    }

    /// Places, sizes and fades this frame's particles.
    pub fn run(&self, encoder: &mut wgpu::CommandEncoder) {
        let Some((.., group)) = &self.bind_group else {
            return;
        };
        if self.particles == 0 {
            return;
        }
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("ackee particle simulation"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, group, &[]);
        pass.dispatch_workgroups(self.particles.div_ceil(64), 1, 1);
    }
}

fn storage_buffer(device: &wgpu::Device, label: &str, size: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size.max(16) as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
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
            (emitter.velocity_of(&p).y - 1.5).abs() < 1e-5,
            "gravity slows the rise: {p:?}"
        );
        // 1 + 2 * 0.5 - 0.5 * 1 * 0.25
        assert!((emitter.position_of(&p).y - 1.875).abs() < 1e-5, "{p:?}");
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
            assert_eq!(p.age, 0.0);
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

    #[test]
    fn drag_settles_at_the_terminal_speed() {
        let emitter = ParticleEmitter::new(
            ParticlesDesc {
                gravity: [0.0, -10.0, 0.0],
                drag: 2.0,
                ..desc()
            },
            None,
            1,
        );
        let start = Vec3::new(4.0, 0.0, 0.0);
        // Terminal speed is gravity / drag, reached from any start.
        let (_, late) = emitter.motion(start, Vec3::ZERO, 10.0);
        assert!((late - Vec3::new(0.0, -5.0, 0.0)).length() < 1e-3, "{late}");
        // Over a short step the motion matches a small Euler integration closely.
        let (offset, _) = emitter.motion(start, Vec3::ZERO, 0.01);
        assert!((offset - start * 0.01).length() < 1e-3, "{offset}");
        let no_drag = ParticleEmitter::new(desc(), None, 1);
        assert_eq!(
            no_drag.motion(Vec3::Y, Vec3::ZERO, 0.0),
            (Vec3::ZERO, Vec3::Y)
        );
        // The wind is a constant velocity on top of all of it, in both halves of the answer:
        // a drift of its own, and a speed neither gravity nor drag bends.
        let breeze = Vec3::new(3.0, 0.0, -1.0);
        let (drifted, blown) = emitter.motion(start, breeze, 2.0);
        let (plain, calm) = emitter.motion(start, Vec3::ZERO, 2.0);
        assert!(
            (drifted - plain - breeze * 2.0).length() < 1e-5,
            "{drifted}"
        );
        assert!((blown - calm - breeze).length() < 1e-5, "{blown}");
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
