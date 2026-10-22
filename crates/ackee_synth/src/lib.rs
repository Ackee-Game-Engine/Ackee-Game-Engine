//! Procedural audio (Phase 64): sound made by a graph of signal nodes, in the manner of
//! Unreal's MetaSounds.
//!
//! A synth graph (`*.synth.ron`) is an [`ackee_graph::GraphAsset`] of kind
//! [`Synth`](ackee_graph::GraphKind::Synth), edited in the graph editor like any graph: nodes
//! from [`ackee_graph::synth_nodes`] (oscillators, noise, sample and granular players,
//! envelopes, LFOs, Phase 40's filters and effects, mixers, delays, a clock and a step
//! sequencer, gameplay's parameters and triggers) wired output to input, one `Output` node at
//! the end. [`Program::from_graph`] checks it and orders it; a [`Voice`] plays it.
//!
//! # Determinism
//!
//! A voice works in blocks of [`BLOCK`] samples, whatever size of buffer it is asked to fill,
//! and applies parameter changes and triggers at the start of the block they arrive before. Its
//! arithmetic is plain `f32` in a fixed order; its oscillators use their own polynomial sine
//! rather than the platform's; its noise and grains come from a seeded generator. So a graph
//! rendered offline ([`render`]) with the same seed, rate and events gives the same bytes every
//! time, which is what its tests compare, and the live voice on kira's thread
//! ([`SynthSoundData`]) is the same code.
//!
//! The same bytes on every platform, too. Every transcendental function a node reaches (the
//! filters' and the EQ's coefficients and sweeps, the reverb's decay, the compressor's decibels,
//! the semitone ratio) is `libm`'s, built from the operations IEEE 754 rounds the same way
//! everywhere, never the platform's maths library; the sine is the crate's own polynomial; and
//! Rust neither fuses a multiply into an add nor reorders float arithmetic unasked. A render's
//! hash is pinned in the tests, so a platform that disagreed would fail them.
//!
//! The cost of a voice is the sum of its nodes' and is measured per voice
//! ([`Voice::render`] over a second of audio); see the book's Procedural audio chapter.

mod live;
mod nodes;

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use ackee_graph::{GraphAsset, PropertyLiteral, SynthSettingKind, synth_node};

pub use live::{SynthCommand, SynthControl, SynthShared, SynthSoundData};
pub use nodes::{FixedTempo, TempoSource, sine};

/// Samples a voice computes at a time.
pub const BLOCK: usize = 64;

/// A decoded sound for the sample and granular players: one channel at its own rate.
#[derive(Debug, Clone, PartialEq)]
pub struct SampleData {
    pub rate: u32,
    pub frames: Vec<f32>,
}

/// Where an unwired input comes from: a constant, or another node's output.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Source {
    Const(f32),
    /// The output's slot in the voice's buffers.
    Wire(usize),
}

/// The waveforms oscillators and LFOs play.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wave {
    Sine,
    Saw,
    Square,
    Triangle,
}

/// The colours of noise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoiseColor {
    White,
    Pink,
    Brown,
}

/// What a node does, with its settings.
#[derive(Debug, Clone)]
pub(crate) enum Kind {
    Oscillator(Wave),
    Wavetable(Arc<[f32]>),
    Noise(NoiseColor),
    Sampler {
        data: Option<Arc<SampleData>>,
        loop_start: f32,
        loop_end: f32,
        autoplay: bool,
    },
    Granular(Option<Arc<SampleData>>),
    Adsr,
    Curve(Arc<[(f32, f32)]>),
    Lfo(Wave),
    Filter {
        high_pass: bool,
    },
    Eq,
    Reverb,
    Compressor,
    Delay {
        max_seconds: f32,
    },
    Mixer,
    Add,
    Multiply,
    MapRange,
    Semitones,
    Smooth,
    Clock {
        music: bool,
    },
    Sequencer(Arc<[f32]>),
    Parameter(usize),
    Trigger(usize),
    Output,
}

/// One node of a program.
#[derive(Debug, Clone)]
pub(crate) struct ProgramNode {
    pub kind: Kind,
    pub inputs: Vec<Source>,
    /// Its outputs' first slot.
    pub first_output: usize,
}

/// A parameter gameplay sets.
#[derive(Debug, Clone, PartialEq)]
pub struct ParameterDef {
    pub name: String,
    pub default: f32,
    /// Seconds to ease towards a new value; 0 jumps.
    pub smoothing: f32,
}

