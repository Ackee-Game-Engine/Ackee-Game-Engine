//! `launcher.toml`: the launcher's own settings.

use serde::{Deserialize, Serialize};

/// What the launcher does with its window once a project has opened in the editor.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AfterOpen {
    /// Stay where it is.
    #[default]
    Stay,
    Minimize,
    Close,
}

/// The launcher's settings. Everything is optional, and a missing file is the defaults.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LauncherSettings {
    #[serde(default = "crate::file_version")]
    pub version: u32,
    /// The folder New Project starts in: where the last project was made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projects_dir: Option<String>,
    /// The language New Project starts on: `cpp`, `rust` or `graph`, as the last project chose.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "is_stay")]
    pub after_open: AfterOpen,
    /// Keys a newer launcher wrote, kept for it.
    #[serde(flatten)]
    pub other: toml::Table,
}

fn is_stay(after_open: &AfterOpen) -> bool {
    *after_open == AfterOpen::Stay
}

impl Default for LauncherSettings {
    fn default() -> Self {
        Self {
            version: crate::FILE_VERSION,
            projects_dir: None,
            language: None,
            after_open: AfterOpen::Stay,
            other: toml::Table::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_left_out_and_everything_round_trips() {
        let text = toml::to_string_pretty(&LauncherSettings::default()).unwrap();
        assert_eq!(text.trim(), "version = 1");
        assert_eq!(
            toml::from_str::<LauncherSettings>("").unwrap(),
            LauncherSettings::default()
        );

        let settings = LauncherSettings {
            projects_dir: Some("D:/games".into()),
            language: Some("rust".into()),
            after_open: AfterOpen::Minimize,
            ..Default::default()
        };
        let text = toml::to_string_pretty(&settings).unwrap();
        assert!(text.contains("after_open = \"minimize\""), "{text}");
        assert_eq!(toml::from_str::<LauncherSettings>(&text).unwrap(), settings);
    }
}
