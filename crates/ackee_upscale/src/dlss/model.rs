//! Which network DLSS Super Resolution runs: NVIDIA's Transformer model or its older CNN model,
//! chosen through NGX's render presets.
//!
//! NGX picks a network per quality mode from a *render preset*, a hint read when a feature is
//! created. The DLSS SDK Ackee builds against (310.6 and later, `nvsdk_ngx_defs.h`) has these
//! for Super Resolution:
//!
//! | Preset | Model | NVIDIA's notes |
//! |---|---|---|
//! | E | CNN | deprecated; the CNN pick for DLAA, Quality, Balanced and Performance |
//! | F | CNN | deprecated; "intended for Ultra Perf/DLAA modes" |
//! | J | Transformer | like K, a little less ghosting and more flicker; K is recommended over it |
//! | K | Transformer | NGX's default for DLAA, Quality and Balanced |
//! | L | Transformer, second generation | NGX's default for Ultra Performance; sharper and more stable than K, and more expensive |
//! | M | Transformer, second generation | NGX's default for Performance; L's quality at nearer K's speed |
//!
//! Presets A to D are gone from the SDK, and G to I and N, O revert to the default. L and M
//! are what NVIDIA calls its second-generation Transformer model (DLSS 4.5): the header calls
//! only K "transformer based", but the programming guide describes L and M as improvements on
//! J and K, costing more than them on RTX 20 and 30 series cards, not as a return to the CNN.
//!
//! [`DlssModel::Transformer`] therefore asks for exactly the presets NGX defaults to today --
//! K for DLAA, Quality and Balanced, M for Performance and L for Ultra Performance -- and
//! differs from [`DlssModel::Auto`] only in holding them when a later DLSS library changes its
//! defaults. [`DlssModel::Cnn`] asks for E, and F where the guide says F is meant for the mode
//! (DLAA and Ultra Performance).
//!
//! Ray Reconstruction has no CNN model in this SDK: its presets D and E are Transformer models
//! and its default is "RR2". A frame Ray Reconstruction draws is drawn by a Transformer model
//! whichever [`DlssModel`] is chosen; the choice applies to Super Resolution alone.

use crate::Quality;

/// The network DLSS Super Resolution runs. See the module documentation for the presets each
/// asks NGX for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DlssModel {
    /// NGX's default preset for each quality mode, which NVIDIA may change with a new DLSS
    /// library. In the SDK Ackee builds against that is the Transformer model in every mode.
    #[default]
    Auto,
    /// The Transformer model: the sharper, more stable image, at a higher cost.
    Transformer,
    /// The CNN model, which NVIDIA has deprecated: softer and less stable in motion, and
    /// cheaper -- by the most on RTX 20 and 30 series cards.
    Cnn,
}

impl DlssModel {
    /// Every model, in the order of [`DlssModel::index`].
    pub const ALL: [DlssModel; 3] = [DlssModel::Auto, DlssModel::Transformer, DlssModel::Cnn];

    /// The model's number in the settings by name (`dlss_model`): 0 Auto, 1 Transformer,
    /// 2 CNN.
    pub fn index(self) -> u32 {
        match self {
            DlssModel::Auto => 0,
            DlssModel::Transformer => 1,
            DlssModel::Cnn => 2,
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
        }
    }

    /// The Super Resolution render preset this model asks NGX for in `quality`: an
    /// `NVSDK_NGX_DLSS_Hint_Render_Preset` value, [`preset::DEFAULT`] for [`DlssModel::Auto`].
    pub fn super_resolution_preset(self, quality: Quality) -> u32 {
        match (self, quality) {
            (DlssModel::Auto, _) => preset::DEFAULT,
            (DlssModel::Transformer, Quality::Native | Quality::Quality | Quality::Balanced) => {
                preset::K
            }
            (DlssModel::Transformer, Quality::Performance) => preset::M,
            (DlssModel::Transformer, Quality::UltraPerformance) => preset::L,
            (DlssModel::Cnn, Quality::Native | Quality::UltraPerformance) => preset::F,
            (DlssModel::Cnn, Quality::Quality | Quality::Balanced | Quality::Performance) => {
                preset::E
            }
        }
    }
}

/// NGX's Super Resolution render presets (`NVSDK_NGX_DLSS_Hint_Render_Preset`) that
/// [`DlssModel`] asks for.
pub mod preset {
    /// NGX's default for the quality mode.
    pub const DEFAULT: u32 = 0;
    /// CNN, deprecated.
    pub const E: u32 = 5;
    /// CNN, deprecated; meant for DLAA and Ultra Performance.
    pub const F: u32 = 6;
    /// Transformer, like K.
    pub const J: u32 = 10;
    /// Transformer; NGX's default for DLAA, Quality and Balanced.
    pub const K: u32 = 11;
    /// Second-generation Transformer; NGX's default for Ultra Performance.
    pub const L: u32 = 12;
    /// Second-generation Transformer; NGX's default for Performance.
    pub const M: u32 = 13;

