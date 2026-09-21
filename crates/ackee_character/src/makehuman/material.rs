//! A `.mhmat`: `<key> <value>` a line, with `#` for a comment. Only the handful of keys a
//! physically based renderer has a use for are kept; the rest of the file describes a fixed
//! function pipeline this engine has not got.

use std::path::Path;

use super::MakeHumanError;

/// What a `.mhmat` says that this engine can act on.
#[derive(Debug, Clone, PartialEq)]
pub struct Mhmat {
    pub name: String,
    pub diffuse_colour: [f32; 3],
    /// Relative to the `.mhmat`.
    pub diffuse_texture: Option<String>,
    pub normal_texture: Option<String>,
    pub transparent: bool,
    pub backface_cull: bool,
    pub shininess: f32,
    /// Every `# Copyright ...` line of the header, as written, so a pack's `LICENSES.md` can
    /// credit whoever is credited here.
    pub credits: Vec<String>,
}

impl Default for Mhmat {
    fn default() -> Self {
        Self {
            name: String::new(),
            diffuse_colour: [1.0; 3],
            diffuse_texture: None,
            normal_texture: None,
            transparent: false,
            backface_cull: true,
            shininess: 0.5,
            credits: Vec::new(),
        }
    }
}

/// Parses a `.mhmat`.
pub fn parse(text: &str) -> Mhmat {
    let mut mhmat = Mhmat::default();
    for line in text.lines() {
        let line = line.trim();
        if let Some(comment) = line.strip_prefix('#') {
            let comment = comment.trim();
            if comment.starts_with("Copyright") {
                mhmat.credits.push(comment.to_owned());
            }
            continue;
        }
        let words: Vec<&str> = line.split_whitespace().collect();
        let Some(key) = words.first() else {
            continue;
        };
        let rest = || words[1..].join(" ");
        let triple = || {
            let mut colour = [1.0f32; 3];
            for (channel, into) in colour.iter_mut().enumerate() {
                *into = words
                    .get(channel + 1)
                    .and_then(|word| word.parse().ok())
                    .unwrap_or(1.0);
            }
            colour
        };
        let flag = || {
            words
                .get(1)
                .is_some_and(|word| word.eq_ignore_ascii_case("true"))
        };
        match *key {
            "name" => mhmat.name = rest(),
            "diffuseColor" => mhmat.diffuse_colour = triple(),
            "diffuseTexture" => mhmat.diffuse_texture = Some(rest()),
            "normalmapTexture" => mhmat.normal_texture = Some(rest()),
            "transparent" => mhmat.transparent = flag(),
            "backfaceCull" => mhmat.backface_cull = flag(),
            "shininess" => {
                mhmat.shininess = words.get(1).and_then(|w| w.parse().ok()).unwrap_or(0.5);
            }
            _ => {}
        }
    }
    mhmat
}

/// Reads a `.mhmat` off the disk.
pub fn read(path: &Path) -> Result<Mhmat, MakeHumanError> {
    let text = std::fs::read_to_string(path).map_err(|error| MakeHumanError::Io {
        path: path.to_owned(),
        message: error.to_string(),
    })?;
    Ok(parse(&text))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MHMAT: &str = "\
# This is a material file for MakeHuman
# Copyright (C) 2020 Somebody
name Eye_brown
diffuseColor 1.0 0.9 0.8
shininess 1.0
transparent True
backfaceCull False
diffuseTexture brown_eye.png
normalmapTexture brown_eye_normal.png
shaderConfig transparency True
";

    #[test]
    fn the_keys_a_renderer_can_act_on_are_kept_and_the_credits_with_them() {
        let mhmat = parse(MHMAT);
        assert_eq!(mhmat.name, "Eye_brown");
        assert_eq!(mhmat.diffuse_colour, [1.0, 0.9, 0.8]);
        assert_eq!(mhmat.diffuse_texture.as_deref(), Some("brown_eye.png"));
        assert_eq!(
            mhmat.normal_texture.as_deref(),
            Some("brown_eye_normal.png")
        );
        assert!(mhmat.transparent);
        assert!(!mhmat.backface_cull);
        assert_eq!(mhmat.credits, ["Copyright (C) 2020 Somebody"]);
        // A file that says nothing comes back as the defaults rather than as an error: a
        // `.mhmat` is a description, and a missing line means "as usual".
        assert_eq!(parse("").diffuse_colour, [1.0; 3]);
    }
}