/// A synth graph, checked and ordered for playing: shared by every voice of it.
#[derive(Debug, Clone)]
pub struct Program {
    pub(crate) nodes: Vec<ProgramNode>,
    pub(crate) slots: usize,
    parameters: Vec<ParameterDef>,
    triggers: Vec<String>,
}

fn number(literal: Option<&PropertyLiteral>, default: f32) -> Result<f32, String> {
    match literal {
        None => Ok(default),
        Some(PropertyLiteral::Number(n)) => Ok(*n as f32),
        Some(other) => Err(format!("{other:?} is not a number")),
    }
}

fn numbers(literal: Option<&PropertyLiteral>) -> Result<Vec<f32>, String> {
    match literal {
        None => Ok(Vec::new()),
        Some(PropertyLiteral::Vector(v)) => Ok(v.iter().map(|x| *x as f32).collect()),
        Some(PropertyLiteral::Number(n)) => Ok(vec![*n as f32]),
        Some(PropertyLiteral::List(items)) => {
            items.iter().map(|item| number(Some(item), 0.0)).collect()
        }
        Some(other) => Err(format!("{other:?} is not a list of numbers")),
    }
}

fn points(literal: Option<&PropertyLiteral>) -> Result<Vec<(f32, f32)>, String> {
    let flat = |v: &[f64]| -> Result<Vec<(f32, f32)>, String> {
        if !v.len().is_multiple_of(2) {
            return Err("points come in (time, value) pairs".into());
        }
        Ok(v.chunks(2).map(|p| (p[0] as f32, p[1] as f32)).collect())
    };
    let points = match literal {
        None => Vec::new(),
        Some(PropertyLiteral::Vector(v)) => flat(v)?,
        Some(PropertyLiteral::List(items)) => {
            let mut out = Vec::new();
            for item in items {
                match item {
                    PropertyLiteral::Vector(v) if v.len() == 2 => {
                        out.push((v[0] as f32, v[1] as f32));
                    }
                    _ => return Err("each point is (time, value)".into()),
                }
            }
            out
        }
        Some(other) => return Err(format!("{other:?} is not a list of points")),
    };
    if points.windows(2).any(|w| w[1].0 < w[0].0) {
        return Err("points go forward in time".into());
    }
    Ok(points)
}

fn text<'a>(literal: Option<&'a PropertyLiteral>, default: &'a str) -> Result<&'a str, String> {
    match literal {
        None => Ok(default),
        Some(PropertyLiteral::Text(t)) => Ok(t),
        Some(other) => Err(format!("{other:?} is not text")),
    }
}

fn wave(name: &str) -> Wave {
    match name {
        "Saw" => Wave::Saw,
        "Square" => Wave::Square,
        "Triangle" => Wave::Triangle,
        _ => Wave::Sine,
    }
}

