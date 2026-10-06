//! The recipe: everything the creator's panels hold, in one small file.
//!
//! A `*.creator.ron` is not a character — it is the *instructions* for one. It names the base
//! and the pack's grooms and outfits by name and gives the sliders their values, and
//! [`fn@crate::bake`] turns it into a character. Keeping the two apart is what lets a character be
//! rebuilt when the base improves, and what makes a saved character a hundred bytes rather
//! than eight megabytes.
//!
//! **Nothing is clamped.** A slider outside its range, a groom the pack does not have, a skin
//! preset spelled wrong: each is an error that names the thing that is wrong, because a
//! creator that quietly pulled a value back to 1.0 would bake a character nobody asked for and
//! say nothing about it.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::base::HumanBase;

/// The suffix of a recipe file.
pub const CREATOR_SUFFIX: &str = ".creator.ron";

/// Which skin, and anything the recipe wants to move off the preset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SkinChoice {
    /// The name of one of [`crate::skin::SKIN_PRESETS`].
    pub preset: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub melanin: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub redness: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub roughness: Option<f32>,
}

impl Default for SkinChoice {
    fn default() -> Self {
        Self {
            preset: "fair".into(),
            melanin: None,
            redness: None,
            roughness: None,
        }
    }
}

impl SkinChoice {
    /// The settings the maps are baked from: the preset, with the overrides applied.
    pub fn settings(&self) -> Option<crate::skin::SkinSettings> {
        let preset = crate::skin::preset(&self.preset)?;
        let mut settings = crate::skin::SkinSettings::from(preset);
        if let Some(melanin) = self.melanin {
            settings.melanin = melanin;
        }
        if let Some(redness) = self.redness {
            settings.redness = redness;
        }
        if let Some(roughness) = self.roughness {
            settings.roughness = roughness;
        }
        Some(settings)
    }
}

/// Which eyes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EyeChoice {
    /// The name of one of [`crate::skin::EYE_COLOURS`].
    pub colour: String,
    /// Linear RGB in place of the named colour, for an eye the list does not have.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tint: Option<[f32; 3]>,
}

impl Default for EyeChoice {
    fn default() -> Self {
        Self {
            colour: "brown".into(),
            tint: None,
        }
    }
}

impl EyeChoice {
    pub fn rgb(&self) -> Option<[f32; 3]> {
        self.tint.or_else(|| crate::skin::eye_colour(&self.colour))
    }
}

/// Which hair, and what colour.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HairChoice {
    /// A groom of the pack.
    pub groom: String,
    /// Linear RGB at the roots and at the tips; the strands fade from one to the other.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root: Option<[f32; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tip: Option<[f32; 3]>,
}

/// One character, as the creator saves it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CharacterRecipe {
    /// What the character is called. It names its files, so it is not decoration.
    pub name: String,
    /// The base it is morphed from; the pack's own base if empty.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub base: String,
    /// Slider values by slider name. A slider the recipe does not mention is at zero.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub sliders: BTreeMap<String, f32>,
    pub skin: SkinChoice,
    pub eyes: EyeChoice,
    /// The hair on the head. Brows and lashes come with the base.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hair: Option<HairChoice>,
    /// Outfits of the pack, worn together, in the order they are listed.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub outfits: Vec<String>,
}

/// Everything a recipe can be wrong about.
#[derive(Debug, Clone, PartialEq)]
pub enum RecipeError {
    NoName,
    UnknownSlider {
        name: String,
    },
    SliderOutOfRange {
        name: String,
        value: f32,
        minimum: f32,
        maximum: f32,
    },
    UnknownSkin {
        name: String,
    },
    UnknownEyeColour {
        name: String,
    },
    UnknownGroom {
        name: String,
    },
    UnknownOutfit {
        name: String,
    },
    /// A skin override outside 0 to 1.
    ParameterOutOfRange {
        name: String,
        value: f32,
    },
    Parse {
        message: String,
    },
}

impl std::fmt::Display for RecipeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoName => write!(
                f,
                "a character needs a `name`: it is what its files are called"
            ),
            Self::UnknownSlider { name } => {
                write!(f, "the base has no slider called `{name}`")
            }
            Self::SliderOutOfRange {
                name,
                value,
                minimum,
                maximum,
            } => write!(
                f,
                "the slider `{name}` is set to {value}, which is outside its range \
                 {minimum} to {maximum}"
            ),
            Self::UnknownSkin { name } => write!(f, "there is no skin preset called `{name}`"),
            Self::UnknownEyeColour { name } => {
                write!(f, "there is no eye colour called `{name}`")
            }
            Self::UnknownGroom { name } => write!(f, "the pack has no groom called `{name}`"),
            Self::UnknownOutfit { name } => write!(f, "the pack has no outfit called `{name}`"),
            Self::ParameterOutOfRange { name, value } => {
                write!(f, "`{name}` is {value}, and it runs from 0 to 1")
            }
            Self::Parse { message } => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for RecipeError {}

impl CharacterRecipe {
    pub fn parse(text: &str, path: &Path) -> Result<Self, RecipeError> {
        ron::from_str(text).map_err(|e| RecipeError::Parse {
            message: format!("`{}`: {e}", path.display()),
        })
    }

    pub fn to_ron(&self) -> String {
        let config = ron::ser::PrettyConfig::new().struct_names(false);
        ron::ser::to_string_pretty(self, config).expect("recipes always serialize")
    }

