use std::sync::Arc;

use ackee_graph::{
    EventGraph, GRAPH_VERSION, GraphAsset, GraphKind, Link, Node, NodeId, PinRef, PropertyLiteral,
};

use super::*;

const RATE: u32 = 48_000;

/// A synth graph, node by node.
#[derive(Default)]
pub(crate) struct Builder {
    nodes: Vec<Node>,
    links: Vec<Link>,
}

impl Builder {
    pub fn node(
        &mut self,
        key: &str,
        pins: &[(&str, f32)],
        settings: &[(&str, PropertyLiteral)],
    ) -> NodeId {
        let id = NodeId(self.nodes.len() as u32 + 1);
        let mut node = Node::new(id, format!("synth.{key}"), [0.0, 0.0]);
        for (name, value) in pins {
            node.pins.insert(
                (*name).to_owned(),
                PropertyLiteral::Number(f64::from(*value)),
            );
        }
        for (name, value) in settings {
            node.settings.insert((*name).to_owned(), value.clone());
        }
        self.nodes.push(node);
        id
    }

    pub fn wire(&mut self, from: NodeId, output: &str, to: NodeId, input: &str) {
        self.links
            .push(Link::new(PinRef::new(from, output), PinRef::new(to, input)));
    }

    pub fn asset(&self) -> GraphAsset {
        GraphAsset {
            version: GRAPH_VERSION,
            kind: GraphKind::Synth,
            event_graphs: vec![EventGraph {
                name: "Synth".into(),
                nodes: self.nodes.clone(),
                links: self.links.clone(),
                comments: Vec::new(),
            }],
            ..Default::default()
        }
    }

    pub fn build(&self) -> Arc<Program> {
        Arc::new(Program::from_graph(&self.asset(), &|_| None).unwrap_or_else(|e| panic!("{e}")))
    }
}

fn text(s: &str) -> PropertyLiteral {
    PropertyLiteral::Text(s.into())
}

/// An engine: a saw at a frequency from `rpm`, through a low-pass that opens with it, with a
/// little pink noise for the rasp.
pub(crate) fn engine() -> Builder {
    let mut b = Builder::default();
    let rpm = b.node(
        "Parameter",
        &[],
        &[
            ("name", text("rpm")),
            ("default", PropertyLiteral::Number(900.0)),
            ("smoothing", PropertyLiteral::Number(0.05)),
        ],
    );
    // Four strokes: a firing every other turn of each of four cylinders: rpm / 30.
    let hz = b.node(
        "MapRange",
        &[
            ("InLow", 0.0),
            ("InHigh", 9000.0),
            ("OutLow", 0.0),
            ("OutHigh", 300.0),
        ],
        &[],
    );
    b.wire(rpm, "Out", hz, "In");
    let saw = b.node(
        "Oscillator",
        &[("Amplitude", 0.5)],
        &[("wave", text("Saw"))],
    );
    b.wire(hz, "Out", saw, "Frequency");
    let rasp = b.node("Noise", &[("Amplitude", 0.08)], &[("color", text("Pink"))]);
    let mix = b.node("Add", &[], &[]);
    b.wire(saw, "Out", mix, "A");
    b.wire(rasp, "Out", mix, "B");
    let cutoff = b.node(
        "MapRange",
        &[
            ("InLow", 900.0),
            ("InHigh", 6500.0),
            ("OutLow", 400.0),
            ("OutHigh", 4000.0),
        ],
        &[],
    );
    b.wire(rpm, "Out", cutoff, "In");
    let filter = b.node("Filter", &[], &[("mode", text("LowPass"))]);
    b.wire(mix, "Out", filter, "In");
    b.wire(cutoff, "Out", filter, "Cutoff");
    let out = b.node("Output", &[("Gain", 0.8)], &[]);
    b.wire(filter, "Out", out, "In");
    b
}

