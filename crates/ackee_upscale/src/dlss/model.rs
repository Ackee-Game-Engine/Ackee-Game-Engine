//! Which network DLSS Super Resolution runs, chosen through NVIDIA's render presets.
//!
//! DLSS picks a network per quality mode from a *render preset*, read when a feature is made.
//! The DLSS Ackee is built against (310.9, Streamline 2.14.16) has these for Super Resolution:
//!
//! | Preset | Network | NVIDIA's notes |
//! |---|---|---|
//! | E | CNN | deprecated; the CNN pick for Quality, Balanced and Performance |
//! | F | CNN | deprecated; "intended for Ultra Perf/DLAA modes" |
//! | J | Transformer | like K, a little less ghosting and more flicker; K is recommended over it |
//! | K | Transformer | the default for DLAA, Quality and Balanced |
//! | L | Transformer 2 | the default for Ultra Performance; sharper and more stable than K, and dearer |
//! | M | Transformer 2 | the default for Performance; L's quality at nearer K's speed |
//!
//! Presets A to D are gone, and G to I and N, O revert to the default. L and M are the second
//! generation of the Transformer model, which came with DLSS 4.5; the programming guide calls
//! them "peak performant on RTX 40 series GPUs and above". Its own figures say what that means:
//! at 3840x2160 in Performance mode an RTX 3070 takes 11.10 ms for M against 5.05 ms for K.
//! [`DlssModel::Auto`] therefore asks for the first generation in every mode on RTX 20 and 30
//! series cards ([`Generation`]), and for NVIDIA's defaults on the rest.
//!
//! Ray Reconstruction has presets of its own, all Transformer models; the choice here is Super
//! Resolution's alone.

use crate::Quality;

/// The network DLSS Super Resolution runs. See the module documentation for the presets each
/// asks for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DlssModel {
    /// NVIDIA's choice for the quality mode and the GPU's generation.
    #[default]
    Auto,
    /// The Transformer model of DLSS 4, in every mode.
    Transformer,
    /// The CNN model, which NVIDIA has deprecated: softer and less stable in motion, and
    /// cheaper.
    Cnn,
    /// The second generation of the Transformer model, of DLSS 4.5, in every mode: sharper and
    /// steadier, and dearer, by the most on RTX 20 and 30 series cards.
    Transformer2,
}

impl DlssModel {
    /// Every model, in the order of [`DlssModel::index`].
    pub const ALL: [DlssModel; 4] = [
        DlssModel::Auto,
        DlssModel::Transformer,
        DlssModel::Cnn,
        DlssModel::Transformer2,
    ];

    /// The model's number in the settings by name (`dlss_model`): 0 Auto, 1 Transformer,
    /// 2 CNN, 3 Transformer 2.
    pub fn index(self) -> u32 {
        match self {
            DlssModel::Auto => 0,
            DlssModel::Transformer => 1,
            DlssModel::Cnn => 2,
            DlssModel::Transformer2 => 3,
        }
    }

    /// The model numbered `index` by [`DlssModel::index`].
    pub fn from_index(index: u32) -> Option<Self> {
        Self::ALL.get(index as usize).copied()
    }

    /// The model's name as a menu shows it after "DLSS model:".
    pub fn label(self) -> &'static str {
        match self {
            DlssModel::Auto => "Auto",
            DlssModel::Transformer => "Transformer",
            DlssModel::Cnn => "CNN",
            DlssModel::Transformer2 => "Transformer 2",
        }
    }

    /// The Super Resolution render preset this model asks for in `quality` on a GPU of
    /// `generation`: an `sl::DLSSPreset` value, [`preset::DEFAULT`] for NVIDIA's own choice.
    pub fn super_resolution_preset(self, quality: Quality, generation: Option<Generation>) -> u32 {
        match (self, quality) {
            (DlssModel::Auto, _) => match generation {
                Some(Generation::Rtx20 | Generation::Rtx30) => preset::K,
                _ => preset::DEFAULT,
            },
            (DlssModel::Transformer, _) => preset::K,
            (DlssModel::Transformer2, Quality::UltraPerformance) => preset::L,
            (DlssModel::Transformer2, _) => preset::M,
            (DlssModel::Cnn, Quality::Native | Quality::UltraPerformance) => preset::F,
            (DlssModel::Cnn, Quality::Quality | Quality::Balanced | Quality::Performance) => {
                preset::E
            }
        }
    }

    /// The model `preset` runs in `quality`; never [`DlssModel::Auto`].
    pub fn of_preset(preset: u32, quality: Quality) -> Self {
        match preset {
            preset::E | preset::F => DlssModel::Cnn,
            preset::L | preset::M => DlssModel::Transformer2,
            preset::J | preset::K => DlssModel::Transformer,
            _ => Self::of_preset(preset::default_for(quality), quality),
        }
    }

    /// The models from the smallest network to the largest.
    fn size(self) -> u8 {
        match self {
            DlssModel::Cnn => 0,
            DlssModel::Auto | DlssModel::Transformer => 1,
            DlssModel::Transformer2 => 2,
        }
    }
}