    /// The preset's letter, or `None` for the default and values the SDK does not name.
    pub fn letter(preset: u32) -> Option<char> {
        (5..=15)
            .contains(&preset)
            .then(|| char::from(b'A' + (preset - 1) as u8))
    }
}

/// Whether a feature created with a CNN preset runs the CNN model, from the video memory NGX
/// reported for it (`cnn_bytes`) and for a feature of NGX's default preset at the same sizes
/// (`default_bytes`).
///
/// NGX cannot be asked which preset a feature was created with, and a preset it does not take
/// (a DLSS library without the CNN model, or a driver-side override such as the NVIDIA app's
/// model presets) falls back to its default: the same network, in the same memory to the byte.
/// The CNN network is smaller than every Transformer one NGX defaults to: the programming
/// guide's table has it at 59 MB against 86 MB for J and K and 114 to 116 MB for L and M, at
/// 1080p. [`crate::dlss::Dlss`] measures both once per size and mode, and
/// [`crate::dlss::Dlss::active_model`] reports the answer.
pub fn cnn_honoured(cnn_bytes: u64, default_bytes: u64) -> bool {
    // Anything under nine tenths of the default's allocation is another network; NVIDIA's table
    // has the CNN at 0.69 of K's at every size and about half of M's and L's.
    default_bytes > 0 && cnn_bytes.saturating_mul(10) < default_bytes.saturating_mul(9)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_asks_for_ngx_default_in_every_mode() {
        for quality in Quality::ALL {
            assert_eq!(
                DlssModel::Auto.super_resolution_preset(quality),
                preset::DEFAULT
            );
        }
    }

    #[test]
    fn transformer_asks_for_ngx_own_transformer_defaults() {
        let presets: Vec<u32> = Quality::ALL
            .into_iter()
            .map(|quality| DlssModel::Transformer.super_resolution_preset(quality))
            .collect();
        // DLAA, Quality, Balanced, Performance, Ultra Performance.
        assert_eq!(
            presets,
            [preset::K, preset::K, preset::K, preset::M, preset::L]
        );
    }

    #[test]
    fn cnn_asks_for_e_and_f_where_f_is_meant() {
        let presets: Vec<u32> = Quality::ALL
            .into_iter()
            .map(|quality| DlssModel::Cnn.super_resolution_preset(quality))
            .collect();
        assert_eq!(
            presets,
            [preset::F, preset::E, preset::E, preset::E, preset::F]
        );
    }

    #[test]
    fn no_mode_asks_for_a_removed_or_reserved_preset() {
        // A to D are gone from the SDK; G to I, N and O revert to the default.
        let usable = [
            preset::DEFAULT,
            preset::E,
            preset::F,
            preset::J,
            preset::K,
            preset::L,
            preset::M,
        ];
        for model in DlssModel::ALL {
            for quality in Quality::ALL {
                let preset = model.super_resolution_preset(quality);
                assert!(usable.contains(&preset), "{model:?} {quality:?} {preset}");
            }
        }
    }

    #[test]
    fn models_round_trip_through_their_numbers() {
        for model in DlssModel::ALL {
            assert_eq!(DlssModel::from_index(model.index()), Some(model));
        }
        assert_eq!(DlssModel::from_index(3), None);
        assert_eq!(DlssModel::default(), DlssModel::Auto);
    }

    #[test]
    fn preset_letters_are_the_sdk_names() {
        assert_eq!(preset::letter(preset::DEFAULT), None);
        assert_eq!(preset::letter(preset::E), Some('E'));
        assert_eq!(preset::letter(preset::F), Some('F'));
        assert_eq!(preset::letter(preset::K), Some('K'));
        assert_eq!(preset::letter(preset::M), Some('M'));
        assert_eq!(preset::letter(16), None);
    }

    #[test]
    fn cnn_is_told_apart_by_its_smaller_allocation() {
        // NVIDIA's table at 1920x1080: 58.99 MB for E and F, 85.77 MB for J and K.
        assert!(cnn_honoured(58_990_000, 85_770_000));
        // The same network twice: NGX reverted the CNN preset to its default.
        assert!(!cnn_honoured(85_770_000, 85_770_000));
        // At Performance NGX's default is M: a CNN is about half of it, and a CNN request that
        // fell back to it is M again.
        assert!(cnn_honoured(58_990_000, 116_320_000));
        assert!(!cnn_honoured(116_320_000, 116_320_000));
        // Nothing to compare against.
        assert!(!cnn_honoured(58_990_000, 0));
    }
}