impl Program {
    /// Builds a synth graph. `samples` loads the audio files its players name (relative to the
    /// asset root); a file it cannot load is an error.
    pub fn from_graph(
        asset: &GraphAsset,
        samples: &dyn Fn(&str) -> Option<Arc<SampleData>>,
    ) -> Result<Self, String> {
        if !asset.is_synth() {
            return Err("not a synth graph".into());
        }
        let [graph] = asset.event_graphs.as_slice() else {
            return Err("a synth graph has one graph of signals".into());
        };
        // Every node, by id, in id order: the order a tie in the evaluation order falls to.
        let mut ids: Vec<_> = graph.nodes.iter().map(|n| n.id).collect();
        ids.sort();
        let index_of: HashMap<_, usize> = ids.iter().enumerate().map(|(i, id)| (*id, i)).collect();
        let by_id: HashMap<_, _> = graph.nodes.iter().map(|n| (n.id, n)).collect();
        let entries: Vec<_> = ids
            .iter()
            .map(|id| {
                let node = by_id[id];
                synth_node(&node.key)
                    .map(|entry| (node, entry))
                    .ok_or_else(|| format!("node {} is not a synth node (`{}`)", id.0, node.key))
            })
            .collect::<Result<_, _>>()?;
        // Wires into each input.
        let mut wires: HashMap<(usize, &str), (usize, usize)> = HashMap::new();
        for link in &graph.links {
            let (Some(&from), Some(&to)) = (index_of.get(&link.from.0), index_of.get(&link.to.0))
            else {
                return Err("a wire joins a node that is not there".into());
            };
            let output = entries[from]
                .1
                .outputs
                .iter()
                .position(|o| *o == link.from.1)
                .ok_or_else(|| {
                    format!(
                        "`{}` has no output `{}`",
                        entries[from].1.title, link.from.1
                    )
                })?;
            if !entries[to]
                .1
                .inputs
                .iter()
                .any(|(name, _)| *name == link.to.1)
            {
                return Err(format!(
                    "`{}` has no input `{}`",
                    entries[to].1.title, link.to.1
                ));
            }
            if wires
                .insert((to, link.to.1.as_str()), (from, output))
                .is_some()
            {
                return Err(format!(
                    "two wires reach `{}` of `{}`",
                    link.to.1, entries[to].1.title
                ));
            }
        }
        // The order to run them in: every node after what feeds it, ties by id.
        let mut feeds: Vec<Vec<usize>> = vec![Vec::new(); entries.len()];
        let mut waiting = vec![0usize; entries.len()];
        for (&(to, _), &(from, _)) in &wires {
            feeds[from].push(to);
            waiting[to] += 1;
        }
        let mut ready: std::collections::BTreeSet<usize> =
            (0..entries.len()).filter(|&i| waiting[i] == 0).collect();
        let mut order = Vec::with_capacity(entries.len());
        while let Some(next) = ready.pop_first() {
            order.push(next);
            for &to in &feeds[next] {
                waiting[to] -= 1;
                if waiting[to] == 0 {
                    ready.insert(to);
                }
            }
        }
        if order.len() != entries.len() {
            return Err("the graph loops back on itself; a Delay's feedback is how to echo".into());
        }
        // Only what reaches the output plays.
        let output = entries
            .iter()
            .position(|(n, _)| n.key == "synth.Output")
            .ok_or("a synth graph has an Output node")?;
        if entries
            .iter()
            .filter(|(n, _)| n.key == "synth.Output")
            .count()
            != 1
        {
            return Err("a synth graph has one Output node".into());
        }
        let mut needed = vec![false; entries.len()];
        let mut stack = vec![output];
        while let Some(node) = stack.pop() {
            if std::mem::replace(&mut needed[node], true) {
                continue;
            }
            for (&(to, _), &(from, _)) in &wires {
                if to == node {
                    stack.push(from);
                }
            }
        }
        // Slots: each kept node's outputs, in order.
        let mut first_output = vec![0usize; entries.len()];
        let mut slots = 0;
        for &i in order.iter().filter(|&&i| needed[i]) {
            first_output[i] = slots;
            slots += entries[i].1.outputs.len();
        }
        let mut parameters: Vec<ParameterDef> = Vec::new();
        let mut triggers: Vec<String> = Vec::new();
        let mut nodes = Vec::new();
        for &i in order.iter().filter(|&&i| needed[i]) {
            let (node, entry) = entries[i];
            let here = |e: String| format!("`{}` (node {}): {e}", entry.title, node.id.0);
            let setting = |name: &str| node.settings.get(name);
            for name in node.settings.keys() {
                if !entry.settings.iter().any(|s| s.name == name) {
                    return Err(here(format!("no setting `{name}`")));
                }
            }
            let sample = |name: &str| -> Result<Option<Arc<SampleData>>, String> {
                let path = text(setting(name), "").map_err(here)?;
                if path.is_empty() {
                    return Ok(None);
                }
                samples(path)
                    .map(Some)
                    .ok_or_else(|| here(format!("cannot load `{path}`")))
            };
            let kind = match entry.key {
                "synth.Oscillator" => {
                    Kind::Oscillator(wave(text(setting("wave"), "Sine").map_err(here)?))
                }
                "synth.Wavetable" => {
                    let table = numbers(setting("table")).map_err(here)?;
                    let table: Vec<f32> = if table.is_empty() {
                        vec![0.0, 1.0, 0.0, -1.0]
                    } else {
                        table
                    };
                    Kind::Wavetable(table.into())
                }
                "synth.Noise" => {
                    Kind::Noise(match text(setting("color"), "White").map_err(here)? {
                        "Pink" => NoiseColor::Pink,
                        "Brown" => NoiseColor::Brown,
                        _ => NoiseColor::White,
                    })
                }
                "synth.Sampler" => Kind::Sampler {
                    data: sample("sample")?,
                    loop_start: number(setting("loop_start"), 0.0).map_err(here)?,
                    loop_end: number(setting("loop_end"), 0.0).map_err(here)?,
                    autoplay: match setting("autoplay") {
                        None => false,
                        Some(PropertyLiteral::Bool(true)) => true,
                        Some(PropertyLiteral::Bool(false)) => false,
                        Some(_) => return Err(here("`autoplay` is true or false".into())),
                    },
                },
                "synth.Granular" => Kind::Granular(sample("sample")?),
                "synth.Adsr" => Kind::Adsr,
                "synth.Curve" => Kind::Curve(points(setting("points")).map_err(here)?.into()),
                "synth.Lfo" => Kind::Lfo(wave(text(setting("wave"), "Sine").map_err(here)?)),
                "synth.Filter" => Kind::Filter {
                    high_pass: text(setting("mode"), "LowPass").map_err(here)? == "HighPass",
                },
                "synth.Eq" => Kind::Eq,
                "synth.Reverb" => Kind::Reverb,
                "synth.Compressor" => Kind::Compressor,
                "synth.Delay" => Kind::Delay {
                    max_seconds: number(setting("max_seconds"), 2.0)
                        .map_err(here)?
                        .clamp(0.01, 10.0),
                },
                "synth.Mixer" => Kind::Mixer,
                "synth.Add" => Kind::Add,
                "synth.Multiply" => Kind::Multiply,
                "synth.MapRange" => Kind::MapRange,
                "synth.Semitones" => Kind::Semitones,
                "synth.Smooth" => Kind::Smooth,
                "synth.Clock" => Kind::Clock {
                    music: matches!(setting("music"), Some(PropertyLiteral::Bool(true))),
                },
                "synth.Sequencer" => {
                    let steps = numbers(setting("steps")).map_err(here)?;
                    Kind::Sequencer(if steps.is_empty() {
                        vec![1.0].into()
                    } else {
                        steps.into()
                    })
                }
                "synth.Parameter" => {
                    let name = text(setting("name"), "").map_err(here)?;
                    if name.is_empty() {
                        return Err(here("a parameter has a name".into()));
                    }
                    if parameters.iter().any(|p| p.name == name) {
                        return Err(here(format!("two parameters are called `{name}`")));
                    }
                    parameters.push(ParameterDef {
                        name: name.to_owned(),
                        default: number(setting("default"), 0.0).map_err(here)?,
                        smoothing: number(setting("smoothing"), 0.0).map_err(here)?.max(0.0),
                    });
                    Kind::Parameter(parameters.len() - 1)
                }
                "synth.Trigger" => {
                    let name = text(setting("name"), "").map_err(here)?;
                    if name.is_empty() {
                        return Err(here("a trigger has a name".into()));
                    }
                    if triggers.iter().any(|t| t == name) {
                        return Err(here(format!("two triggers are called `{name}`")));
                    }
                    triggers.push(name.to_owned());
                    Kind::Trigger(triggers.len() - 1)
                }
                "synth.Output" => Kind::Output,
                other => return Err(here(format!("`{other}` is not built yet"))),
            };
            // Each input: its wire, else its value on the node, else the table's default.
            let mut inputs = Vec::with_capacity(entry.inputs.len());
            for (name, default) in entry.inputs {
                let source = match wires.get(&(i, *name)) {
                    Some(&(from, output)) => Source::Wire(first_output[from] + output),
                    None => Source::Const(number(node.pins.get(*name), *default).map_err(here)?),
                };
                inputs.push(source);
            }
            nodes.push(ProgramNode {
                kind,
                inputs,
                first_output: first_output[i],
            });
        }
        // A setting the table calls a choice must be one of its choices: the registry checked
        // that when the graph compiled, and a graph loaded without compiling is checked here.
        for (node, entry) in &entries {
            for setting in entry.settings {
                if let (SynthSettingKind::Choice(choices), Some(PropertyLiteral::Text(value))) =
                    (setting.what, node.settings.get(setting.name))
                    && !choices.contains(&value.as_str())
                {
                    return Err(format!(
                        "`{}`: `{}` is one of {}, not `{value}`",
                        entry.title,
                        setting.name,
                        choices.join(", ")
                    ));
                }
            }
        }
        Ok(Self {
            nodes,
            slots,
            parameters,
            triggers,
        })
    }