/// A generation of NVIDIA's RTX cards, by the architecture of the chip.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Generation {
    /// Turing.
    Rtx20,
    /// Ampere.
    Rtx30,
    /// Ada Lovelace.
    Rtx40,
    /// Blackwell, and whatever comes after it.
    Rtx50,
}

impl Generation {
    /// The generation of an adapter, from its PCI device id, whose upper byte NVIDIA counts up
    /// with each chip; `None` for another vendor's GPU and for a card before the RTX 20 series.
    pub fn of(adapter: &wgpu::AdapterInfo) -> Option<Self> {
        if adapter.vendor != super::NVIDIA_VENDOR {
            return None;
        }
        match adapter.device {
            0x1e00..=0x1fff | 0x2180..=0x21ff => Some(Self::Rtx20),
            0x2080..=0x20ff | 0x2200..=0x25ff => Some(Self::Rtx30),
            0x2600..=0x28ff => Some(Self::Rtx40),
            0x2900..=0xffff => Some(Self::Rtx50),
            _ => None,
        }
    }
}

/// The Super Resolution render presets (`sl::DLSSPreset`) that [`DlssModel`] asks for.
pub mod preset {
    use crate::Quality;

    /// NVIDIA's default for the quality mode.
    pub const DEFAULT: u32 = 0;
    /// CNN, deprecated.
    pub const E: u32 = 5;
    /// CNN, deprecated; meant for DLAA and Ultra Performance.
    pub const F: u32 = 6;
    /// Transformer, like K.
    pub const J: u32 = 10;
    /// Transformer; the default for DLAA, Quality and Balanced.
    pub const K: u32 = 11;
    /// Second-generation Transformer; the default for Ultra Performance.
    pub const L: u32 = 12;
    /// Second-generation Transformer; the default for Performance.
    pub const M: u32 = 13;

    /// The preset [`DEFAULT`] is in `quality`.
    pub fn default_for(quality: Quality) -> u32 {
        match quality {
            Quality::Native | Quality::Quality | Quality::Balanced => K,
            Quality::Performance => M,
            Quality::UltraPerformance => L,
        }
    }

    /// The preset's letter, or `None` for the default and values the SDK does not name.
    pub fn letter(preset: u32) -> Option<char> {
        (1..=15)
            .contains(&preset)
            .then(|| char::from(b'A' + (preset - 1) as u8))
    }
}