#[test]
fn the_sine_is_close_to_the_platforms_and_the_same_everywhere() {
    for i in 0..10_000 {
        let phase = i as f32 / 997.0 - 3.0;
        let ours = sine(phase);
        let theirs = (phase * std::f32::consts::TAU).sin();
        assert!((ours - theirs).abs() < 5e-6, "{phase}: {ours} vs {theirs}");
    }
    assert_eq!(sine(0.25), 1.0);
    assert_eq!(sine(0.0), 0.0);
}

#[test]
fn an_oscillator_plays_its_frequency() {
    let mut b = Builder::default();
    let osc = b.node("Oscillator", &[("Frequency", 440.0)], &[]);
    let out = b.node("Output", &[], &[]);
    b.wire(osc, "Out", out, "In");
    let program = b.build();
    let samples = render(&program, RATE, 1, RATE as usize, &[]);
    let crossings = samples
        .windows(2)
        .filter(|w| w[0][0] < 0.0 && w[1][0] >= 0.0)
        .count();
    assert!((439..=441).contains(&crossings), "{crossings}");
    let peak = samples.iter().map(|f| f[0].abs()).fold(0.0, f32::max);
    assert!((peak - 1.0).abs() < 1e-3, "{peak}");
}

#[test]
fn a_render_is_the_same_bytes_whatever_the_buffers() {
    let program = engine().build();
    let rpm = program.parameter("rpm").unwrap();
    let events = [
        (4_800, Event::Set(rpm, 3000.0)),
        (24_000, Event::Set(rpm, 6000.0)),
    ];
    let a = render(&program, RATE, 7, RATE as usize, &events);
    let b = render(&program, RATE, 7, RATE as usize, &events);
    assert_eq!(hash(&a), hash(&b));
    // Another seed changes the noise, so the bytes.
    assert_ne!(
        hash(&render(&program, RATE, 8, RATE as usize, &events)),
        hash(&a)
    );
    // A live voice pulled in buffers of any size gives the same bytes, its events applied
    // before the same blocks.
    for size in [1usize, 37, 64, 500, 4096] {
        let mut voice = Voice::new(program.clone(), RATE, 7);
        let mut out = vec![[0.0f32; 2]; RATE as usize];
        let mut at = 0;
        let mut next = 0;
        while at < out.len() {
            while next < events.len() && events[next].0 <= at {
                voice.apply(events[next].1);
                next += 1;
            }
            // Never across an event's block, so it lands where the render put it.
            let limit = events
                .get(next)
                .map_or(out.len(), |(frame, _)| frame / BLOCK * BLOCK);
            let end = (at + size).min(out.len()).min(limit.max(at + 1));
            voice.render(&mut out[at..end]);
            at = end;
        }
        assert_eq!(hash(&out), hash(&a), "buffers of {size}");
    }
}

#[test]
fn the_revs_raise_the_pitch() {
    let program = engine().build();
    let rpm = program.parameter("rpm").unwrap();
    let pitch = |value: f32| {
        let samples = render(
            &program,
            RATE,
            3,
            RATE as usize,
            &[(0, Event::Set(rpm, value))],
        );
        // Upward crossings of the saw's fundamental over the last half second.
        samples[RATE as usize / 2..]
            .windows(2)
            .filter(|w| w[0][0] < -0.05 && w[1][0] >= -0.05)
            .count()
    };
    let (idle, high) = (pitch(900.0), pitch(6000.0));
    assert!(high > idle * 4, "idle {idle}, high {high}");
}

