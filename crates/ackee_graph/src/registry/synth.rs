//! The nodes of synth graphs (Phase 64), as one table.
//!
//! A synth graph (`*.synth.ron`, [`GraphKind::Synth`](crate::GraphKind)) is dataflow: every
//! pin is a signal, a stream of `f32` samples, and a wire carries one from an output to an
//! input. An input with no wire holds its value, set on the node. The graph is never compiled
//! to bytecode: `ackee_synth` reads the nodes and wires and builds a program that runs on the
//! audio thread. This table is what both sides agree on — the pins each node has and what an
//! unwired input defaults to — and what the editor shows.
//!
//! Settings are configuration the panel edits rather than signals: a waveform, a sample file,
//! a list of steps, a parameter's name.

use std::collections::BTreeMap;

use ackee_reflect::{PropertyValue, TypeDesc};
use ackee_scene::format::PropertyLiteral;

use super::{NodeDef, NodeKind, NodeOp, PinDef, PinDir, PinKind, ResolveError, invalid};

/// What a setting of a synth node holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SynthSettingKind {
    /// One of a fixed set of names (a waveform, a filter's mode).
    Choice(&'static [&'static str]),
    /// A path to an audio file, relative to the asset root.
    Sample,
    /// A number.
    Number,
    /// A list of numbers (a wavetable's cycle, a sequencer's steps).
    Numbers,
    /// A list of `(time, value)` points.
    Points,
    /// A name gameplay calls it by.
    Name,
    /// True or false.
    Flag,
}

/// A setting of a synth node, with its default.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SynthSetting {
    pub name: &'static str,
    pub what: SynthSettingKind,
}

/// A synth node: its pins and settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SynthNode {
    /// The registry key, `synth.<Name>`.
    pub key: &'static str,
    pub title: &'static str,
    pub category: &'static str,
    /// Inputs, with the value each holds unwired.
    pub inputs: &'static [(&'static str, f32)],
    pub outputs: &'static [&'static str],
    pub settings: &'static [SynthSetting],
    pub tooltip: &'static str,
}

/// The waveforms an oscillator and an LFO play.
pub const WAVES: &[&str] = &["Sine", "Saw", "Square", "Triangle"];
/// The colours of noise.
pub const NOISES: &[&str] = &["White", "Pink", "Brown"];
/// A filter's modes.
pub const FILTER_MODES: &[&str] = &["LowPass", "HighPass"];

const fn setting(name: &'static str, what: SynthSettingKind) -> SynthSetting {
    SynthSetting { name, what }
}

