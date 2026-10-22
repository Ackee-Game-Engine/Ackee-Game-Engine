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

/// A one-node graph: `key` with constant `pins` and `settings`, its `output` to the Output.
fn single(
    key: &str,
    pins: &[(&str, f32)],
    settings: &[(&str, PropertyLiteral)],
    output: &str,
) -> Builder {
    let mut b = Builder::default();
    let node = b.node(key, pins, settings);
    let out = b.node("Output", &[], &[]);
    b.wire(node, output, out, "In");
    b
}

/// The left channel of `seconds` of a graph.
fn left(b: &Builder, seed: u64, seconds: f32) -> Vec<f32> {
    render(
        &b.build(),
        RATE,
        seed,
        (RATE as f32 * seconds) as usize,
        &[],
    )
    .into_iter()
    .map(|f| f[0])
    .collect()
}

/// A sine's level from its RMS over the last half of `samples`, in decibels of its peak.
fn level_db(samples: &[f32]) -> f32 {
    let tail = &samples[samples.len() / 2..];
    let rms = (tail.iter().map(|x| x * x).sum::<f32>() / tail.len() as f32).sqrt();
    20.0 * (rms * std::f32::consts::SQRT_2).log10()
}

fn upward_crossings(samples: &[f32]) -> usize {
    samples
        .windows(2)
        .filter(|w| w[0] < 0.0 && w[1] >= 0.0)
        .count()
}

#[test]
fn a_wavetable_plays_its_table_at_its_frequency_between_its_points() {
    let table = PropertyLiteral::Vector(vec![0.0, 1.0, 0.0, -1.0]);
    let b = single(
        "Wavetable",
        &[("Frequency", 1_000.0), ("Amplitude", 0.5)],
        &[("table", table)],
        "Out",
    );
    let out = left(&b, 1, 1.0);
    // A period is 48 samples: the table's four points 12 apart, a straight line between.
    assert_eq!(out[0], 0.0);
    assert!(
        (out[6] - 0.25).abs() < 1e-4,
        "half way to the peak: {}",
        out[6]
    );
    assert!((out[12] - 0.5).abs() < 1e-4, "the peak: {}", out[12]);
    assert!((out[36] + 0.5).abs() < 1e-4, "the trough: {}", out[36]);
    let crossings = upward_crossings(&out);
    assert!((999..=1001).contains(&crossings), "{crossings}");
}

#[test]
fn white_noise_is_flat_seeded_and_scaled() {
    let b = single(
        "Noise",
        &[("Amplitude", 0.5)],
        &[("color", text("White"))],
        "Out",
    );
    let a = left(&b, 11, 1.0);
    assert!(
        a.iter().all(|x| (-0.5..0.5).contains(x)),
        "within its amplitude"
    );
    let mean = a.iter().sum::<f32>() / a.len() as f32;
    let rms = (a.iter().map(|x| x * x).sum::<f32>() / a.len() as f32).sqrt();
    assert!(mean.abs() < 0.01, "{mean}");
    // Uniform on [-0.5, 0.5): an RMS of 0.5 / sqrt(3).
    assert!((rms - 0.5 / 3f32.sqrt()).abs() < 0.005, "{rms}");
    // Each sample unlike the last: no more alike one to the next than chance.
    let lag: f32 = a.windows(2).map(|w| w[0] * w[1]).sum::<f32>() / a.len() as f32;
    assert!(lag.abs() < 0.002, "white: {lag}");
    assert_eq!(a, left(&b, 11, 1.0), "the same seed, the same noise");
    assert_ne!(a, left(&b, 12, 1.0));
}

#[test]
fn an_lfo_swings_about_its_offset_by_its_depth_at_its_rate() {
    let b = single(
        "Lfo",
        &[("Rate", 2.0), ("Depth", 0.5), ("Offset", 1.0)],
        &[],
        "Out",
    );
    let out = left(&b, 1, 1.0);
    // A sine starting at its middle: the top a quarter of a cycle (an eighth of a second) in.
    assert_eq!(out[0], 1.0);
    assert!((out[6_000] - 1.5).abs() < 1e-4, "{}", out[6_000]);
    assert!((out[18_000] - 0.5).abs() < 1e-4, "{}", out[18_000]);
    let max = out.iter().copied().fold(f32::MIN, f32::max);
    let min = out.iter().copied().fold(f32::MAX, f32::min);
    assert!(max <= 1.5 && min >= 0.5, "{min}..{max}");
    // A square LFO is at one of its two levels.
    let b = single(
        "Lfo",
        &[("Rate", 2.0), ("Depth", 0.5), ("Offset", 1.0)],
        &[("wave", text("Square"))],
        "Out",
    );
    assert!(left(&b, 1, 0.5).iter().all(|x| *x == 1.5 || *x == 0.5));
}

