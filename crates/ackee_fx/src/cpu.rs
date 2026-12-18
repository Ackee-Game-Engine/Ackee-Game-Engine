//! CPU modules (76b): a function of a graph function library, run for each particle through the
//! graph VM on the fixed step.
//!
//! A module is a function whose inputs and outputs are matched by **name**, so it declares only
//! what it reads and writes:
//!
//! | input      | type   | what it is                                                     |
//! |------------|--------|----------------------------------------------------------------|
//! | `position` | `vec3` | where the particle is                                          |
//! | `velocity` | `vec3` | how fast it is going                                           |
//! | `age`      | `f32`  | seconds since it was born                                      |
//! | `lifetime` | `f32`  | seconds it lives                                               |
//! | `life`     | `f32`  | `age / lifetime`, 0 to 1                                       |
//! | `delta`    | `f32`  | the fixed step, in seconds (0 in the spawn stack)              |
//! | `time`     | `f32`  | seconds since the emitter started                              |
//! | `id`       | `i32`  | its number in its emitter, in birth order                      |
//! | `random`   | `f32`  | a number in [0, 1) fixed for the particle (a hash of its `id`) |
//!
//! | output     | type   | what it does                                                   |
//! |------------|--------|----------------------------------------------------------------|
//! | `velocity` | `vec3` | its new velocity                                               |
//! | `position` | `vec3` | its new position                                               |
//! | `lifetime` | `f32`  | its new lifetime                                               |
//! | `kill`     | `bool` | true kills it now                                              |
//!
//! A module is pure: each particle's call sees only that particle, so how the particles are
//! split over threads cannot change what any of them becomes ([`run`] is tested at one to eight
//! threads), and the VM's arithmetic is the same `f32` operations in the same order whichever
//! language the game is written in. Because a CPU module moves particles where gameplay sees
//! them, its particles are stepped on the CPU rather than placed in closed form.

use std::path::Path;

use ackee_graph::registry::NodeRegistry;
use ackee_graph::vm::{self, NoHost, Program, Value};
use ackee_graph::{GraphAsset, PinType};

/// The fixed step CPU modules run at, in seconds: the engine's fixed tick.
pub const FIXED_STEP: f32 = 1.0 / 60.0;

/// The most fixed steps one update runs, so a long hitch does not stall the frame.
pub const MAX_STEPS: u32 = 8;

/// One particle as a module sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParticleIo {
    pub position: [f32; 3],
    pub velocity: [f32; 3],
    pub age: f32,
    pub lifetime: f32,
    pub id: u32,
    /// Set when a module's `kill` output is true.
    pub kill: bool,
}

/// What a module's inputs read, in its declared order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum In {
    Position,
    Velocity,
    Age,
    Lifetime,
    Life,
    Delta,
    Time,
    Id,
    Random,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Out {
    Position,
    Velocity,
    Lifetime,
    Kill,
}

/// A CPU module compiled for the VM.
#[derive(Debug, Clone)]
pub struct CpuModule {
    pub graph: String,
    pub function: String,
    program: Program,
    inputs: Vec<In>,
    outputs: Vec<Out>,
}

fn expect_type(name: &str, ty: &PinType, want: &str) -> Result<(), String> {
    let wanted = PinType::parse(want).map_err(|e| e.to_string())?;
    if *ty == wanted {
        Ok(())
    } else {
        Err(format!("`{name}` must be a {want}"))
    }
}