    /// Parses a `*.synth.ron` (at `path`, for its messages) and builds it.
    pub fn parse(
        text: &str,
        path: &std::path::Path,
        samples: &dyn Fn(&str) -> Option<Arc<SampleData>>,
    ) -> Result<Self, String> {
        let asset = GraphAsset::parse(text, path).map_err(|e| e.to_string())?;
        Self::from_graph(&asset, samples)
    }

    pub fn parameters(&self) -> &[ParameterDef] {
        &self.parameters
    }

    pub fn parameter(&self, name: &str) -> Option<usize> {
        self.parameters.iter().position(|p| p.name == name)
    }

    pub fn triggers(&self) -> &[String] {
        &self.triggers
    }

    pub fn trigger(&self, name: &str) -> Option<usize> {
        self.triggers.iter().position(|t| t == name)
    }

    /// How many nodes play (those that reach the output).
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// The sample files the graph's players name.
    pub fn samples_of(asset: &GraphAsset) -> Vec<String> {
        let mut out: Vec<String> = asset
            .event_graphs
            .iter()
            .flat_map(|g| &g.nodes)
            .filter_map(|n| match n.settings.get("sample") {
                Some(PropertyLiteral::Text(path)) if !path.is_empty() => Some(path.clone()),
                _ => None,
            })
            .collect();
        out.sort();
        out.dedup();
        out
    }
}