/// Every synth node this build knows, in catalog order.
pub fn synth_nodes() -> &'static [SynthNode] {
    use SynthSettingKind::*;
    const GENERATORS: &str = "Synth|Generators";
    const SHAPING: &str = "Synth|Envelopes and Modulation";
    const EFFECTS: &str = "Synth|Filters and Effects";
    const MIXING: &str = "Synth|Mixing and Maths";
    const TIME: &str = "Synth|Time";
    const GAMEPLAY: &str = "Synth|Gameplay";
    static NODES: &[SynthNode] = &[
        SynthNode {
            key: "synth.Oscillator",
            title: "Oscillator",
            category: GENERATORS,
            inputs: &[
                ("Frequency", 440.0),
                ("Amplitude", 1.0),
                ("PulseWidth", 0.5),
                ("Sync", 0.0),
            ],
            outputs: &["Out"],
            settings: &[setting("wave", Choice(WAVES))],
            tooltip: "A sine, saw, square or triangle wave; a rising Sync restarts its cycle",
        },
        SynthNode {
            key: "synth.Wavetable",
            title: "Wavetable",
            category: GENERATORS,
            inputs: &[("Frequency", 220.0), ("Amplitude", 1.0)],
            outputs: &["Out"],
            settings: &[setting("table", Numbers)],
            tooltip: "One cycle of a waveform, drawn as a list of values and played at a frequency",
        },
        SynthNode {
            key: "synth.Noise",
            title: "Noise",
            category: GENERATORS,
            inputs: &[("Amplitude", 1.0)],
            outputs: &["Out"],
            settings: &[setting("color", Choice(NOISES))],
            tooltip: "White, pink or brown noise, the same for the same seed",
        },
        SynthNode {
            key: "synth.Sampler",
            title: "Sample Player",
            category: GENERATORS,
            inputs: &[("Rate", 1.0), ("Trigger", 0.0), ("Amplitude", 1.0)],
            outputs: &["Out", "Playing"],
            settings: &[
                setting("sample", Sample),
                setting("loop_start", Number),
                setting("loop_end", Number),
                setting("autoplay", Flag),
            ],
            tooltip: "Plays an audio file from its start on each rising Trigger, looping between \
                      the loop points when loop_end is past loop_start",
        },
        SynthNode {
            key: "synth.Granular",
            title: "Granular Player",
            category: GENERATORS,
            inputs: &[
                ("Position", 0.0),
                ("GrainSize", 0.08),
                ("Density", 20.0),
                ("Spread", 0.05),
                ("Rate", 1.0),
                ("Amplitude", 1.0),
            ],
            outputs: &["Out"],
            settings: &[setting("sample", Sample)],
            tooltip: "Short windowed grains of an audio file, taken around Position (0 to 1)",
        },
        SynthNode {
            key: "synth.Adsr",
            title: "ADSR Envelope",
            category: SHAPING,
            inputs: &[
                ("Gate", 0.0),
                ("Attack", 0.01),
                ("Decay", 0.1),
                ("Sustain", 0.7),
                ("Release", 0.3),
            ],
            outputs: &["Out"],
            settings: &[],
            tooltip: "Rises while Gate is high, holds at Sustain and falls when it drops",
        },
        SynthNode {
            key: "synth.Curve",
            title: "Curve Envelope",
            category: SHAPING,
            inputs: &[("Trigger", 0.0)],
            outputs: &["Out"],
            settings: &[setting("points", Points)],
            tooltip: "Follows its (time, value) points from each rising Trigger",
        },
        SynthNode {
            key: "synth.Lfo",
            title: "LFO",
            category: SHAPING,
            inputs: &[("Rate", 1.0), ("Depth", 1.0), ("Offset", 0.0)],
            outputs: &["Out"],
            settings: &[setting("wave", Choice(WAVES))],
            tooltip: "A slow wave for modulation: Offset plus Depth times the wave",
        },
        SynthNode {
            key: "synth.Filter",
            title: "Filter",
            category: EFFECTS,
            inputs: &[("In", 0.0), ("Cutoff", 1000.0)],
            outputs: &["Out"],
            settings: &[setting("mode", Choice(FILTER_MODES))],
            tooltip: "Phase 40's low- or high-pass, its cutoff followable sample by sample",
        },
        SynthNode {
            key: "synth.Eq",
            title: "EQ Band",
            category: EFFECTS,
            inputs: &[
                ("In", 0.0),
                ("Frequency", 1000.0),
                ("Gain", 0.0),
                ("Q", 0.7),
            ],
            outputs: &["Out"],
            settings: &[],
            tooltip: "Phase 40's peaking band: Gain in decibels at Frequency",
        },
        SynthNode {
            key: "synth.Reverb",
            title: "Reverb",
            category: EFFECTS,
            inputs: &[("In", 0.0), ("Mix", 0.3), ("Decay", 1.2), ("Damping", 0.4)],
            outputs: &["Out"],
            settings: &[],
            tooltip: "Phase 40's reverb: Decay in seconds",
        },
        SynthNode {
            key: "synth.Compressor",
            title: "Compressor",
            category: EFFECTS,
            inputs: &[("In", 0.0), ("Threshold", -18.0), ("Ratio", 4.0)],
            outputs: &["Out"],
            settings: &[],
            tooltip: "Phase 40's compressor: Threshold in dBFS",
        },
        SynthNode {
            key: "synth.Delay",
            title: "Delay",
            category: EFFECTS,
            inputs: &[("In", 0.0), ("Time", 0.25), ("Feedback", 0.3), ("Mix", 0.5)],
            outputs: &["Out"],
            settings: &[setting("max_seconds", Number)],
            tooltip: "An echo Time seconds later, fed back into itself",
        },
        SynthNode {
            key: "synth.Mixer",
            title: "Mixer",
            category: MIXING,
            inputs: &[
                ("In1", 0.0),
                ("Gain1", 1.0),
                ("In2", 0.0),
                ("Gain2", 1.0),
                ("In3", 0.0),
                ("Gain3", 1.0),
                ("In4", 0.0),
                ("Gain4", 1.0),
            ],
            outputs: &["Out"],
            settings: &[],
            tooltip: "Four signals, each times its gain, added",
        },
        SynthNode {
            key: "synth.Add",
            title: "Add",
            category: MIXING,
            inputs: &[("A", 0.0), ("B", 0.0)],
            outputs: &["Out"],
            settings: &[],
            tooltip: "A plus B",
        },
        SynthNode {
            key: "synth.Multiply",
            title: "Multiply",
            category: MIXING,
            inputs: &[("A", 0.0), ("B", 1.0)],
            outputs: &["Out"],
            settings: &[],
            tooltip: "A times B: a gain, or ring modulation",
        },
        SynthNode {
            key: "synth.MapRange",
            title: "Map Range",
            category: MIXING,
            inputs: &[
                ("In", 0.0),
                ("InLow", 0.0),
                ("InHigh", 1.0),
                ("OutLow", 0.0),
                ("OutHigh", 1.0),
            ],
            outputs: &["Out"],
            settings: &[],
            tooltip: "In from one range to another, held inside it",
        },
        SynthNode {
            key: "synth.Semitones",
            title: "Semitones to Ratio",
            category: MIXING,
            inputs: &[("In", 0.0)],
            outputs: &["Out"],
            settings: &[],
            tooltip: "Two to the power In over twelve: a pitch shift as a frequency ratio",
        },
        SynthNode {
            key: "synth.Smooth",
            title: "Smooth",
            category: MIXING,
            inputs: &[("In", 0.0), ("Time", 0.05)],
            outputs: &["Out"],
            settings: &[],
            tooltip: "Follows In, taking about Time seconds to get most of the way",
        },
        SynthNode {
            key: "synth.Clock",
            title: "Clock",
            category: TIME,
            inputs: &[("Bpm", 120.0), ("Division", 1.0)],
            outputs: &["Trigger", "Beat"],
            settings: &[setting("music", Flag)],
            tooltip: "A trigger every beat divided by Division; with `music`, on the beat of the \
                      music playing, at its tempo",
        },
        SynthNode {
            key: "synth.Sequencer",
            title: "Step Sequencer",
            category: TIME,
            inputs: &[("Clock", 0.0), ("Reset", 0.0)],
            outputs: &["Value", "Gate"],
            settings: &[setting("steps", Numbers)],
            tooltip: "Moves to the next of its steps on each rising Clock; Gate is high for the \
                      first half of a step that is not zero",
        },
        SynthNode {
            key: "synth.Parameter",
            title: "Parameter",
            category: GAMEPLAY,
            inputs: &[],
            outputs: &["Out"],
            settings: &[
                setting("name", Name),
                setting("default", Number),
                setting("smoothing", Number),
            ],
            tooltip: "A value gameplay sets by name (`synth_set`), eased over `smoothing` seconds",
        },
        SynthNode {
            key: "synth.Trigger",
            title: "Trigger",
            category: GAMEPLAY,
            inputs: &[],
            outputs: &["Out"],
            settings: &[setting("name", Name)],
            tooltip: "One sample high each time gameplay fires it by name (`synth_trigger`)",
        },
        SynthNode {
            key: "synth.Output",
            title: "Output",
            category: GAMEPLAY,
            inputs: &[("In", 0.0), ("Pan", 0.0), ("Gain", 1.0)],
            outputs: &[],
            settings: &[],
            tooltip: "What the synth plays: In, panned from -1 (left) to 1 (right)",
        },
    ];
    NODES
}