    /// Checks the recipe against the base it names and the pack it draws from. `grooms` and
    /// `outfits` are the pack's, by name.
    pub fn validate(
        &self,
        base: &HumanBase,
        grooms: &[String],
        outfits: &[String],
    ) -> Result<(), RecipeError> {
        if self.name.trim().is_empty() {
            return Err(RecipeError::NoName);
        }
        for (name, &value) in &self.sliders {
            let Some(slider) = base.slider(name) else {
                return Err(RecipeError::UnknownSlider { name: name.clone() });
            };
            if !slider.accepts(value) {
                return Err(RecipeError::SliderOutOfRange {
                    name: name.clone(),
                    value,
                    minimum: slider.minimum,
                    maximum: slider.maximum,
                });
            }
        }
        if crate::skin::preset(&self.skin.preset).is_none() {
            return Err(RecipeError::UnknownSkin {
                name: self.skin.preset.clone(),
            });
        }
        for (name, value) in [
            ("melanin", self.skin.melanin),
            ("redness", self.skin.redness),
            ("roughness", self.skin.roughness),
        ] {
            if let Some(value) = value
                && !(value.is_finite() && (0.0..=1.0).contains(&value))
            {
                return Err(RecipeError::ParameterOutOfRange {
                    name: name.to_owned(),
                    value,
                });
            }
        }
        if self.eyes.rgb().is_none() {
            return Err(RecipeError::UnknownEyeColour {
                name: self.eyes.colour.clone(),
            });
        }
        if let Some(hair) = &self.hair
            && !grooms.contains(&hair.groom)
        {
            return Err(RecipeError::UnknownGroom {
                name: hair.groom.clone(),
            });
        }
        for outfit in &self.outfits {
            if !outfits.iter().any(|known| known == outfit) {
                return Err(RecipeError::UnknownOutfit {
                    name: outfit.clone(),
                });
            }
        }
        Ok(())
    }

    /// The file stem the character's files share: its name with anything awkward replaced,
    /// the same rule a groom's file name follows.
    pub fn stem(&self) -> String {
        crate::ackhair::safe_name(&self.name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::base::BaseOptions;
    use crate::figure::Detail;

    fn base() -> HumanBase {
        HumanBase::generate(&BaseOptions {
            name: "test".into(),
            detail: Detail::coarse(),
        })
    }

    fn recipe() -> CharacterRecipe {
        CharacterRecipe {
            name: "Ada".into(),
            sliders: BTreeMap::from([("height".into(), 0.4), ("jawWidth".into(), -0.75)]),
            hair: Some(HairChoice {
                groom: "bob".into(),
                ..Default::default()
            }),
            outfits: vec!["casual".into()],
            ..Default::default()
        }
    }

    fn pack() -> (Vec<String>, Vec<String>) {
        (
            vec!["bob".to_owned(), "crop".to_owned()],
            vec!["casual".to_owned(), "dress".to_owned()],
        )
    }

    #[test]
    fn a_recipe_round_trips_through_its_file() {
        let recipe = recipe();
        let text = recipe.to_ron();
        assert_eq!(
            CharacterRecipe::parse(&text, Path::new("ada.creator.ron")).unwrap(),
            recipe
        );
        assert_eq!(recipe.stem(), "Ada");
        let unknown = "(name: \"Ada\", slidres: {})";
        let error = CharacterRecipe::parse(unknown, Path::new("ada.creator.ron")).unwrap_err();
        assert!(error.to_string().contains("slidres"), "{error}");
    }

    #[test]
    fn a_slider_outside_its_range_is_refused_by_name() {
        let base = base();
        let (grooms, outfits) = pack();
        let mut recipe = recipe();
        recipe.sliders.insert("height".into(), 1.5);
        let error = recipe.validate(&base, &grooms, &outfits).unwrap_err();
        let text = error.to_string();
        assert!(text.contains("height"), "{text}");
        assert!(text.contains("1.5"), "{text}");
        assert!(text.contains("-1") && text.contains('1'), "{text}");

        recipe.sliders.insert("height".into(), -1.0);
        assert!(recipe.validate(&base, &grooms, &outfits).is_ok());
    }

    #[test]
    fn everything_a_recipe_names_has_to_exist() {
        let base = base();
        let (grooms, outfits) = pack();
        let check = |recipe: &CharacterRecipe| {
            recipe
                .validate(&base, &grooms, &outfits)
                .map_err(|e| e.to_string())
        };
        assert!(check(&recipe()).is_ok());

        let mut wrong = recipe();
        wrong.sliders.insert("nostrilFlare".into(), 0.2);
        assert!(check(&wrong).unwrap_err().contains("nostrilFlare"));

        let mut wrong = recipe();
        wrong.skin.preset = "mauve".into();
        assert!(check(&wrong).unwrap_err().contains("mauve"));

        let mut wrong = recipe();
        wrong.eyes.colour = "violet".into();
        assert!(check(&wrong).unwrap_err().contains("violet"));

        let mut wrong = recipe();
        wrong.hair = Some(HairChoice {
            groom: "beehive".into(),
            ..Default::default()
        });
        assert!(check(&wrong).unwrap_err().contains("beehive"));

        let mut wrong = recipe();
        wrong.outfits = vec!["spacesuit".into()];
        assert!(check(&wrong).unwrap_err().contains("spacesuit"));

        let mut wrong = recipe();
        wrong.skin.melanin = Some(1.4);
        assert!(check(&wrong).unwrap_err().contains("melanin"));

        let mut wrong = recipe();
        wrong.name = "  ".into();
        assert!(check(&wrong).unwrap_err().contains("name"));
    }
}
