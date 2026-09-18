//! What the tool sets work on: one project, one headless editor, one sandbox.
//!
//! Every area's tools reach the same [`Session`], so an edit made through `scene.*` is the
//! one `assets.read` sees and `scene.save` writes. The editor core is not `Send` and the
//! dispatcher is a single thread, so the session is shared as an `Rc<RefCell<..>>` rather
//! than behind a lock.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use ackee_editor_core::{Editor, EditorOptions};
use ackee_engine::ecs::World;
use ackee_project::Project;

use crate::paths;
use crate::toolset::ToolError;

/// How to open a session.
#[derive(Debug, Clone, Default)]
pub struct SessionOptions {
    /// The project directory, which holds `ackee.toml`.
    pub project: PathBuf,
    /// The scene to open, relative to the project; its startup scene otherwise.
    pub scene: Option<String>,
    /// Gameplay modules to load, so their components are reflected.
    pub modules: Vec<PathBuf>,
}

/// A project open in an editor.
///
/// The editor is usually the session's own, opened headless. A live session
/// ([`Session::detached`]) has none of its own: the editor belongs to the running editor or
/// player, which lends it for as long as one round of calls takes and takes it back after.
/// Tools only ever run inside such a round, so they see an editor either way.
pub struct Session {
    editor: Option<Editor>,
    /// The normalized project directory: the sandbox every path is checked against.
    root: PathBuf,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("root", &self.root)
            .field("live", &self.editor.is_none())
            .finish()
    }
}

/// A session several tool sets share.
pub type Shared = Rc<RefCell<Session>>;

impl Session {
    pub fn open(options: SessionOptions) -> Result<Self, String> {
        let project = Project::load(&options.project)?;
        let root = project.dir.clone();
        let scene = options
            .scene
            .as_deref()
            .map(|scene| paths::resolve(&root, scene).map_err(|error| error.message))
            .transpose()?;
        let editor = Editor::new(
            World::new(),
            EditorOptions {
                project: Some(root.clone()),
                scene,
                modules: options.modules,
                ..EditorOptions::default()
            },
        )?;
        Ok(Self {
            editor: Some(editor),
            root,
        })
    }

    pub fn shared(self) -> Shared {
        Rc::new(RefCell::new(self))
    }

    /// A session with no editor of its own: one is lent to it per round of calls.
    pub fn detached(project: &Path) -> Result<Self, String> {
        let project = Project::load(project)?;
        Ok(Self {
            editor: None,
            root: project.dir,
        })
    }

    /// Hands the session an editor for the round of calls that follows.
    pub fn lend(&mut self, editor: Editor) {
        self.editor = Some(editor);
    }

    /// Takes the editor back. `None` for a session that owns its own.
    pub fn reclaim(&mut self) -> Option<Editor> {
        self.editor.take()
    }

    /// Whether a call could run right now.
    pub fn has_editor(&self) -> bool {
        self.editor.is_some()
    }

    /// The editor the tools work on.
    ///
    /// A live session only runs tools while its editor is lent to it, so this is never
    /// reached without one.
    pub fn editor(&self) -> &Editor {
        self.editor
            .as_ref()
            .expect("a session runs tools only while it holds an editor")
    }

    pub fn editor_mut(&mut self) -> &mut Editor {
        self.editor
            .as_mut()
            .expect("a session runs tools only while it holds an editor")
    }

    /// The project directory. Nothing a tool touches lies outside it.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Where the open scene's assets live: the directory `assets.*` paths are relative to.
    pub fn asset_root(&self) -> &Path {
        self.editor().asset_root()
    }

    pub fn project(&self) -> Result<&Project, ToolError> {
        self.editor()
            .project()
            .ok_or_else(|| ToolError::new("no project is open"))
    }

    pub fn project_mut(&mut self) -> Result<&mut Project, ToolError> {
        self.editor_mut()
            .project_mut()
            .ok_or_else(|| ToolError::new("no project is open"))
    }

    /// Resolves an asset path, which is relative to the asset root.
    ///
    /// The asset root is a sandbox of its own: a project may keep its content beside itself
    /// rather than inside it (the samples share one `demo_assets` directory), and the tools
    /// have to reach it. Nothing outside these two directories is ever opened.
    pub fn asset_path(&self, relative: &str) -> Result<PathBuf, ToolError> {
        paths::resolve(self.asset_root(), relative)
    }

    /// The directories tools may touch: the project and, where it lies elsewhere, the open
    /// scene's asset root.
    pub fn roots(&self) -> Vec<PathBuf> {
        let asset_root = self.asset_root().to_path_buf();
        if asset_root.starts_with(&self.root) {
            vec![self.root.clone()]
        } else {
            vec![self.root.clone(), asset_root]
        }
    }

    /// Resolves a path relative to the project directory.
    pub fn project_path(&self, relative: &str) -> Result<PathBuf, ToolError> {
        paths::resolve(&self.root, relative)
    }

    /// An asset's path as the client names it.
    pub fn asset_name(&self, path: &Path) -> String {
        paths::relative(self.asset_root(), path)
    }
}
