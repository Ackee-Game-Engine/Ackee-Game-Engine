//! Path sandboxing.
//!
//! Every path a client sends is relative and is resolved inside the project. Absolute paths,
//! drive letters, UNC prefixes and `..` are refused outright, and what is left is checked
//! against the canonical project directory, so a symlink cannot lead out of it either.

use std::path::{Component, Path, PathBuf};

use crate::toolset::ToolError;

/// Resolves `relative` under `root`, refusing anything that could leave it.
///
/// The path need not exist: for a file a tool is about to write, the deepest ancestor that
/// does exist is the one checked, which is what stops a write through a symlinked directory.
pub fn resolve(root: &Path, relative: &str) -> Result<PathBuf, ToolError> {
    let relative = relative.trim();
    let candidate = Path::new(relative);
    let refuse = |why: &str| {
        Err(ToolError::new(format!(
            "`{relative}` {why}; paths are relative to the project and stay inside it"
        )))
    };
    if relative.is_empty() {
        return Ok(root.to_path_buf());
    }
    if candidate.is_absolute() {
        return refuse("is absolute");
    }
    for component in candidate.components() {
        match component {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir => return refuse("goes up a directory"),
            // A Windows drive letter or a UNC share.
            Component::Prefix(_) | Component::RootDir => return refuse("is absolute"),
        }
    }
    let joined = root.join(candidate);
    let checked = deepest_existing(&joined);
    let real = normalized(&checked)?;
    let real_root = normalized(root)?;
    if !real.starts_with(&real_root) {
        return refuse("leaves the project");
    }
    Ok(joined)
}

/// Fails unless `path` lies inside `root`, following symlinks.
pub fn ensure_inside(root: &Path, path: &Path) -> Result<(), ToolError> {
    let real = normalized(&deepest_existing(path))?;
    if real.starts_with(normalized(root)?) {
        return Ok(());
    }
    Err(ToolError::new(format!(
        "`{}` is outside the project directory `{}`",
        path.display(),
        root.display()
    )))
}

/// The path as the client should see it: relative to `root`, with forward slashes, so a
/// session reads the same on every platform.
pub fn relative(root: &Path, path: &Path) -> String {
    let stripped = path.strip_prefix(root).unwrap_or(path);
    stripped
        .components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// The longest prefix of `path` that exists, so a path being created can still be checked.
fn deepest_existing(path: &Path) -> PathBuf {
    let mut at = path;
    loop {
        if at.exists() {
            return at.to_path_buf();
        }
        match at.parent() {
            Some(parent) if parent != at => at = parent,
            _ => return at.to_path_buf(),
        }
    }
}

fn normalized(path: &Path) -> Result<PathBuf, ToolError> {
    ackee_project::normalize(path)
        .map_err(|error| ToolError::new(format!("`{}`: {error}", path.display())))
}

#[cfg(test)]
mod tests {
    use super::{relative, resolve};
    use std::path::{Path, PathBuf};

    fn root() -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/ackee-test-scratch/mcp-paths");
        std::fs::create_dir_all(dir.join("assets/props")).unwrap();
        std::fs::write(dir.join("assets/level.ron"), "(entities: [])").unwrap();
        dir
    }

    #[test]
    fn resolves_inside_the_project_and_refuses_the_way_out() {
        let root = root();
        assert_eq!(
            resolve(&root, "assets/level.ron").unwrap(),
            root.join("assets/level.ron")
        );
        // A file that does not exist yet is fine; its parent is what gets checked.
        assert!(resolve(&root, "assets/props/new.ron").is_ok());
        assert!(resolve(&root, "assets/./level.ron").is_ok());
        // An empty path is the root itself, and so is `.`.
        assert_eq!(resolve(&root, "").unwrap(), root);
        assert!(resolve(&root, ".").is_ok());

        for bad in [
            "../secret",
            "assets/../../secret",
            "/etc/passwd",
            "C:/Windows/system.ini",
            "\\\\server\\share\\file",
        ] {
            let error = resolve(&root, bad).expect_err(bad);
            assert!(
                error.message.contains("stay inside it"),
                "{bad}: {}",
                error.message
            );
        }
    }

    #[test]
    fn reports_paths_with_forward_slashes() {
        let root = Path::new("/projects/game");
        assert_eq!(
            relative(root, &root.join("assets").join("level.ron")),
            "assets/level.ron"
        );
        assert_eq!(relative(root, root), "");
    }
}