/// Something that happens to a voice: what gameplay does to a live synth, and what an offline
/// render is given at a frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Event {
    /// Parameter `index` to a value.
    Set(usize, f32),
    /// Trigger `index` fires.
    Trigger(usize),
    /// The voice fades out over these seconds and finishes.
    Stop(f32),
}

/// One playing synth: the program's state, its parameters and its output.
pub struct Voice {
    program: Arc<Program>,
    rate: f32,
    buffers: Vec<f32>,
    states: Vec<nodes::State>,
    /// Each parameter's value now and the value it eases to.
    params: Vec<(f32, f32)>,
    fired: Vec<bool>,
    block: [[f32; 2]; BLOCK],
    /// How much of `block` has been handed out.
    used: usize,
    tempo: Option<Arc<dyn TempoSource>>,
    /// Gain while fading out, and how much it drops a sample.
    fade: Option<(f32, f32)>,
    finished: bool,
    /// Samples played.
    played: u64,
}

impl std::fmt::Debug for Voice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Voice")
            .field("rate", &self.rate)
            .field("played", &self.played)
            .finish_non_exhaustive()
    }
}

impl Voice {
    /// A voice of `program` at `rate` samples a second; `seed` decides its noise and grains.
    pub fn new(program: Arc<Program>, rate: u32, seed: u64) -> Self {
        let rate = rate.max(1);
        let states = program
            .nodes
            .iter()
            .enumerate()
            .map(|(i, node)| nodes::State::new(&node.kind, rate, seed, i as u64))
            .collect();
        let params = program
            .parameters
            .iter()
            .map(|p| (p.default, p.default))
            .collect();
        Self {
            buffers: vec![0.0; program.slots * BLOCK],
            fired: vec![false; program.triggers.len()],
            states,
            params,
            program,
            rate: rate as f32,
            block: [[0.0; 2]; BLOCK],
            used: BLOCK,
            tempo: None,
            fade: None,
            finished: false,
            played: 0,
        }
    }

    /// What `Clock` nodes that follow the music read their beat from.
    pub fn set_tempo_source(&mut self, tempo: Option<Arc<dyn TempoSource>>) {
        self.tempo = tempo;
    }

    pub fn program(&self) -> &Arc<Program> {
        &self.program
    }

    /// Applies an event from the next block on.
    pub fn apply(&mut self, event: Event) {
        match event {
            Event::Set(index, value) => {
                if let Some(param) = self.params.get_mut(index) {
                    param.1 = value;
                    if self.program.parameters[index].smoothing <= 0.0 {
                        param.0 = value;
                    }
                }
            }
            Event::Trigger(index) => {
                if let Some(fired) = self.fired.get_mut(index) {
                    *fired = true;
                }
            }
            Event::Stop(seconds) => {
                let samples = (seconds.max(0.0) * self.rate).max(1.0);
                self.fade = Some((self.fade.map_or(1.0, |(g, _)| g), 1.0 / samples));
            }
        }
    }

    /// A parameter by name; `false` for one the graph does not have.
    pub fn set(&mut self, name: &str, value: f32) -> bool {
        match self.program.parameter(name) {
            Some(index) => {
                self.apply(Event::Set(index, value));
                true
            }
            None => false,
        }
    }

    /// Fires a trigger by name; `false` for one the graph does not have.
    pub fn trigger(&mut self, name: &str) -> bool {
        match self.program.trigger(name) {
            Some(index) => {
                self.apply(Event::Trigger(index));
                true
            }
            None => false,
        }
    }

    /// A parameter's current value.
    pub fn parameter(&self, name: &str) -> Option<f32> {
        self.program.parameter(name).map(|i| self.params[i].1)
    }

