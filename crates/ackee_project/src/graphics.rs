//! `[graphics]` in `ackee.toml`: what a project draws with, whatever each scene says.
//!
//! A scene's `environment` says what that scene asks the renderer for, and a project with a
//! dozen scenes had a dozen places to turn ambient occlusion off. This section is one place:
//! each line is a switch laid over every scene, in the editor's view and in the game alike,
//! exactly where an options menu's choices go (`ackee_scene::GraphicsOverrides`, the settings
//! gameplay reads and writes by name). A switch that is not in the section leaves each scene
//! as it is set up, so a project without the section draws what it always drew.
//!
//! ```toml
//! [graphics]
//! anti_aliasing = "taa"
//! ambient_occlusion = true
//! reflections = true
//! ray_traced_reflections = false
//! dynamic_gi = false
//! ```
//!
//! The Ackee Launcher writes it when a project is made (`ackee new --graphics`), and the
//! editor's Graphics panel when one is changed. In a running game it is where the settings
//! start: gameplay that sets one by name afterwards has the last word, as it does over a
//! scene.

use std::collections::BTreeMap;

use serde::Deserialize;

/// One switch the section may hold.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GraphicsSwitch {
    /// The setting's name: the section's key, and the name gameplay sets it by.
    pub name: &'static str,
    pub title: &'static str,
    /// One line on what it draws and what it costs.
    pub description: &'static str,
    /// The names of its values, for a setting that is a choice (its value is the index);
    /// empty for one that is on or off.
    pub choices: &'static [&'static str],
}

impl GraphicsSwitch {
    pub fn is_choice(&self) -> bool {
        !self.choices.is_empty()
    }

    /// Whether `value` is one this switch takes.
    pub fn accepts(&self, value: f32) -> bool {
        match self.choices.len() {
            0 => value == 0.0 || value == 1.0,
            count => value.fract() == 0.0 && value >= 0.0 && (value as usize) < count,
        }
    }

    /// `value` as the file writes it and a person reads it: `on`, `off`, or a choice's name.
    pub fn value_name(&self, value: f32) -> String {
        match self.choices.get(value as usize) {
            Some(choice) if self.is_choice() => (*choice).to_owned(),
            _ if value != 0.0 => "on".to_owned(),
            _ => "off".to_owned(),
        }
    }
}

/// The switches, in the order a panel lists them: cheapest and most often wanted first.
pub const SWITCHES: [GraphicsSwitch; 7] = [
    GraphicsSwitch {
        name: "anti_aliasing",
        title: "Anti-aliasing",
        description: "How edges are smoothed. TAA is the usual choice; FSR and DLSS also draw \
                      below the window's size and scale up.",
        choices: &["off", "fxaa", "taa", "fsr", "dlss"],
    },
    GraphicsSwitch {
        name: "ambient_occlusion",
        title: "Ambient occlusion",
        description: "Darker creases and contact areas, from the depth buffer. Cheap.",
        choices: &[],
    },
    GraphicsSwitch {
        name: "bloom",
        title: "Bloom",
        description: "Glow around what is brighter than the scene's bloom threshold. Cheap.",
        choices: &[],
    },
    GraphicsSwitch {
        name: "reflections",
        title: "Reflections",
        description: "Reflections on smooth surfaces, traced in screen space over the probes \
                      and the sky. Moderate.",
        choices: &[],
    },
    GraphicsSwitch {
        name: "ray_traced_reflections",
        title: "Ray-traced reflections",
        description: "Reflections traced against the scene itself where the GPU has ray \
                      queries; screen space elsewhere. Needs Reflections. Expensive.",
        choices: &[],
    },
    GraphicsSwitch {
        name: "dynamic_gi",
        title: "Dynamic global illumination",
        description: "Bounced light that follows the scene as it changes. Expensive, and not \
                      drawn on WebGL2-class GPUs.",
        choices: &[],
    },
    GraphicsSwitch {
        name: "motion_blur",
        title: "Motion blur",
        description: "Blur along each pixel's motion. Moderate.",
        choices: &[],
    },
];

/// The switch called `name`.
pub fn switch(name: &str) -> Option<&'static GraphicsSwitch> {
    SWITCHES.iter().find(|switch| switch.name == name)
}

