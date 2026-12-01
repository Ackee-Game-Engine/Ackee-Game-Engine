//! `[window.splash]`: what the window shows while the renderer builds its pipelines.
//!
//! ```toml
//! [window.splash]
//! image = "assets/ui/splash.png"   # relative to ackee.toml, inside the scene's directory
//! background = "#1f2a17"
//! track = "#3b4a2c"
//! fill = "#f2d88b"
//! progress_end = 0.7               # the share of the bar the engine's start fills
//! text = "Preparing shaders..."     # a key in the game's string tables
//! font = "assets/fonts/Title.ttf"   # relative to ackee.toml, inside the scene's directory
//! text_color = "#f2d88b"
//! ```
//!
//! Every key may be left out: no image is the background and the bar alone, and no text or no
//! font draws no line above the bar. In a packaged game's `game.toml` the image and the font
//! are names inside the pack, as the scene is.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// An sRGB colour written `#rrggbb`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SplashColor(pub [u8; 3]);

impl SplashColor {
    /// `#rrggbb` (the `#` may be left out).
    pub fn parse(text: &str) -> Result<Self, String> {
        let hex = text.trim().trim_start_matches('#');
        let channel = |i: usize| {
            hex.get(i..i + 2)
                .and_then(|pair| u8::from_str_radix(pair, 16).ok())
        };
        match (hex.len(), channel(0), channel(2), channel(4)) {
            (6, Some(r), Some(g), Some(b)) => Ok(Self([r, g, b])),
            _ => Err(format!(
                "splash: `{text}` is not a colour; write it `#rrggbb`"
            )),
        }
    }

    /// The colour as `#rrggbb`.
    pub fn to_hex(self) -> String {
        let [r, g, b] = self.0;
        format!("#{r:02x}{g:02x}{b:02x}")
    }
}

impl Serialize for SplashColor {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for SplashColor {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).map_err(serde::de::Error::custom)
    }
}

/// `[window.splash]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SplashSection {
    /// The picture: relative to `ackee.toml` in a project, a name inside the pack in a
    /// packaged game. Left out, the splash is the background and the bar.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// The window behind everything.
    pub background: SplashColor,
    /// The bar's empty track.
    pub track: SplashColor,
    /// The bar's filled part.
    pub fill: SplashColor,
    /// How far along the bar the renderer's build takes it, from 0 to 1. A game that keeps
    /// loading behind its own copy of the splash fills the rest; 1 (the default) otherwise.
    pub progress_end: f32,
    /// The line above the bar: a key in the game's string tables (`strings/<locale>.ron`),
    /// shown in the language the run starts in, or as written where no table has it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// The font the text is drawn in, found as the image is; `[ui] fonts` and the locale's
    /// `[ui.locale_fonts]` stand behind it for the characters it lacks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    /// The text's colour.
    pub text_color: SplashColor,
}

impl Default for SplashSection {
    fn default() -> Self {
        Self {
            image: None,
            background: SplashColor([0, 0, 0]),
            track: SplashColor([48, 48, 48]),
            fill: SplashColor([230, 230, 230]),
            progress_end: 1.0,
            text: None,
            font: None,
            text_color: SplashColor([230, 230, 230]),
        }
    }
}

impl SplashSection {
    /// Checks the numbers.
    pub fn validate(&self) -> Result<(), String> {
        if !(0.0..=1.0).contains(&self.progress_end) {
            return Err(format!(
                "splash: progress_end must be from 0 to 1, not {}",
                self.progress_end
            ));
        }
        Ok(())
    }