/// A synth node by key.
pub fn synth_node(key: &str) -> Option<&'static SynthNode> {
    synth_nodes().iter().find(|n| n.key == key)
}

/// The definition of a synth node.
pub(super) fn node(
    rest: &str,
    settings: &BTreeMap<String, PropertyLiteral>,
) -> Result<NodeDef, ResolveError> {
    let key = format!("synth.{rest}");
    let entry = synth_node(&key).ok_or(ResolveError::Unknown)?;
    for name in settings.keys() {
        let Some(setting) = entry.settings.iter().find(|s| s.name == name) else {
            return Err(invalid(format!(
                "`{}` has no setting `{name}`",
                entry.title
            )));
        };
        if let (SynthSettingKind::Choice(choices), Some(PropertyLiteral::Text(value))) =
            (setting.what, settings.get(name))
            && !choices.contains(&value.as_str())
        {
            return Err(invalid(format!(
                "`{name}` is one of {}, not `{value}`",
                choices.join(", ")
            )));
        }
    }
    let signal = || PinKind::Value(TypeDesc::F32);
    let mut pins: Vec<PinDef> = entry
        .inputs
        .iter()
        .map(|(name, default)| {
            PinDef::new(name, PinDir::In, signal()).with_default(PropertyValue::F32(*default))
        })
        .collect();
    pins.extend(
        entry
            .outputs
            .iter()
            .map(|name| PinDef::new(name, PinDir::Out, signal())),
    );
    Ok(NodeDef {
        key,
        title: entry.title.to_owned(),
        category: entry.category.to_owned(),
        tooltip: Some(entry.tooltip.to_owned()),
        kind: NodeKind::Pure,
        pins,
        op: NodeOp::Synth,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_node_resolves_and_settings_are_checked() {
        for entry in synth_nodes() {
            let rest = entry
                .key
                .strip_prefix("synth.")
                .expect("keys are `synth.*`");
            let def = node(rest, &BTreeMap::new()).expect(entry.key);
            assert_eq!(def.pins.len(), entry.inputs.len() + entry.outputs.len());
        }
        let mut settings = BTreeMap::new();
        settings.insert("wave".to_owned(), PropertyLiteral::Text("Saw".into()));
        assert!(node("Oscillator", &settings).is_ok());
        settings.insert("wave".to_owned(), PropertyLiteral::Text("Kazoo".into()));
        assert!(node("Oscillator", &settings).is_err());
        settings.clear();
        settings.insert("colour".to_owned(), PropertyLiteral::Text("Pink".into()));
        assert!(node("Noise", &settings).is_err());
        assert!(node("Theremin", &BTreeMap::new()).is_err());
    }
}