impl CpuModule {
    /// Compiles `function` of a function library graph.
    pub fn compile(asset: &GraphAsset, graph: &str, function: &str) -> Result<Self, String> {
        let declared = asset
            .functions
            .iter()
            .find(|f| f.name == function)
            .ok_or_else(|| format!("{graph}: no function `{function}`"))?;
        let mut inputs = Vec::new();
        for param in &declared.inputs {
            let (which, ty) = match param.name.as_str() {
                "position" => (In::Position, "vec3"),
                "velocity" => (In::Velocity, "vec3"),
                "age" => (In::Age, "f32"),
                "lifetime" => (In::Lifetime, "f32"),
                "life" => (In::Life, "f32"),
                "delta" => (In::Delta, "f32"),
                "time" => (In::Time, "f32"),
                "id" => (In::Id, "i32"),
                "random" => (In::Random, "f32"),
                other => return Err(format!("{graph}: `{other}` is not a particle input")),
            };
            expect_type(&param.name, &param.ty, ty).map_err(|e| format!("{graph}: {e}"))?;
            inputs.push(which);
        }
        let mut outputs = Vec::new();
        for param in &declared.outputs {
            let (which, ty) = match param.name.as_str() {
                "position" => (Out::Position, "vec3"),
                "velocity" => (Out::Velocity, "vec3"),
                "lifetime" => (Out::Lifetime, "f32"),
                "kill" => (Out::Kill, "bool"),
                other => return Err(format!("{graph}: `{other}` is not a particle output")),
            };
            expect_type(&param.name, &param.ty, ty).map_err(|e| format!("{graph}: {e}"))?;
            outputs.push(which);
        }
        let output = asset.compile(&NodeRegistry::with_builtins());
        let compiled = output.graph.ok_or_else(|| {
            let messages: Vec<String> =
                output.diagnostics.iter().map(ToString::to_string).collect();
            format!("{graph}: {}", messages.join("; "))
        })?;
        Ok(Self {
            graph: graph.to_owned(),
            function: function.to_owned(),
            program: Program::new(compiled),
            inputs,
            outputs,
        })
    }

    /// Reads and compiles a module from its file.
    pub fn load(asset_root: &Path, graph: &str, function: &str) -> Result<Self, String> {
        let path = asset_root.join(graph);
        let text = ackee_vfs::read_to_string(&path).map_err(|e| format!("{graph}: {e}"))?;
        let asset = GraphAsset::parse(&text, &path).map_err(|e| e.to_string())?;
        Self::compile(&asset, graph, function)
    }

    /// Runs the module once for one particle.
    fn call(
        &self,
        instance: &mut vm::Instance,
        particle: &mut ParticleIo,
        delta: f32,
        time: f32,
    ) -> Result<(), String> {
        let args: Vec<Value> = self
            .inputs
            .iter()
            .map(|input| match input {
                In::Position => Value::Vec3(particle.position),
                In::Velocity => Value::Vec3(particle.velocity),
                In::Age => Value::F32(particle.age),
                In::Lifetime => Value::F32(particle.lifetime),
                In::Life => Value::F32(if particle.lifetime > 0.0 {
                    (particle.age / particle.lifetime).clamp(0.0, 1.0)
                } else {
                    1.0
                }),
                In::Delta => Value::F32(delta),
                In::Time => Value::F32(time),
                In::Id => Value::I32(particle.id as i32),
                In::Random => Value::F32(random(particle.id)),
            })
            .collect();
        let results = vm::call(&self.program, instance, &mut NoHost, &self.function, &args)
            .map_err(|e| format!("{}: {e}", self.graph))?;
        for (out, value) in self.outputs.iter().zip(results) {
            match (out, value) {
                (Out::Position, Value::Vec3(v)) => particle.position = v,
                (Out::Velocity, Value::Vec3(v)) => particle.velocity = v,
                (Out::Lifetime, Value::F32(v)) => particle.lifetime = v.max(0.0),
                (Out::Kill, Value::Bool(k)) => particle.kill |= k,
                (_, other) => {
                    return Err(format!("{}: an output came back as {other:?}", self.graph));
                }
            }
        }
        Ok(())
    }
}

/// A number in [0, 1) fixed for particle `id`: the top 24 bits of a 32-bit integer hash.
pub fn random(id: u32) -> f32 {
    let mut x = id.wrapping_mul(0x9e37_79b9) ^ 0x85eb_ca6b;
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    (x >> 8) as f32 / (1u32 << 24) as f32
}

/// Runs `module` once for every particle, split over `threads` threads (1 runs on the caller's).
/// Each particle's call sees only that particle, so the split never changes the result.
pub fn run(
    module: &CpuModule,
    particles: &mut [ParticleIo],
    delta: f32,
    time: f32,
    threads: usize,
) -> Result<(), String> {
    let threads = threads.max(1).min(particles.len().max(1));
    if threads == 1 {
        let mut instance = module.program.instantiate();
        for particle in particles.iter_mut() {
            module.call(&mut instance, particle, delta, time)?;
        }
        return Ok(());
    }
    let chunk = particles.len().div_ceil(threads);
    std::thread::scope(|scope| {
        let handles: Vec<_> = particles
            .chunks_mut(chunk)
            .map(|part| {
                scope.spawn(move || {
                    let mut instance = module.program.instantiate();
                    for particle in part.iter_mut() {
                        module.call(&mut instance, particle, delta, time)?;
                    }
                    Ok::<(), String>(())
                })
            })
            .collect();
        handles.into_iter().try_for_each(|h| {
            h.join()
                .unwrap_or_else(|_| Err("a module thread panicked".into()))
        })
    })
}

