//! Finds a crate's Rust edition from its Cargo manifest (following workspace inheritance).

use std::path::Path;

pub const MINIMUM: u32 = 2024;

/// Reads `<crate_dir>/Cargo.toml` and returns its edition (2015 if unspecified, as Cargo does).
pub fn detect(crate_dir: &Path) -> Result<u32, String> {
    let manifest = read(&crate_dir.join("Cargo.toml"))?;
    match manifest.get("package").and_then(|p| p.get("edition")) {
        None => Ok(2015),
        Some(toml::Value::String(edition)) => parse_edition(edition),
        Some(toml::Value::Table(t))
            if t.get("workspace").and_then(toml::Value::as_bool) == Some(true) =>
        {
            workspace_edition(crate_dir)
        }
        Some(other) => Err(format!("unexpected `package.edition` value: {other}")),
    }
}

fn workspace_edition(crate_dir: &Path) -> Result<u32, String> {
    for dir in crate_dir.ancestors().skip(1) {
        let path = dir.join("Cargo.toml");
        if !path.is_file() {
            continue;
        }
        let manifest = read(&path)?;
        if let Some(workspace) = manifest.get("workspace") {
            return match workspace.get("package").and_then(|p| p.get("edition")) {
                Some(toml::Value::String(edition)) => parse_edition(edition),
                _ => Err(format!(
                    "`{}` has no `workspace.package.edition`",
                    path.display()
                )),
            };
        }
    }
    Err("`edition.workspace = true` but no workspace manifest was found".into())
}

fn read(path: &Path) -> Result<toml::Table, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
    text.parse::<toml::Table>()
        .map_err(|e| format!("cannot parse `{}`: {e}", path.display()))
}

fn parse_edition(edition: &str) -> Result<u32, String> {
    edition
        .parse()
        .map_err(|_| format!("invalid edition `{edition}`"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("ackee-edition-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn explicit_default_and_inherited_editions() {
        let dir = temp_dir("explicit");
        std::fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"a\"\nedition = \"2021\"\n",
        )
        .unwrap();
        assert_eq!(detect(&dir), Ok(2021));

        std::fs::write(dir.join("Cargo.toml"), "[package]\nname = \"a\"\n").unwrap();
        assert_eq!(detect(&dir), Ok(2015));

        let root = temp_dir("workspace");
        let member = root.join("crates/game");
        std::fs::create_dir_all(&member).unwrap();
        std::fs::write(
            root.join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/game\"]\n[workspace.package]\nedition = \"2024\"\n",
        )
        .unwrap();
        std::fs::write(
            member.join("Cargo.toml"),
            "[package]\nname = \"game\"\nedition.workspace = true\n",
        )
        .unwrap();
        assert_eq!(detect(&member), Ok(2024));
    }

    #[test]
    fn this_crate_is_2024() {
        assert_eq!(detect(Path::new(env!("CARGO_MANIFEST_DIR"))), Ok(2024));
    }
}