/// A tone at `freq` through `key` (whose input is `In`) with its other pins at `pins`.
fn tone_through(freq: f32, key: &str, pins: &[(&str, f32)], seconds: f32) -> Vec<f32> {
    let mut b = Builder::default();
    let tone = b.node(
        "Oscillator",
        &[("Frequency", freq), ("Amplitude", 0.5)],
        &[],
    );
    let node = b.node(key, pins, &[]);
    b.wire(tone, "Out", node, "In");
    let out = b.node("Output", &[], &[]);
    b.wire(node, "Out", out, "In");
    left(&b, 1, seconds)
}

#[test]
fn the_eq_raises_its_band_and_leaves_the_rest() {
    let eq = [("Frequency", 1_000.0), ("Gain", 6.0), ("Q", 1.0)];
    let at = level_db(&tone_through(1_000.0, "Eq", &eq, 0.5));
    let dry = 20.0 * 0.5f32.log10();
    assert!((at - (dry + 6.0)).abs() < 0.1, "{at} against {dry}");
    let away = level_db(&tone_through(100.0, "Eq", &eq, 0.5));
    assert!((away - dry).abs() < 0.2, "a decade below: {away}");
    let cut = level_db(&tone_through(
        1_000.0,
        "Eq",
        &[("Frequency", 1_000.0), ("Gain", -12.0), ("Q", 1.0)],
        0.5,
    ));
    assert!((cut - (dry - 12.0)).abs() < 0.1, "{cut}");
}

#[test]
fn a_reverb_rings_on_after_a_hit_and_dies_away() {
    let reverb = |mix: f32| {
        let mut b = Builder::default();
        let hit = b.node("Trigger", &[], &[("name", text("hit"))]);
        let room = b.node(
            "Reverb",
            &[("Mix", mix), ("Decay", 1.0), ("Damping", 0.3)],
            &[],
        );
        b.wire(hit, "Out", room, "In");
        let out = b.node("Output", &[], &[]);
        b.wire(room, "Out", out, "In");
        let program = b.build();
        render(
            &program,
            RATE,
            1,
            RATE as usize * 2,
            &[(0, Event::Trigger(0))],
        )
        .into_iter()
        .map(|f| f[0])
        .collect::<Vec<f32>>()
    };
    let energy = |s: &[f32], from: f32, to: f32| -> f32 {
        s[(from * RATE as f32) as usize..(to * RATE as f32) as usize]
            .iter()
            .map(|x| x * x)
            .sum()
    };
    let wet = reverb(1.0);
    let early = energy(&wet, 0.05, 0.25);
    let late = energy(&wet, 0.65, 0.85);
    assert!(early > 0.0, "a tail after the hit");
    assert!(late < early / 100.0, "a 1 s decay: {early} then {late}");
    assert!(late > 0.0, "still ringing six tenths later");
    assert!(energy(&wet, 1.9, 2.0) < early / 1_000.0);
    // With no mix it is the dry hit and nothing after it.
    let dry = reverb(0.0);
    assert_eq!(dry[0], 1.0);
    assert!(dry[1..].iter().all(|x| *x == 0.0));
}

#[test]
fn a_compressor_holds_a_loud_signal_to_its_ratio() {
    let squash = |ratio: f32| {
        let b = single(
            "Compressor",
            &[("In", 1.0), ("Threshold", -20.0), ("Ratio", ratio)],
            &[],
            "Out",
        );
        *left(&b, 1, 0.5).last().unwrap()
    };
    // 0 dBFS in, 20 dB over a -20 dB threshold at 4:1: 5 dB over it out, -15 dBFS.
    let out = squash(4.0);
    assert!((20.0 * out.log10() + 15.0).abs() < 0.01, "{out}");
    assert_eq!(squash(1.0), 1.0, "1:1 leaves it");
}

#[test]
fn semitones_are_a_ratio_of_frequencies() {
    let ratio = |n: f32| {
        *left(&single("Semitones", &[("In", n)], &[], "Out"), 1, 0.01)
            .last()
            .unwrap()
    };
    assert_eq!(ratio(12.0), 2.0, "an octave up, exactly");
    assert_eq!(ratio(-12.0), 0.5);
    assert_eq!(ratio(0.0), 1.0);
    assert!(
        (ratio(7.0) - 1.498_307).abs() < 1e-6,
        "a fifth: {}",
        ratio(7.0)
    );
}