/// A named set of every switch, for a project that wants a starting point rather than seven
/// decisions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GraphicsPreset {
    pub name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    /// A value for each of [`SWITCHES`], in their order.
    pub values: [f32; 7],
}

/// The presets, lightest first.
pub const PRESETS: [GraphicsPreset; 3] = [
    GraphicsPreset {
        name: "performance",
        title: "Performance",
        description: "FXAA and nothing else: the fastest frame, for a slow GPU or a 2D game.",
        values: [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
    },
    GraphicsPreset {
        name: "balanced",
        title: "Balanced",
        description: "TAA, ambient occlusion, bloom and screen-space reflections.",
        values: [2.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0],
    },
    GraphicsPreset {
        name: "high",
        title: "High fidelity",
        description: "Everything on, with ray-traced reflections and dynamic global \
                      illumination. For a GPU with ray tracing.",
        values: [2.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0],
    },
];

/// The preset called `name`.
pub fn preset(name: &str) -> Option<&'static GraphicsPreset> {
    PRESETS.iter().find(|preset| preset.name == name)
}

/// `[graphics]`: each switch the project sets, by name. A switch that is absent is each
/// scene's own.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(try_from = "BTreeMap<String, toml::Value>")]
pub struct GraphicsSection(pub BTreeMap<String, f32>);

impl TryFrom<BTreeMap<String, toml::Value>> for GraphicsSection {
    type Error = String;

    fn try_from(table: BTreeMap<String, toml::Value>) -> Result<Self, String> {
        let mut values = BTreeMap::new();
        for (name, value) in table {
            let known = switch(&name).ok_or_else(|| {
                format!(
                    "[graphics] has no setting `{name}`; the settings are {}",
                    SWITCHES.map(|s| s.name).join(", ")
                )
            })?;
            values.insert(name, parse_value(known, &value.to_string())?);
        }
        Ok(Self(values))
    }
}

/// A switch's value from text: `true`, `on` or `1`, `false`, `off` or `0`, or for a choice
/// its name or its index. TOML's own quotes are allowed around it.
fn parse_value(switch: &GraphicsSwitch, text: &str) -> Result<f32, String> {
    let text = text.trim().trim_matches('"').trim_matches('\'');
    let lower = text.to_ascii_lowercase();
    let value = if let Some(index) = switch.choices.iter().position(|c| *c == lower) {
        index as f32
    } else {
        match lower.as_str() {
            "true" | "on" | "yes" => 1.0,
            "false" | "off" | "no" => 0.0,
            other => other.parse::<f32>().map_err(|_| unknown(switch, text))?,
        }
    };
    if !switch.accepts(value) {
        return Err(unknown(switch, text));
    }
    Ok(value)
}

fn unknown(switch: &GraphicsSwitch, text: &str) -> String {
    match switch.is_choice() {
        true => format!(
            "[graphics] `{}` cannot be `{text}`; it is one of {}",
            switch.name,
            switch.choices.join(", ")
        ),
        false => format!(
            "[graphics] `{}` cannot be `{text}`; it is true or false",
            switch.name
        ),
    }
}

/// Written as it is read: a choice by its name, a switch as a flag, in the switches' order.
impl serde::Serialize for GraphicsSection {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for switch in &SWITCHES {
            match self.get(switch.name) {
                Some(value) if switch.is_choice() => {
                    map.serialize_entry(switch.name, &switch.value_name(value))?;
                }
                Some(value) => map.serialize_entry(switch.name, &(value != 0.0))?,
                None => {}
            }
        }
        map.end()
    }
}

impl GraphicsSection {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// What the project sets `name` to, if it sets it.
    pub fn get(&self, name: &str) -> Option<f32> {
        self.0.get(name).copied()
    }

    /// Sets `name`, or with `None` hands it back to each scene. A name that is not a switch,
    /// or a value it does not take, is refused.
    pub fn set(&mut self, name: &str, value: Option<f32>) -> Result<(), String> {
        let known = switch(name).ok_or_else(|| format!("`{name}` is not a graphics switch"))?;
        match value {
            Some(value) if !known.accepts(value) => Err(format!("`{name}` cannot be {value}")),
            Some(value) => {
                self.0.insert(name.to_owned(), value);
                Ok(())
            }
            None => {
                self.0.remove(name);
                Ok(())
            }
        }
    }