    /// Whether it has faded out after a stop.
    pub fn finished(&self) -> bool {
        self.finished
    }

    /// Samples played so far.
    pub fn played(&self) -> u64 {
        self.played
    }

    /// Fills `out` with stereo samples.
    pub fn render(&mut self, out: &mut [[f32; 2]]) {
        let mut written = 0;
        while written < out.len() {
            if self.used == BLOCK {
                self.process_block();
                self.used = 0;
            }
            let take = (BLOCK - self.used).min(out.len() - written);
            out[written..written + take].copy_from_slice(&self.block[self.used..self.used + take]);
            self.used += take;
            written += take;
        }
    }

    fn process_block(&mut self) {
        if self.finished {
            self.block = [[0.0; 2]; BLOCK];
            return;
        }
        let tempo = self
            .tempo
            .as_ref()
            .and_then(|t| t.now(self.played, self.rate as u32));
        let mut inputs: Vec<[f32; BLOCK]> = Vec::new();
        for (index, node) in self.program.nodes.iter().enumerate() {
            inputs.clear();
            for source in &node.inputs {
                inputs.push(match *source {
                    Source::Const(value) => [value; BLOCK],
                    Source::Wire(slot) => {
                        let mut block = [0.0; BLOCK];
                        block.copy_from_slice(&self.buffers[slot * BLOCK..(slot + 1) * BLOCK]);
                        block
                    }
                });
            }
            let context = nodes::Context {
                rate: self.rate,
                params: &mut self.params,
                parameter_defs: &self.program.parameters,
                fired: &mut self.fired,
                tempo,
            };
            if let Kind::Output = node.kind {
                let [input, pan, gain] = [&inputs[0], &inputs[1], &inputs[2]];
                for (i, frame) in self.block.iter_mut().enumerate() {
                    let [l, r] = ackee_audio::spatial::stereo_gains(gain[i], pan[i]);
                    *frame = [input[i] * l, input[i] * r];
                }
                continue;
            }
            let outputs = &mut self.buffers[node.first_output * BLOCK..];
            self.states[index].process(&node.kind, &inputs, outputs, context);
        }
        // Triggers last one block.
        self.fired.iter_mut().for_each(|f| *f = false);
        if let Some((mut gain, step)) = self.fade {
            for frame in &mut self.block {
                gain = (gain - step).max(0.0);
                frame[0] *= gain;
                frame[1] *= gain;
            }
            self.fade = Some((gain, step));
            if gain <= 0.0 {
                self.finished = true;
            }
        }
        self.played += BLOCK as u64;
    }
}

/// Renders `frames` stereo samples of `program` offline, applying each `(frame, event)` at the
/// start of the block that frame falls in. The same arguments give the same bytes. A clock that
/// follows the music runs at its own tempo here, as it does live with no music playing; see
/// [`render_with_tempo`].
pub fn render(
    program: &Arc<Program>,
    rate: u32,
    seed: u64,
    frames: usize,
    events: &[(usize, Event)],
) -> Vec<[f32; 2]> {
    render_with_tempo(program, rate, seed, frames, events, None)
}

/// [`render`], with clocks that follow the music reading their tempo and beat from `tempo`.
pub fn render_with_tempo(
    program: &Arc<Program>,
    rate: u32,
    seed: u64,
    frames: usize,
    events: &[(usize, Event)],
    tempo: Option<Arc<dyn TempoSource>>,
) -> Vec<[f32; 2]> {
    let mut voice = Voice::new(program.clone(), rate, seed);
    voice.set_tempo_source(tempo);
    let mut events: Vec<(usize, Event)> = events.to_vec();
    events.sort_by_key(|(frame, _)| *frame);
    let mut next = 0;
    let mut out = vec![[0.0; 2]; frames];
    let mut at = 0;
    while at < frames {
        let block_end = (at / BLOCK + 1) * BLOCK;
        while next < events.len() && events[next].0 < block_end {
            voice.apply(events[next].1);
            next += 1;
        }
        let end = block_end.min(frames);
        voice.render(&mut out[at..end]);
        at = end;
    }
    out
}

/// A hash of rendered samples, to the bit.
pub fn hash(samples: &[[f32; 2]]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for frame in samples {
        for value in frame {
            hash = (hash ^ u64::from(value.to_bits())).wrapping_mul(0x0100_0000_01b3);
        }
    }
    hash
}

/// What a synth asset needs to build, loaded once and shared: by path.
pub type ProgramCache = BTreeMap<String, Arc<Program>>;

#[cfg(test)]
mod tests;