#[test]
fn smooth_follows_its_input_over_its_time() {
    let b = single("Smooth", &[("In", 1.0), ("Time", 0.01)], &[], "Out");
    let out = left(&b, 1, 0.2);
    let k = 1.0 / (0.01 * RATE as f32 + 1.0);
    assert_eq!(out[0], k, "a step of its share at once");
    assert!(out.windows(2).all(|w| w[1] >= w[0]), "rising");
    // Ten time constants in, all but a few hundred-thousandths of the way.
    assert!(
        out[RATE as usize / 10] > 0.9999,
        "{}",
        out[RATE as usize / 10]
    );
}

/// The granular player on its own: grains of the sample, windowed, at the density and rate
/// asked for, and silence between them.
#[test]
fn grains_play_the_sample_in_windowed_pieces() {
    let tone: Vec<f32> = (0..RATE).map(|i| sine(i as f32 / 48.0)).collect();
    let data = Arc::new(SampleData {
        rate: RATE,
        frames: tone,
    });
    let grains = |rate: f32| {
        let mut b = Builder::default();
        let player = b.node(
            "Granular",
            &[
                ("Position", 0.25),
                ("GrainSize", 0.05),
                ("Density", 10.0),
                ("Spread", 0.0),
                ("Rate", rate),
                ("Amplitude", 1.0),
            ],
            &[("sample", text("tone.wav"))],
        );
        let out = b.node("Output", &[], &[]);
        b.wire(player, "Out", out, "In");
        let samples = |path: &str| (path == "tone.wav").then(|| data.clone());
        let program = Arc::new(Program::from_graph(&b.asset(), &samples).unwrap());
        render(&program, RATE, 1, RATE as usize, &[])
            .into_iter()
            .map(|f| f[0])
            .collect::<Vec<f32>>()
    };
    let at = |seconds: f32| (seconds * RATE as f32) as usize;
    let played = grains(1.0);
    // Ten grains a second, each a twentieth: sound for half of every tenth, then nothing.
    for grain in 0..10 {
        let start = grain as f32 / 10.0;
        let sounding = &played[at(start + 0.01)..at(start + 0.04)];
        assert!(
            sounding.iter().any(|x| x.abs() > 0.5),
            "grain {grain} sounds"
        );
        let between = &played[at(start + 0.055)..at(start + 0.095)];
        assert!(between.iter().all(|x| *x == 0.0), "and is gone {grain}");
    }
    // The Hann window: each grain starts and ends at nothing.
    assert!(played[1].abs() < 1e-3);
    let peak = played.iter().map(|x| x.abs()).fold(0.0, f32::max);
    assert!(
        peak <= 1.0,
        "one grain at a time, never louder than the sample"
    );
    // A kilohertz tone half the time: about five hundred cycles a second, and twice the
    // playback rate is twice the pitch.
    let once = upward_crossings(&played);
    assert!((480..=520).contains(&once), "{once}");
    let twice = upward_crossings(&grains(2.0));
    assert!((960..=1040).contains(&twice), "{twice}");
    assert_eq!(played, grains(1.0), "the same bytes again");
}

/// The clock locked to the music: given a tempo source it ticks on the music's beats at the
/// music's tempo, not its own; with none it runs at its own.
#[test]
fn a_music_locked_clock_ticks_on_the_musics_beats() {
    let mut b = Builder::default();
    let clock = b.node(
        "Clock",
        &[("Bpm", 60.0)],
        &[("music", PropertyLiteral::Bool(true))],
    );
    let out = b.node("Output", &[], &[]);
    b.wire(clock, "Trigger", out, "In");
    let program = b.build();
    let ticks = |tempo: Option<Arc<dyn TempoSource>>| -> Vec<usize> {
        render_with_tempo(&program, RATE, 1, 2 * RATE as usize, &[], tempo)
            .iter()
            .enumerate()
            .filter(|(_, f)| f[0] == 1.0)
            .map(|(i, _)| i)
            .collect()
    };
    // Each tick on the sample its beat falls on, or the one after: a beat is counted up a
    // sample at a time from where the block started, so it can land a hair short of a whole
    // number.
    let on = |ticks: &[usize], beats: &[usize]| {
        ticks.len() == beats.len() && ticks.iter().zip(beats).all(|(t, b)| t - b <= 1)
    };
    // Its own 60 bpm: on the first sample and a second later.
    let own = ticks(None);
    assert!(on(&own, &[0, 48_000]), "{own:?}");
    // The music at 240 bpm: a beat every quarter of a second, eight in two seconds.
    let music: Arc<dyn TempoSource> = Arc::new(FixedTempo::new(240.0));
    let locked = ticks(Some(music));
    let beats: Vec<usize> = (0..8).map(|n| n * 12_000).collect();
    assert!(on(&locked, &beats), "{locked:?}");
    // Joining music half way through a beat: the next tick is on the next beat of the music.
    let late: Arc<dyn TempoSource> = Arc::new(FixedTempo {
        bpm: 240.0,
        start: 3.5,
    });
    let joined = ticks(Some(late));
    assert!(joined[1] - 6_000 <= 1, "{joined:?}");
    // A source that keeps no time is asked where the music is at each block's first sample.
    let fixed = FixedTempo::new(120.0);
    assert_eq!(fixed.now(0, RATE), Some((120.0, 0.0)));
    assert_eq!(fixed.now(u64::from(RATE), RATE), Some((120.0, 2.0)));
}