#[test]
fn triggers_envelopes_and_sequencers() {
    let mut b = Builder::default();
    let clock = b.node("Clock", &[("Bpm", 240.0)], &[]);
    let steps = b.node(
        "Sequencer",
        &[],
        &[("steps", PropertyLiteral::Vector(vec![1.0, 0.0, 1.0, 1.0]))],
    );
    b.wire(clock, "Trigger", steps, "Clock");
    let env = b.node("Adsr", &[("Attack", 0.005), ("Release", 0.02)], &[]);
    b.wire(steps, "Gate", env, "Gate");
    let tone = b.node("Oscillator", &[("Frequency", 220.0)], &[]);
    let vca = b.node("Multiply", &[], &[]);
    b.wire(tone, "Out", vca, "A");
    b.wire(env, "Out", vca, "B");
    let hit = b.node("Trigger", &[], &[("name", text("hit"))]);
    let curve = b.node(
        "Curve",
        &[],
        &[(
            "points",
            PropertyLiteral::List(vec![
                PropertyLiteral::Vector(vec![0.0, 1.0]),
                PropertyLiteral::Vector(vec![0.1, 0.0]),
            ]),
        )],
    );
    b.wire(hit, "Out", curve, "Trigger");
    let mix = b.node("Mixer", &[], &[]);
    b.wire(vca, "Out", mix, "In1");
    b.wire(curve, "Out", mix, "In2");
    let out = b.node("Output", &[], &[]);
    b.wire(mix, "Out", out, "In");
    let program = b.build();
    assert_eq!(program.triggers(), ["hit"]);
    // Four beats a second for two seconds: steps 1 0 1 1 1 0 1 1, so six notes sound.
    let samples = render(&program, RATE, 1, 2 * RATE as usize, &[]);
    let loud: Vec<bool> = samples
        .chunks(RATE as usize / 4)
        // From a tenth into the beat, past the release of the note before, to two fifths.
        .map(|beat| {
            beat[beat.len() / 10..beat.len() * 2 / 5]
                .iter()
                .any(|f| f[0].abs() > 0.5)
        })
        .collect();
    assert_eq!(loud, [true, false, true, true, true, false, true, true]);
    // A trigger fired at a frame starts the curve in that frame's block.
    let hit = program.trigger("hit").unwrap();
    let with_hit = render(
        &program,
        RATE,
        1,
        RATE as usize,
        &[(RATE as usize / 8, Event::Trigger(hit))],
    );
    let without = render(&program, RATE, 1, RATE as usize, &[]);
    let block = RATE as usize / 8 / BLOCK * BLOCK;
    assert_eq!(with_hit[..block], without[..block]);
    assert!((with_hit[block][0] - without[block][0] - 1.0).abs() < 1e-3);
}

#[test]
fn samples_loop_and_grains_play() {
    let tone: Vec<f32> = (0..4_800).map(|i| sine(i as f32 / 48.0)).collect();
    let data = Arc::new(SampleData {
        rate: 48_000,
        frames: tone,
    });
    let mut b = Builder::default();
    let player = b.node(
        "Sampler",
        &[],
        &[
            ("sample", text("tone.wav")),
            ("loop_start", PropertyLiteral::Number(0.02)),
            ("loop_end", PropertyLiteral::Number(0.08)),
            ("autoplay", PropertyLiteral::Bool(true)),
        ],
    );
    let grains = b.node(
        "Granular",
        &[("Position", 0.5)],
        &[("sample", text("tone.wav"))],
    );
    let mix = b.node("Mixer", &[("Gain2", 0.0)], &[]);
    b.wire(player, "Out", mix, "In1");
    b.wire(grains, "Out", mix, "In2");
    let out = b.node("Output", &[], &[]);
    b.wire(mix, "Out", out, "In");
    let samples = |path: &str| (path == "tone.wav").then(|| data.clone());
    let program = Arc::new(Program::from_graph(&b.asset(), &samples).unwrap());
    // Looping, it is still playing a second later, though the file lasts a tenth.
    let played = render(&program, RATE, 1, RATE as usize, &[]);
    assert!(
        played[RATE as usize - 100..]
            .iter()
            .any(|f| f[0].abs() > 0.5)
    );
    assert_eq!(Program::samples_of(&b.asset()), ["tone.wav"]);
    // A file that cannot be loaded is an error that names it.
    let error = Program::from_graph(&b.asset(), &|_| None).unwrap_err();
    assert!(error.contains("tone.wav"), "{error}");
}