    /// The player's `--splash` argument: `key=value` pairs joined by commas, each value with
    /// `%`, `,` and `=` written `%25`, `%2C` and `%3D`, so paths and text may hold them.
    pub fn to_arg(&self) -> String {
        let mut pairs = vec![
            ("background", self.background.to_hex()),
            ("track", self.track.to_hex()),
            ("fill", self.fill.to_hex()),
            ("progress_end", self.progress_end.to_string()),
            ("text_color", self.text_color.to_hex()),
        ];
        for (key, value) in [
            ("image", &self.image),
            ("text", &self.text),
            ("font", &self.font),
        ] {
            if let Some(value) = value {
                pairs.push((key, value.clone()));
            }
        }
        pairs
            .iter()
            .map(|(key, value)| format!("{key}={}", escape(value)))
            .collect::<Vec<_>>()
            .join(",")
    }

    /// Reads [`SplashSection::to_arg`]'s form. Keys left out keep their defaults.
    pub fn from_arg(text: &str) -> Result<Self, String> {
        let mut splash = Self::default();
        for pair in text.split(',').filter(|p| !p.trim().is_empty()) {
            let (key, value) = pair
                .split_once('=')
                .ok_or_else(|| format!("--splash expects key=value pairs, got `{pair}`"))?;
            let value = unescape(value);
            match key.trim() {
                "background" => splash.background = SplashColor::parse(&value)?,
                "track" => splash.track = SplashColor::parse(&value)?,
                "fill" => splash.fill = SplashColor::parse(&value)?,
                "text_color" => splash.text_color = SplashColor::parse(&value)?,
                "progress_end" => {
                    splash.progress_end = value
                        .trim()
                        .parse()
                        .map_err(|_| format!("--splash: progress_end `{value}` is not a number"))?;
                }
                "image" => splash.image = Some(value),
                "text" => splash.text = Some(value),
                "font" => splash.font = Some(value),
                other => return Err(format!("--splash: unknown key `{other}`")),
            }
        }
        splash.validate()?;
        Ok(splash)
    }
}

/// A value for [`SplashSection::to_arg`].
fn escape(value: &str) -> String {
    value
        .replace('%', "%25")
        .replace(',', "%2C")
        .replace('=', "%3D")
}

/// [`escape`] undone.
fn unescape(value: &str) -> String {
    value
        .replace("%2C", ",")
        .replace("%3D", "=")
        .replace("%25", "%")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_read_and_write_as_hex() {
        assert_eq!(
            SplashColor::parse("#1f2a17"),
            Ok(SplashColor([0x1f, 0x2a, 0x17]))
        );
        assert_eq!(
            SplashColor::parse("FFFFFF"),
            Ok(SplashColor([255, 255, 255]))
        );
        assert!(SplashColor::parse("#12345").is_err());
        assert!(SplashColor::parse("#12345g").is_err());
        assert_eq!(SplashColor([1, 171, 255]).to_hex(), "#01abff");
    }

    #[test]
    fn the_argument_round_trips_with_a_path_holding_commas() {
        let splash = SplashSection {
            image: Some("C:/My Games, old/ui/splash.png".into()),
            background: SplashColor([10, 20, 30]),
            track: SplashColor([40, 50, 60]),
            fill: SplashColor([70, 80, 90]),
            progress_end: 0.7,
            text: Some("Loading, please wait = 100%...".into()),
            font: Some("C:/fonts, mine/Title.ttf".into()),
            text_color: SplashColor([1, 2, 3]),
        };
        assert_eq!(SplashSection::from_arg(&splash.to_arg()), Ok(splash));
        let bare = SplashSection::default();
        assert_eq!(SplashSection::from_arg(&bare.to_arg()), Ok(bare));
    }

    #[test]
    fn a_table_reads_with_defaults_for_what_it_leaves_out() {
        let splash: SplashSection = toml::from_str("fill = \"#ff0000\"\n").unwrap();
        assert_eq!(splash.fill, SplashColor([255, 0, 0]));
        assert_eq!(splash.background, SplashSection::default().background);
        assert_eq!(splash.image, None);
        assert!(toml::from_str::<SplashSection>("fill = \"red\"\n").is_err());
        let past_the_end = SplashSection {
            progress_end: 1.5,
            ..SplashSection::default()
        };
        assert!(past_the_end.validate().is_err());
    }
}