/// Whether a feature made with a preset other than its mode's default runs the model asked for,
/// from the video memory it takes (`bytes`) and what one of the default preset takes at the same
/// sizes (`default_bytes`).
///
/// DLSS cannot be asked which preset a feature runs, and a preset it does not take (a library
/// without that model, or an override in the driver such as the NVIDIA app's model presets)
/// falls back to its default: the same network, in the same memory to the byte. The networks
/// differ: the programming guide has 59 MB for the CNN, 86 MB for J and K and 114 to 116 MB for L
/// and M, at 1080p. So a smaller network must take less than the default's and a larger one more.
/// [`crate::dlss::Dlss`] measures both once per size and mode, and
/// [`crate::dlss::Dlss::active_model`] reports the answer.
pub fn honoured(asked: DlssModel, default: DlssModel, bytes: u64, default_bytes: u64) -> bool {
    if default_bytes == 0 || bytes == 0 {
        return false;
    }
    match asked.size().cmp(&default.size()) {
        std::cmp::Ordering::Equal => true,
        std::cmp::Ordering::Less => bytes.saturating_mul(10) < default_bytes.saturating_mul(9),
        std::cmp::Ordering::Greater => bytes.saturating_mul(9) > default_bytes.saturating_mul(10),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn presets(model: DlssModel, generation: Option<Generation>) -> Vec<u32> {
        // DLAA, Quality, Balanced, Performance, Ultra Performance.
        Quality::ALL
            .into_iter()
            .map(|quality| model.super_resolution_preset(quality, generation))
            .collect()
    }

    #[test]
    fn auto_follows_nvidia_by_the_cards_generation() {
        for older in [Generation::Rtx20, Generation::Rtx30] {
            assert_eq!(presets(DlssModel::Auto, Some(older)), [preset::K; 5]);
        }
        for newer in [Some(Generation::Rtx40), Some(Generation::Rtx50), None] {
            assert_eq!(presets(DlssModel::Auto, newer), [preset::DEFAULT; 5]);
        }
        let defaults: Vec<DlssModel> = Quality::ALL
            .into_iter()
            .map(|quality| DlssModel::of_preset(preset::DEFAULT, quality))
            .collect();
        use DlssModel::{Transformer, Transformer2};
        assert_eq!(
            defaults,
            [
                Transformer,
                Transformer,
                Transformer,
                Transformer2,
                Transformer2
            ]
        );
    }

    #[test]
    fn a_named_model_is_that_model_in_every_mode_on_every_card() {
        use preset::{E, F, K, L, M};
        for generation in [None, Some(Generation::Rtx20), Some(Generation::Rtx50)] {
            assert_eq!(presets(DlssModel::Transformer, generation), [K; 5]);
            assert_eq!(
                presets(DlssModel::Transformer2, generation),
                [M, M, M, M, L]
            );
            assert_eq!(presets(DlssModel::Cnn, generation), [F, E, E, E, F]);
            for model in &DlssModel::ALL[1..] {
                for quality in Quality::ALL {
                    let preset = model.super_resolution_preset(quality, generation);
                    assert_eq!(DlssModel::of_preset(preset, quality), *model);
                }
            }
        }
    }

    #[test]
    fn a_cards_generation_comes_from_its_device_id() {
        let of = |vendor, device| {
            Generation::of(&wgpu::AdapterInfo {
                vendor,
                device,
                ..wgpu::AdapterInfo::new(wgpu::DeviceType::DiscreteGpu, wgpu::Backend::Vulkan)
            })
        };
        const NVIDIA: u32 = crate::dlss::NVIDIA_VENDOR;
        for (device, generation) in [
            (0x1e04, Some(Generation::Rtx20)), // RTX 2080 Ti
            (0x1f08, Some(Generation::Rtx20)), // RTX 2060
            (0x2204, Some(Generation::Rtx30)), // RTX 3090
            (0x2503, Some(Generation::Rtx30)), // RTX 3060
            (0x2684, Some(Generation::Rtx40)), // RTX 4090
            (0x2786, Some(Generation::Rtx40)), // RTX 4070
            (0x28a0, Some(Generation::Rtx40)), // RTX 4060 Laptop
            (0x2b85, Some(Generation::Rtx50)), // RTX 5090
            (0x1b80, None),                    // GTX 1080
        ] {
            assert_eq!(of(NVIDIA, device), generation, "{device:#06x}");
        }
        assert_eq!(of(0x1002, 0x744c), None, "an AMD card");
    }

    #[test]
    fn models_round_trip_through_their_numbers() {
        for model in DlssModel::ALL {
            assert_eq!(DlssModel::from_index(model.index()), Some(model));
        }
        assert_eq!(DlssModel::from_index(4), None);
        assert_eq!(DlssModel::default(), DlssModel::Auto);
    }

    #[test]
    fn preset_letters_are_the_sdk_names() {
        assert_eq!(preset::letter(preset::DEFAULT), None);
        assert_eq!(preset::letter(preset::E), Some('E'));
        assert_eq!(preset::letter(preset::K), Some('K'));
        assert_eq!(preset::letter(preset::M), Some('M'));
        assert_eq!(preset::letter(16), None);
    }

    #[test]
    fn a_model_is_told_apart_by_its_memory() {
        // NVIDIA's table at 1920x1080 on RTX 40: E and F, J and K, M.
        const CNN: u64 = 58_990_000;
        const K: u64 = 85_770_000;
        const M: u64 = 116_320_000;
        use DlssModel::{Cnn, Transformer, Transformer2};
        assert!(honoured(Cnn, Transformer, CNN, K));
        assert!(honoured(Cnn, Transformer2, CNN, M));
        assert!(honoured(Transformer, Transformer2, K, M));
        assert!(honoured(Transformer2, Transformer, M, K));
        // The same network twice: the preset was not taken.
        assert!(!honoured(Cnn, Transformer, K, K));
        assert!(!honoured(Cnn, Transformer2, M, M));
        assert!(!honoured(Transformer, Transformer2, M, M));
        assert!(!honoured(Transformer2, Transformer, K, K));
        // Nothing to compare against.
        assert!(!honoured(Cnn, Transformer, CNN, 0));
        assert!(!honoured(Transformer2, Transformer, 0, 0));
    }
}