#[test]
fn a_delay_echoes() {
    let mut b = Builder::default();
    let hit = b.node("Trigger", &[], &[("name", text("hit"))]);
    let delay = b.node(
        "Delay",
        &[("Time", 0.1), ("Feedback", 0.0), ("Mix", 1.0)],
        &[],
    );
    b.wire(hit, "Out", delay, "In");
    let out = b.node("Output", &[], &[]);
    b.wire(delay, "Out", out, "In");
    let program = b.build();
    let samples = render(
        &program,
        RATE,
        1,
        RATE as usize / 2,
        &[(0, Event::Trigger(0))],
    );
    let loudest = samples
        .iter()
        .enumerate()
        .max_by(|a, b| a.1[0].total_cmp(&b.1[0]))
        .unwrap()
        .0;
    assert_eq!(loudest, 4_800, "a tenth of a second later");
}

#[test]
fn a_stop_fades_the_voice_out() {
    let program = engine().build();
    let samples = render(
        &program,
        RATE,
        1,
        RATE as usize,
        &[(RATE as usize / 2, Event::Stop(0.1))],
    );
    assert!(samples[RATE as usize / 4].iter().any(|v| v.abs() > 0.0));
    assert!(
        samples[RATE as usize * 2 / 3..]
            .iter()
            .all(|f| *f == [0.0, 0.0])
    );
}

#[test]
fn bad_graphs_are_refused_with_reasons() {
    let refused = |b: &Builder| Program::from_graph(&b.asset(), &|_| None).unwrap_err();
    // No output.
    let mut b = Builder::default();
    b.node("Oscillator", &[], &[]);
    assert!(refused(&b).contains("Output"));
    // A loop.
    let mut b = Builder::default();
    let x = b.node("Add", &[], &[]);
    let y = b.node("Add", &[], &[]);
    b.wire(x, "Out", y, "A");
    b.wire(y, "Out", x, "A");
    let out = b.node("Output", &[], &[]);
    b.wire(y, "Out", out, "In");
    assert!(refused(&b).contains("loops"));
    // A choice that is not one.
    let mut b = Builder::default();
    let osc = b.node("Oscillator", &[], &[("wave", text("Kazoo"))]);
    let out = b.node("Output", &[], &[]);
    b.wire(osc, "Out", out, "In");
    assert!(refused(&b).contains("Kazoo"));
    // Two parameters of one name.
    let mut b = Builder::default();
    let p = b.node("Parameter", &[], &[("name", text("rpm"))]);
    let q = b.node("Parameter", &[], &[("name", text("rpm"))]);
    let add = b.node("Add", &[], &[]);
    b.wire(p, "Out", add, "A");
    b.wire(q, "Out", add, "B");
    let out = b.node("Output", &[], &[]);
    b.wire(add, "Out", out, "In");
    assert!(refused(&b).contains("two parameters"));
}

/// The budget a voice is held to: an engine voice renders a second of audio in well under the
/// second it plays for. Measured as the best of three, so a busy machine does not fail it.
/// In release builds this is under a millisecond of the second (see the book); a debug build
/// is far slower, and the bound here is set for it.
#[test]
fn an_engine_voice_stays_in_its_budget() {
    let program = engine().build();
    let mut best = std::time::Duration::MAX;
    for _ in 0..3 {
        let started = std::time::Instant::now();
        let samples = render(&program, RATE, 1, RATE as usize, &[]);
        best = best.min(started.elapsed());
        assert_eq!(samples.len(), RATE as usize);
    }
    let budget = if cfg!(debug_assertions) {
        std::time::Duration::from_millis(250)
    } else {
        std::time::Duration::from_millis(20)
    };
    assert!(best < budget, "{best:?} for a second of an engine");
}