/// An emitter's CPU modules and the time they owe: the update modules run every fixed step,
/// the spawn modules once on each new particle.
#[derive(Debug, Clone, Default)]
pub struct CpuStack {
    pub spawn: Vec<CpuModule>,
    pub update: Vec<CpuModule>,
    /// Seconds not yet run as fixed steps.
    owed: f32,
    /// The number the next new particle will have: everything below has been spawned through
    /// the spawn modules.
    pub spawned_below: u32,
    /// Seconds of fixed steps run.
    pub time: f32,
    /// A module that failed is reported once and the stack stops.
    pub error: Option<String>,
}

impl CpuStack {
    pub fn new(spawn: Vec<CpuModule>, update: Vec<CpuModule>) -> Self {
        Self {
            spawn,
            update,
            ..Default::default()
        }
    }

    pub fn is_empty(&self) -> bool {
        self.spawn.is_empty() && self.update.is_empty()
    }

    /// Runs the spawn modules on the particles not yet spawned through them (ids at or above
    /// [`CpuStack::spawned_below`], in order), then owes `delta` and runs the update modules for
    /// each whole fixed step owed. Returns the fixed steps run.
    pub fn advance(
        &mut self,
        particles: &mut [ParticleIo],
        delta: f32,
        threads: usize,
    ) -> Result<u32, String> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        let result = self.advance_inner(particles, delta, threads);
        if let Err(error) = &result {
            self.error = Some(error.clone());
        }
        result
    }

    fn advance_inner(
        &mut self,
        particles: &mut [ParticleIo],
        delta: f32,
        threads: usize,
    ) -> Result<u32, String> {
        if !self.spawn.is_empty() {
            let from = particles
                .iter()
                .position(|p| p.id >= self.spawned_below)
                .unwrap_or(particles.len());
            let fresh = &mut particles[from..];
            for module in &self.spawn {
                run(module, fresh, 0.0, self.time, threads)?;
            }
        }
        if let Some(last) = particles.last() {
            self.spawned_below = self.spawned_below.max(last.id.wrapping_add(1));
        }
        self.owed += delta.max(0.0);
        let mut steps = 0;
        while self.owed >= FIXED_STEP - 1.0e-6 && steps < MAX_STEPS {
            self.owed -= FIXED_STEP;
            for module in &self.update {
                run(module, particles, FIXED_STEP, self.time, threads)?;
            }
            self.time += FIXED_STEP;
            steps += 1;
        }
        if steps == MAX_STEPS {
            self.owed = self.owed.min(FIXED_STEP);
        }
        Ok(steps)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) const SWIRL: &str = r#"(
        version: 1,
        kind: FunctionLibrary,
        functions: [
            (
                name: "Update",
                inputs: [
                    (name: "velocity", type: "vec3"),
                    (name: "random", type: "f32"),
                    (name: "delta", type: "f32"),
                ],
                outputs: [(name: "velocity", type: "vec3")],
                flags: [pure],
                nodes: [
                    (id: 1, key: "function.Entry"),
                    (id: 2, key: "math.Scale.vec3"),
                    (id: 3, key: "math.Add.f32"),
                    (id: 4, key: "function.Return"),
                ],
                links: [
                    (from: (1, "then"), to: (4, "exec")),
                    (from: (1, "velocity"), to: (2, "Value")),
                    (from: (1, "random"), to: (3, "A")),
                    (from: (1, "delta"), to: (3, "B")),
                    (from: (3, "Result"), to: (2, "Scale")),
                    (from: (2, "Result"), to: (4, "velocity")),
                ],
            ),
        ],
    )"#;

    #[test]
    fn random_is_in_range_and_fixed() {
        for id in 0..1000 {
            let r = random(id);
            assert!((0.0..1.0).contains(&r));
            assert_eq!(r.to_bits(), random(id).to_bits());
        }
        assert_ne!(random(1), random(2));
    }

    #[test]
    fn inputs_must_be_particle_names() {
        let asset = GraphAsset::parse(
            &SWIRL.replace("\"random\"", "\"luck\""),
            Path::new("m.graph.ron"),
        )
        .unwrap();
        let error = CpuModule::compile(&asset, "m.graph.ron", "Update").unwrap_err();
        assert!(error.contains("not a particle input"), "{error}");
    }
}