/// The buggy's engine as it ships: `samples/terrain_assets/engine.synth.ron`.
fn shipped_engine() -> Arc<Program> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../samples/terrain_assets/engine.synth.ron");
    let text = std::fs::read_to_string(&path).unwrap();
    Arc::new(Program::parse(&text, &path, &|_| None).unwrap_or_else(|e| panic!("{e}")))
}

/// A drive of the shipped engine: revving from idle with the throttle open, a backfire, and
/// off the throttle again.
fn shipped_drive(program: &Program) -> Vec<(usize, Event)> {
    let rpm = program.parameter("rpm").unwrap();
    let throttle = program.parameter("throttle").unwrap();
    let backfire = program.trigger("backfire").unwrap();
    vec![
        (0, Event::Set(rpm, 900.0)),
        (4_800, Event::Set(throttle, 1.0)),
        (9_600, Event::Set(rpm, 4_500.0)),
        (24_000, Event::Set(rpm, 6_500.0)),
        (30_000, Event::Trigger(backfire)),
        (36_000, Event::Set(throttle, 0.0)),
        (40_000, Event::Set(rpm, 2_000.0)),
    ]
}

/// The same bytes on every platform: the shipped engine's drive, hashed and pinned. Every
/// transcendental function a node reaches is `libm`'s and the sine is the crate's own, so this
/// is the hash Windows, Linux and macOS all compute; a change to a node's arithmetic changes
/// it on purpose, and the pin moves with it.
#[test]
fn the_shipped_engine_renders_the_same_bytes_everywhere() {
    let program = shipped_engine();
    assert_eq!(program.node_count(), 17, "the graph as it ships");
    let samples = render(&program, RATE, 7, RATE as usize, &shipped_drive(&program));
    assert_eq!(
        hash(&samples),
        PINNED_ENGINE_HASH,
        "{:#018x}",
        hash(&samples)
    );
}

/// What [`the_shipped_engine_renders_the_same_bytes_everywhere`] pins.
const PINNED_ENGINE_HASH: u64 = 0xcd62_5f61_28c5_42d5;

/// The budget a voice is held to: the shipped engine (17 nodes) rendering a second of a drive
/// in 64-sample blocks, best of five so a busy machine does not fail it. Measured on the
/// reference machine (`docs/perf.md`): about 2.4 ms a second of audio in a release build, 3.2 us
/// a block, and 3.0 ms in the test profile (the engine's crates at opt-level 1). The bounds are
/// four times the release figure and some fifteen times the test profile's, for slower machines.
#[test]
fn the_shipped_engine_stays_in_its_budget() {
    let program = shipped_engine();
    let drive = shipped_drive(&program);
    let mut best = std::time::Duration::MAX;
    for _ in 0..5 {
        let started = std::time::Instant::now();
        let samples = render(&program, RATE, 1, RATE as usize, &drive);
        best = best.min(started.elapsed());
        assert_eq!(samples.len(), RATE as usize);
    }
    let blocks = f64::from(RATE) / BLOCK as f64;
    eprintln!(
        "a second of the shipped engine: {:.3} ms, {:.2} us a {BLOCK}-sample block",
        best.as_secs_f64() * 1e3,
        best.as_secs_f64() * 1e6 / blocks
    );
    let budget = if cfg!(debug_assertions) {
        std::time::Duration::from_millis(50)
    } else {
        std::time::Duration::from_millis(10)
    };
    assert!(best < budget, "{best:?} for a second of the engine");
}