    /// Every switch at a preset's value.
    pub fn from_preset(preset: &GraphicsPreset) -> Self {
        Self(
            SWITCHES
                .iter()
                .zip(preset.values)
                .map(|(switch, value)| (switch.name.to_owned(), value))
                .collect(),
        )
    }

    /// The preset this section is exactly, if it is one.
    pub fn preset(&self) -> Option<&'static GraphicsPreset> {
        PRESETS
            .iter()
            .find(|preset| *self == Self::from_preset(preset))
    }

    /// What `ackee new --graphics` takes: a preset's name, or `name=value` pairs separated by
    /// commas (`anti_aliasing=taa,reflections=off`), or a preset and then pairs over it
    /// (`balanced,dynamic_gi=on`).
    pub fn parse_arg(text: &str) -> Result<Self, String> {
        let mut section = Self::default();
        for (index, part) in text
            .split(',')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .enumerate()
        {
            match part.split_once('=') {
                Some((name, value)) => {
                    let name = name.trim();
                    let known = switch(name).ok_or_else(|| {
                        format!(
                            "`{name}` is not a graphics switch; they are {}",
                            SWITCHES.map(|s| s.name).join(", ")
                        )
                    })?;
                    section
                        .0
                        .insert(name.to_owned(), parse_value(known, value)?);
                }
                None if index == 0 => {
                    let known = preset(part).ok_or_else(|| {
                        format!(
                            "`{part}` is not a graphics preset; they are {}",
                            PRESETS.map(|p| p.name).join(", ")
                        )
                    })?;
                    section = Self::from_preset(known);
                }
                None => return Err(format!("`{part}` is not name=value")),
            }
        }
        Ok(section)
    }

    /// The section as the engine's startup settings take it (`r.graphics`, once
    /// `ACKEE_GRAPHICS`): `name=value` pairs, in the switches' order. Empty for an empty
    /// section.
    ///
    /// Bloom is the one switch that is not the engine's value as it stands: by name the
    /// engine takes bloom's intensity, so on is no setting at all (the scene's own intensity)
    /// and off is an intensity of nothing.
    pub fn startup_text(&self) -> String {
        self.overrides()
            .into_iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join(",")
    }

    /// The section as the settings the engine lays over a scene, by name.
    pub fn overrides(&self) -> Vec<(&'static str, f32)> {
        SWITCHES
            .iter()
            .filter_map(|switch| Some((switch.name, self.get(switch.name)?)))
            .filter(|(name, value)| !(*name == "bloom" && *value != 0.0))
            .collect()
    }

    /// Writes the section into a manifest's document, in the switches' order: choices by
    /// name, the rest as `true` or `false`. An empty section removes the table.
    pub fn write(&self, document: &mut toml_edit::DocumentMut) {
        if self.is_empty() {
            document.remove("graphics");
            return;
        }
        if !document
            .get("graphics")
            .is_some_and(toml_edit::Item::is_table)
        {
            document["graphics"] = toml_edit::Item::Table(toml_edit::Table::new());
        }
        let table = document["graphics"].as_table_mut().expect("just ensured");
        for switch in &SWITCHES {
            match self.get(switch.name) {
                Some(value) if switch.is_choice() => {
                    table[switch.name] = toml_edit::value(switch.value_name(value));
                }
                Some(value) => table[switch.name] = toml_edit::value(value != 0.0),
                None => {
                    table.remove(switch.name);
                }
            }
        }
    }

    /// A manifest's text with this section written into it, keeping everything else.
    pub fn write_into(&self, manifest: &str) -> Result<String, String> {
        let mut document: toml_edit::DocumentMut = manifest
            .parse()
            .map_err(|e: toml_edit::TomlError| e.to_string())?;
        self.write(&mut document);
        Ok(document.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_section_reads_flags_names_and_indices() {
        let manifest = crate::Manifest::parse(
            "[project]\nname = \"g\"\nlanguage = \"rust\"\n\n[graphics]\n\
             anti_aliasing = \"taa\"\nambient_occlusion = true\nreflections = false\n\
             dynamic_gi = 1\n",
        )
        .unwrap();
        let graphics = &manifest.graphics;
        assert_eq!(graphics.get("anti_aliasing"), Some(2.0));
        assert_eq!(graphics.get("ambient_occlusion"), Some(1.0));
        assert_eq!(graphics.get("reflections"), Some(0.0));
        assert_eq!(graphics.get("dynamic_gi"), Some(1.0));
        assert_eq!(graphics.get("bloom"), None, "not set is the scene's own");
        // A project without the section sets nothing.
        let plain =
            crate::Manifest::parse("[project]\nname = \"g\"\nlanguage = \"rust\"\n").unwrap();
        assert!(plain.graphics.is_empty());
    }

    #[test]
    fn nonsense_is_refused_by_name() {
        let parse = |body: &str| {
            crate::Manifest::parse(&format!(
                "[project]\nname = \"g\"\nlanguage = \"rust\"\n\n[graphics]\n{body}\n"
            ))
        };
        let error = parse("shadows_of_doom = true").unwrap_err();
        assert!(error.contains("shadows_of_doom"), "{error}");
        let error = parse("anti_aliasing = \"msaa\"").unwrap_err();
        assert!(error.contains("taa"), "{error}");
        let error = parse("bloom = 3").unwrap_err();
        assert!(error.contains("true or false"), "{error}");
    }

    #[test]
    fn the_command_line_takes_a_preset_pairs_or_both() {
        let balanced = GraphicsSection::parse_arg("balanced").unwrap();
        assert_eq!(balanced.preset().map(|p| p.name), Some("balanced"));
        let pairs = GraphicsSection::parse_arg("anti_aliasing=fxaa, reflections=on").unwrap();
        assert_eq!(pairs.get("anti_aliasing"), Some(1.0));
        assert_eq!(pairs.get("reflections"), Some(1.0));
        assert_eq!(pairs.0.len(), 2);
        let both = GraphicsSection::parse_arg("balanced,dynamic_gi=on").unwrap();
        assert_eq!(both.get("dynamic_gi"), Some(1.0));
        assert_eq!(
            both.preset(),
            None,
            "a changed preset is no longer the preset"
        );
        assert!(GraphicsSection::parse_arg("ultra").is_err());
        assert!(GraphicsSection::parse_arg("reflections=on,balanced").is_err());
        assert!(GraphicsSection::parse_arg("").unwrap().is_empty());
    }

    #[test]
    fn the_section_is_written_and_read_back_the_same() {
        let section = GraphicsSection::parse_arg("high,motion_blur=off").unwrap();
        let text = section
            .write_into("# mine\n[project]\nname = \"g\"\nlanguage = \"rust\"\n")
            .unwrap();
        assert!(text.starts_with("# mine\n"), "the rest of the file is kept");
        assert!(text.contains("anti_aliasing = \"taa\""), "{text}");
        assert!(text.contains("motion_blur = false"), "{text}");
        assert_eq!(crate::Manifest::parse(&text).unwrap().graphics, section);
        // Emptied, the table goes.
        let cleared = GraphicsSection::default().write_into(&text).unwrap();
        assert!(!cleared.contains("[graphics]"), "{cleared}");
    }

    #[test]
    fn startup_text_is_what_the_engine_takes_by_name() {
        let section = GraphicsSection::from_preset(preset("balanced").unwrap());
        // Bloom on is the scene's own bloom, so it is not among them.
        assert_eq!(
            section.startup_text(),
            "anti_aliasing=2,ambient_occlusion=1,reflections=1,ray_traced_reflections=0,\
             dynamic_gi=0,motion_blur=0"
        );
        let off = GraphicsSection::parse_arg("bloom=off").unwrap();
        assert_eq!(off.startup_text(), "bloom=0");
        assert_eq!(GraphicsSection::default().startup_text(), "");
    }

    #[test]
    fn every_preset_gives_every_switch_a_value_it_takes() {
        for preset in &PRESETS {
            for (switch, value) in SWITCHES.iter().zip(preset.values) {
                assert!(
                    switch.accepts(value),
                    "{} gives {} {value}",
                    preset.name,
                    switch.name
                );
            }
        }
    }
}
