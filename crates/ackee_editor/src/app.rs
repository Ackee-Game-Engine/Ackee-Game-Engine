//! The editor window's contents: menus, toolbar, docked panels, dialogs and shortcuts.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use ackee_editor_core::assets::AssetEntry;
use ackee_editor_core::bake::BakeJob;
use ackee_editor_core::build::{BuildEvent, BuildJob};
use ackee_editor_core::{Editor, PlayState};
use ackee_engine::core::log::LogBuffer;
use ackee_engine::ecs::Entity;
use ackee_engine::render::Renderer;
use egui::{Key, KeyboardShortcut, Modifiers, RichText};
use egui_dock::{DockArea, DockState, NodeIndex, TabViewer};

use crate::gpu::UiPainter;
use crate::theme;

/// The docked panels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Tab {
    Viewport,
    Hierarchy,
    Inspector,
    Content,
    Console,
    Scene,
    Profiler,
    /// The last frame's passes, and their textures as each pass left them (Phase 47c).
    FrameDebugger,
    /// A trace's frames on a timeline, searched and compared (Phase 85a).
    Timeline,
    /// Networked play settings and stats.
    Network,
    /// The audio debugger: voices, buses, meters and why a sound is silent (Phase 83a).
    Audio,
    /// Terrain creation, brushes and heightmaps.
    Terrain,
    /// A tilemap's palette and tile tools, painted with in the viewport (Phase 58a).
    Tiles,
    /// Presets by category, to click or drag into the scene.
    Place,
    /// A material file with a preview.
    Material,
    /// An emitter's settings with a live preview (Phase 41f).
    Particles,
    /// A sequence's tracks on a timeline (Phase 42c).
    Sequencer,
    /// The asset selected in the content browser on its own: a model orbited, a texture a
    /// channel at a time, a material on a sphere.
    Preview,
    /// The character creator: the pack's sliders, skin, eyes, hair and outfits.
    Character,
    /// The scene's undo steps, the assistant's among them.
    History,
    /// The graph debugger: call stack, variables, breakpoints and stepping.
    Debugger,
    /// Compile problems in the open graphs, and the errors the log has seen.
    Problems,
    /// The loaded modules' systems (Phase 26): stage, queries, resources, ordering, the layer
    /// each runs in and its last run's time.
    Systems,
    /// Poly Haven and ambientCG, searched and imported from (Phase 24i).
    Library,
    /// Batch actions, scripts and a source control summary (Phase 84).
    Pipeline,
    /// Every file Git or Perforce names under the asset folder, a page at a time, with locks,
    /// check-outs and the team's locks (Phase 84b).
    SourceControl,
    /// The Animator's Desk (Phase 80): clips, retargeting, motion matching, keying and the
    /// animation debugger.
    Animation,
    /// A client world's view in networked play (opened by Play, closed by Stop).
    Client(u8),
    /// A graph open in the graph editor, by its id in `UiState::graphs`.
    Graph(u32),
    /// Every graph of the project searched, and the graph bookmarks.
    FindInGraphs,
    /// An editor extension's panel, by its place in `Editor::extension_panels` (Phase 47e).
    Extension(u32),
    /// Blockouts, splines, vertex paint, the scatter brush, pivots and prefabs from the
    /// level (Phase 78).
    LevelDesign,
    /// UI layouts (`*.ui.ron`) laid out as the game draws them, at resolutions and UI scales,
    /// in the pseudo-locale and with gamepad navigation (Phase 82b).
    UiDesigner,
    /// Point-graph volumes: their graphs on a canvas, live regeneration, hand edits (Phase 79c).
    Procedural,
    /// The world by its streaming cells, bookmarks, data layers and the foliage brush
    /// (Phase 77).
    World,
    /// Making, changing and packaging a first game, step by step with the book (Phase 91c).
    GettingStarted,
    /// The starter templates to make a game from, and the engine's samples (Phase 91c).
    Samples,
}

impl Tab {
    /// The panels the Window menu opens (client views come and go with networked play).
    pub const ALL: [Self; 34] = [
        Self::Viewport,
        Self::Hierarchy,
        Self::Place,
        Self::Material,
        Self::Particles,
        Self::Sequencer,
        Self::Preview,
        Self::Inspector,
        Self::Content,
        Self::Library,
        Self::Console,
        Self::Scene,
        Self::Profiler,
        Self::FrameDebugger,
        Self::Timeline,
        Self::Network,
        Self::Audio,
        Self::Terrain,
        Self::Tiles,
        Self::Character,
        Self::History,
        Self::Debugger,
        Self::Problems,
        Self::Systems,
        Self::FindInGraphs,
        Self::LevelDesign,
        Self::Pipeline,
        Self::SourceControl,
        Self::Animation,
        Self::UiDesigner,
        Self::Procedural,
        Self::World,
        Self::GettingStarted,
        Self::Samples,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Viewport => "Viewport",
            Self::Hierarchy => "Hierarchy",
            Self::Inspector => "Inspector",
            Self::Content => "Content",
            Self::Console => "Console",
            Self::Scene => "Scene Settings",
            Self::Profiler => "Profiler",
            Self::FrameDebugger => "Frame Debugger",
            Self::Timeline => "Timeline",
            Self::Network => "Network",
            Self::Audio => "Audio",
            Self::Terrain => "Terrain",
            Self::Tiles => "Tiles",
            Self::Place => "Place Actors",
            Self::Material => "Material",
            Self::Particles => "Particles",
            Self::Sequencer => "Sequencer",
            Self::Preview => "Preview",
            Self::Character => "Character",
            Self::History => "History",
            Self::Debugger => "Debugger",
            Self::Problems => "Problems",
            Self::Systems => "Systems",
            Self::Library => "Library",
            Self::Pipeline => "Pipeline",
            Self::SourceControl => "Source Control",
            Self::Animation => "Animation",
            Self::Client(_) => "Client",
            Self::Graph(_) => "Graph",
            Self::FindInGraphs => "Find in Graphs",
            Self::Extension(_) => "Extension",
            Self::LevelDesign => "Level Design",
            Self::UiDesigner => "UI Designer",
            Self::Procedural => "Procedural",
            Self::World => "World",
            Self::GettingStarted => "Getting Started",
            Self::Samples => "Templates & Samples",
        }
    }
}

/// The default layout: hierarchy over history on the left, viewport center, inspector right,
/// content and console below.
pub fn default_layout() -> DockState<Tab> {
    let mut dock = DockState::new(vec![Tab::Viewport]);
    let surface = dock.main_surface_mut();
    let [center, left] =
        surface.split_left(NodeIndex::root(), 0.18, vec![Tab::Hierarchy, Tab::Place]);
    let [_hierarchy, _history] = surface.split_below(left, 0.72, vec![Tab::History]);
    // The Character tab goes last in its group so the Inspector is still the focused one.
    // CI's parity step screenshots the editor on both demo projects (`ackee edit ...
    // --screenshot --select Player`), and those pictures are of whichever tab is in front:
    // a new tab that opened focused would replace the inspector in every one of them.
    let [center, _right] = surface.split_right(
        center,
        0.74,
        vec![Tab::Inspector, Tab::Scene, Tab::Terrain, Tab::Character],
    );
    let [_viewport, _bottom] = surface.split_below(
        center,
        0.7,
        vec![
            Tab::Content,
            Tab::Console,
            Tab::Problems,
            Tab::Profiler,
            Tab::Debugger,
        ],
    );
    dock
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GizmoKind {
    Translate,
    Rotate,
    Scale,
}

/// Which camera the viewport shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewCamera {
    /// The editor's free camera.
    Scene,
    /// The scene's first active camera, as the player would see it.
    Game,
}

/// Something to do once the user has agreed to discard unsaved changes.
#[derive(Debug, Clone, PartialEq)]
pub enum PendingAction {
    NewScene,
    OpenScene(PathBuf),
    /// Replace the open scene's contents with its autosave, as unsaved changes.
    RecoverAutosave(PathBuf),
    /// Open a graph file in the graph editor.
    OpenGraph(PathBuf),
    /// Open a graph file at a section, and center a node or restore a view.
    ShowGraphAt {
        path: PathBuf,
        section: ackee_engine::graph::Section,
        node: Option<ackee_engine::graph::NodeId>,
        view: Option<([f32; 2], f32)>,
    },
    Exit,
    /// Generate the entity's ragdoll file from its skeleton.
    GenerateRagdoll(Entity),
    /// Write an edited ragdoll asset for the entity (one undo step per `merge_key` run).
    EditRagdoll {
        entity: Entity,
        asset: ackee_engine::ragdoll::RagdollAsset,
        label: String,
        merge_key: Option<String>,
    },
    /// Start (or stop) the sandbox preview of the entity's ragdoll.
    PreviewRagdoll(Entity),
    /// Drop the selected bodies into place with two seconds of physics.
    SimulateSelection,
    /// Open the Character tab, on a `*.creator.ron` when one is named.
    OpenCreator(Option<PathBuf>),
    /// Show a model or a `*.character.ron` in the inspector's Model view, with a preview.
    OpenModel(PathBuf),
    /// Open a material file in the Material tab.
    OpenMaterial(PathBuf),
    /// Open a particles file in the Particles tab.
    OpenParticles(PathBuf),
    /// Open a sequence in the Sequencer tab.
    OpenSequence(PathBuf),
    /// Show an asset: its folder in the content browser, and itself in the inspector.
    ShowAsset(PathBuf),
    /// Bring a panel forward, opening it if it was closed.
    ShowTab(Tab),
    /// Show a node (or just a section) of a graph that is open in a tab.
    FocusGraphNode {
        tab: u32,
        section: ackee_engine::graph::Section,
        node: Option<ackee_engine::graph::NodeId>,
    },
    /// Open the graph that defines a component type, at one of its nodes.
    ShowGraphNode {
        /// The component type's name, as a breakpoint or a paused run has it.
        graph: String,
        section: ackee_engine::graph::Section,
        node: ackee_engine::graph::NodeId,
    },
}

impl PendingAction {
    /// Whether the action throws away the document, so unsaved changes are asked about.
    fn discards_document(&self) -> bool {
        matches!(
            self,
            Self::NewScene | Self::OpenScene(_) | Self::RecoverAutosave(_) | Self::Exit
        )
    }
}

/// A running ragdoll preview: the bone outlines of the entity's ragdoll after the time since
/// it started, re-simulated every frame for up to `PREVIEW_SECONDS`.
#[derive(Debug)]
pub struct RagdollPreview {
    pub entity: Entity,
    pub started: Instant,
    pub lines: Vec<ackee_editor_core::gizmos::GizmoLine>,
}

/// How long a ragdoll preview runs.
pub const PREVIEW_SECONDS: f32 = 3.0;

#[derive(Debug, Clone, PartialEq)]
pub enum Dialog {
    SaveAs(String),
    /// File > Open Project: the folder being typed, and why the last one would not do.
    OpenProject {
        folder: String,
        problem: Option<String>,
    },
    ConfirmDiscard(PendingAction),
    /// Closing a graph tab with unsaved changes.
    CloseGraph(u32),
    ProjectSettings,
    /// The editor's own preferences.
    Preferences,
    About,
    /// Renaming an asset in the content browser: which, and the name being typed.
    RenameAsset {
        path: PathBuf,
        name: String,
    },
    /// Deleting an asset: which, and what refers to it (files, and entities of the open scene).
    DeleteAsset {
        path: PathBuf,
        files: Vec<PathBuf>,
        in_scene: usize,
    },
    /// What refers to an asset.
    AssetReferences {
        path: PathBuf,
        files: Vec<PathBuf>,
        in_scene: usize,
    },
    /// The reference viewer (Phase 73c): an asset, and how many steps to follow each way.
    ReferenceViewer {
        path: PathBuf,
        depth: usize,
    },
    /// The size map under an asset or a level (Phase 73c).
    SizeMap {
        path: PathBuf,
    },
    /// One property set on the selected assets (Phase 73c).
    BulkEdit(crate::asset_db::BulkEditState),
    /// What "Find Unused" found.
    UnusedAssets {
        paths: Vec<String>,
    },
    /// Adding the selection to a collection, and the collection's name being typed.
    AddToCollection {
        paths: Vec<PathBuf>,
        name: String,
    },
}

/// Where a client world's view is drawn, measured while drawing the UI, and its texture.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ClientView {
    /// Size in physical pixels.
    pub pixels: Option<[u32; 2]>,
    /// Rectangle in window pixels: left, top, width, height.
    pub rect: Option<[f32; 4]>,
    pub texture: Option<egui::TextureId>,
}

/// Something the editor told the user: what the status bar showed, kept for the bell.
#[derive(Debug, Clone)]
pub struct Notice {
    pub message: String,
    pub error: bool,
    pub at: Instant,
}

/// How many notices the bell remembers.
const NOTICE_HISTORY: usize = 100;

/// UI state that isn't part of the editor model.
pub struct UiState {
    pub gizmo: transform_gizmo_egui::Gizmo,
    pub gizmo_kind: GizmoKind,
    pub gizmo_local: bool,
    pub snapping: bool,
    /// How far the transform tools step while snapping.
    pub snap: crate::level::SnapSettings,
    /// Moving with the gizmo puts the selection on the surface under the cursor (and turns
    /// it to the surface's normal with `align_to_surface`).
    pub surface_snap: bool,
    pub align_to_surface: bool,
    /// The measuring tool: on, and what it last measured.
    pub measure: crate::viewport::Measure,
    /// Where the gizmo sits for a selection.
    pub pivot: crate::level::PivotMode,
    /// A pivot set with "Set Pivot Here", for the selection it was set for.
    pub pivot_here: Option<(Vec<Entity>, ackee_engine::core::math::Vec3)>,
    /// The Material tab's file, its edits and its preview.
    pub material: crate::material::MaterialPanel,
    /// The Particles tab's emitter, its edits and its preview.
    pub particles: crate::particles::ParticlePanel,
    /// The Sequencer tab's sequence, its playhead and its scrub.
    pub sequencer: crate::sequencer::SequencePanel,
    /// The Audio panel's scrubber and question (Phase 83a).
    pub audio: crate::audio::AudioPanel,
    /// The Animation panel's views (Phase 80).
    pub animation: crate::animation::AnimationPanel,
    /// The Place Actors panel's search, and the presets placed lately.
    pub place_search: String,
    pub recent_presets: Vec<ackee_editor_core::Preset>,
    /// What the scene view draws over the scene.
    pub show: crate::viewport::ShowFlags,
    /// The language the game plays in from the Show menu (Phase 70f): a locale of the
    /// project's, or the pseudo-locale to find text that is cut short; `None` plays in the
    /// game's own.
    pub language_preview: Option<String>,
    /// The locale the played game chose, put back when the preview is turned off.
    pub language_before: Option<String>,
    /// The device the Game view plays inside (Phase 100A18), from the Show menu; `None` plays
    /// in the whole view as the desktop does.
    pub device_preview: Option<ackee_editor_core::device_preview::DevicePreview>,
    /// The mouse as a finger while the device preview is on.
    pub touch_sim: ackee_editor_core::device_preview::TouchSim,
    /// Whether the editor put the preview's `Device` into the played world, so turning the
    /// preview off takes it out again.
    pub device_inserted: bool,
    /// The project's editor preferences (`.ackee/editor.ron`), and whether their window
    /// shows the keyboard page.
    pub prefs: crate::prefs::Preferences,
    pub prefs_keyboard: bool,
    /// When the scene was last autosaved (or the editor opened).
    pub last_autosave: Instant,
    /// The entity the scene view is piloting: it moves with the view.
    pub pilot: Option<Entity>,
    /// A gizmo drag is in progress (it started this frame or earlier).
    pub gizmo_dragging: bool,
    /// Where a rectangle selection in the scene view started, in points.
    pub marquee: Option<egui::Pos2>,
    /// Where the scene view's context menu was opened: the point in the scene under the
    /// cursor, for Paste Here and creating entities there.
    pub context_point: Option<ackee_engine::core::math::Vec3>,
    /// The last entities copied or cut, for the menus' Paste (the keyboard pastes what the
    /// system clipboard holds).
    pub clipboard: Option<String>,
    /// Text for the system clipboard, written at the start of the next frame.
    pub to_system_clipboard: Option<String>,
    pub view: ViewCamera,
    /// What the view shows: the lit scene or a renderer debug view.
    pub debug_view: ackee_engine::render::DebugView,
    /// A G-buffer channel in place of the lit scene, in a view drawn deferred (ADR 0069).
    pub gbuffer_view: ackee_engine::render::GBufferView,
    /// The scene view draws the scene's edges instead of rendering it.
    pub wireframe: bool,
    /// How the scene view is split, and its extra views.
    pub layout: crate::viewport::ViewLayout,
    pub panes: [crate::viewport::Pane; 3],
    /// Draw collider shapes, joints and contacts over the view.
    pub physics_debug: bool,
    /// Draw the baked navigation (Show > Navigation).
    pub nav_overlay: bool,
    /// Which agent type's navigation the overlay draws.
    pub nav_agent: usize,
    /// Draw the rooms and portals, and which rooms the last frame reached (Show > Rooms).
    pub rooms_overlay: bool,
    /// Draw the weather map over the ground: what falls where, the volumes, the storm cells and
    /// their tracks (Show > Weather Map, Phase 53h).
    pub weather_overlay: bool,
    /// How many hours ahead the forecast timeline lays out, and where its scrubber is.
    pub forecast_span: f64,
    pub forecast_hours: f64,
    /// Whether the scene view culls by rooms and portals, as the game does (Show > Room
    /// Culling). On by default, so what the view draws is what the game draws.
    pub room_culling: bool,
    /// A navigation bake in progress.
    pub nav_bake: Option<ackee_editor_core::navigation::NavBakeJob>,
    /// The scale tool resizes the selection's collider shape instead of the entity.
    pub collider_handles: bool,
    pub ragdoll_preview: Option<RagdollPreview>,
    /// The ragdoll panel's copy of the selection's asset file: entity, file, asset.
    pub ragdoll_panel: Option<(Entity, PathBuf, ackee_engine::ragdoll::RagdollAsset)>,
    /// The terrain panel's brush and forms; brushes paint in the viewport while it's on.
    pub terrain: crate::terrain::TerrainPanel,
    /// The Procedural panel's open graph and selection (Phase 79c).
    pub procedural: crate::procedural::ProceduralPanel,
    /// The Tiles panel's tool and palette; its tools paint in the viewport while it's on.
    pub tiles: crate::tiles::TilesPanel,
    /// The Level Design panel's tools (Phase 78); they paint and scatter in the viewport.
    pub level_design: crate::level_design::LevelDesignPanel,
    /// The UI Designer's open layout and preview (Phase 82b).
    pub ui_designer: crate::ui_designer::UiDesignerPanel,
    /// The World panel's minimap, bookmarks and foliage brush (Phase 77).
    pub world: crate::world_panel::WorldPanel,
    /// The water tools in the viewport: dragging an outline's handles, painting flow.
    pub water: crate::water::WaterTool,
    /// The Character tab's creator session and its fields.
    pub character: crate::character::CharacterPanel,
    /// The inspector's Model section: the inspection it is showing and the preview's forms.
    pub model: crate::model::ModelPanel,
    /// Seconds a weather change made in Scene Settings takes to arrive while playing.
    pub weather_transition: f32,
    /// When the weather card was last on screen, which is when the viewport draws the day's
    /// arc.
    ///
    /// A timestamp rather than a flag because the panels are drawn in whatever order the dock
    /// puts them in: a flag set by the card and cleared by the frame would be read by the
    /// viewport before or after it was set depending on the layout, and would flicker or
    /// never show at all. "The card was there a moment ago" is the question worth asking, and
    /// it answers itself when the tab goes away.
    pub weather_shown: Option<Instant>,
    /// The viewport's size in physical pixels, measured while drawing the UI.
    pub viewport_pixels: Option<[u32; 2]>,
    /// The device preview draws the game at the device's own pixel size, whatever the view's,
    /// for a store screenshot (`--store`, Phase 100A26).
    pub device_pixels: bool,
    /// The viewport's rectangle in window pixels: left, top, width, height.
    pub viewport_rect: Option<[f32; 4]>,
    pub viewport_texture: Option<egui::TextureId>,
    /// Networked play: the client worlds' views.
    pub client_views: Vec<ClientView>,
    /// Keyboard input goes to the game (play mode, after clicking the viewport).
    pub game_has_focus: bool,
    pub navigation: Option<crate::viewport::Navigation>,
    pub content_dir: Option<PathBuf>,
    pub content_listing: Option<(PathBuf, Instant, Vec<AssetEntry>)>,
    /// The asset directory's folders, for the content browser's tree: depth, path and name.
    pub content_tree: Option<(Instant, Vec<crate::content::Folder>)>,
    /// Thumbnails of the textures, models and materials the content browser has shown.
    pub thumbnails: crate::thumbnails::Thumbnails,
    /// Where the content browser was drawn last frame, for files dropped on it.
    pub content_rect: Option<egui::Rect>,
    /// The import dialog, while it is open.
    pub import: Option<crate::import::ImportDialog>,
    /// Files dropped on the window, waiting to learn where.
    pub pending_drop: Option<crate::import::PendingDrop>,
    /// The warnings of the imports made this session, with the asset each is about, for the
    /// Problems panel.
    pub import_warnings: Vec<(PathBuf, String)>,
    /// The GPU features the renderer draws without and why ([`Renderer::features_off`]),
    /// asked once, the first time the Problems panel is shown.
    pub gpu_features_off: Option<Vec<(&'static str, String)>>,
    /// The asset clicked in the content browser, which the inspector shows while the entity
    /// selection stays what it was then.
    pub asset_selection: Option<(PathBuf, Option<Entity>)>,
    /// The asset inspector's and the Preview tab's state.
    pub asset: crate::asset::AssetPanel,
    /// The Library tab's searches, results and downloads.
    pub library: crate::library::LibraryPanel,
    /// The Templates & Samples panel (Phase 91c).
    pub help: crate::help::HelpPanel,
    /// A scene was saved: the next frame the scene view renders becomes the project's picture
    /// for the launcher (Phase 93h).
    pub project_picture_due: bool,
    /// That picture, while it is being scaled, encoded and written.
    pub project_picture: crate::project_picture::PictureJob,
    /// File > Recent Projects, as the launcher's list last read, and when: the menu draws
    /// every frame it is open, and the list is a file.
    pub recent_projects: Option<(Instant, Vec<crate::launcher::RecentProject>)>,
    /// The Sky card's draft of the scene's sky asset, and the presets' thumbnails.
    pub sky: crate::sky::SkyPanel,
    /// The editor is being drawn into a picture, without a window ([`crate::screenshot`]).
    /// What a panel hands to a thread and shows when it arrives is waited for instead, so
    /// the picture is the same picture every time it is taken.
    pub offscreen: bool,
    /// Open the toolbar's Graphics menu on the next frame (a command, a picture of it).
    pub open_graphics_menu: bool,
    /// A tab to scroll into view in its dock's tab bar, once its button has been laid out:
    /// one just opened lands at the bar's end, which can be past its edge.
    pub reveal_tab: Option<Tab>,
    /// How far that tab's bar has to scroll to show it, measured as it was drawn.
    reveal_scroll: Option<(Tab, f32)>,
    pub hierarchy_filter: String,
    /// The primary selection the hierarchy last scrolled to: when the selection changes
    /// (a click in the scene view), the hierarchy opens the entity's parents and shows it.
    pub hierarchy_follow: Option<Entity>,
    /// A row the hierarchy is scrolling into sight, and how many more frames it tries (the
    /// list's height is only known once it has been laid out).
    pub hierarchy_scroll: Option<(Entity, u8)>,
    pub renaming: Option<(Entity, String)>,
    /// Hierarchy rows whose children are hidden.
    pub collapsed: std::collections::HashSet<Entity>,
    /// The inspector's name field while it is being edited.
    pub name_buffer: Option<(Entity, String)>,
    /// An action requested by a panel, run after the frame's UI.
    pub pending: Option<PendingAction>,
    pub console_filter: String,
    /// Which severities the console shows, indexed by `theme::Severity::index`.
    pub console_levels: [bool; 4],
    /// The console folds runs of the same line into one with a count.
    pub console_collapse: bool,
    /// The content browser lists only this kind of asset (and folders).
    pub content_kind: Option<ackee_editor_core::assets::AssetKind>,
    /// The content browser's search: what was typed, and the last results (for the query
    /// and the folder they were found in, and when).
    pub content_search: String,
    pub content_results: Option<(String, PathBuf, Instant, Vec<AssetEntry>)>,
    /// The assets ctrl-clicked in the content browser, for editing many at once (Phase 73c).
    pub content_selected: std::collections::BTreeSet<PathBuf>,
    /// The content browser lists only assets with this tag, or this licence (Phase 73c).
    pub content_tag: Option<String>,
    pub content_licence: Option<String>,
    /// The collection the content browser shows instead of a folder (Phase 73c).
    pub content_collection: Option<String>,
    /// The command palette, while it is open.
    pub palette: Option<crate::palette::Palette>,
    /// A graph was stopped at a breakpoint last frame (so the debugger comes forward once).
    pub graph_was_paused: bool,
    /// Ranges of undo step ids recorded while an assistant had the editor.
    pub assistant_edits: Vec<std::ops::Range<u64>>,
    pub log: LogBuffer,
    pub build: Option<BuildJob>,
    /// The running (or last) job is `ackee package` rather than `ackee build`.
    pub packaging: bool,
    /// Play on Device (Phase 100A8): `ackee run --device` building, installing and running
    /// the game on an iPhone, an iPad or the Simulator, its log streaming into the console.
    pub device_run: Option<BuildJob>,
    /// `ackee devices` listing what Play on Device can reach, and what it last found.
    pub device_scan: Option<ackee_editor_core::build::DeviceScan>,
    pub devices: Option<Result<Vec<ackee_editor_core::build::DeviceEntry>, String>>,
    /// Light baking in progress.
    pub bake: Option<BakeJob>,
    /// Bake Lighting traces on the GPU rather than the CPU (off by default: the CPU's bakes
    /// are the same bytes on every machine).
    pub bake_on_gpu: bool,
    pub dialog: Option<Dialog>,
    /// Graphs open in the graph editor.
    pub graphs: crate::graph::GraphTabs,
    /// The Find in Graphs panel's search.
    pub graph_find: crate::graph_find::FindState,
    /// The debugger panel's text fields.
    pub debugger: crate::debugger::DebuggerState,
    /// The graph tabs last written to the user file (`None` until the ones it lists were
    /// reopened at start).
    pub open_graphs: Option<Vec<String>>,
    pub notice: Option<(String, bool, Instant)>,
    /// Every notice, oldest first: the status bar forgets one after six seconds, this doesn't.
    pub notices: Vec<Notice>,
    /// Notices since the bell was last opened.
    pub unread: usize,
    pub frame_time: Duration,
    pub exit: bool,
}

impl std::fmt::Debug for UiState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UiState")
            .field("gizmo_kind", &self.gizmo_kind)
            .field("view", &self.view)
            .field("dialog", &self.dialog)
            .finish_non_exhaustive()
    }
}

impl UiState {
    pub fn notify(&mut self, message: impl Into<String>) {
        self.push_notice(message.into(), false);
    }

    pub fn error(&mut self, message: impl Into<String>) {
        let message = message.into();
        ackee_engine::core::log::error!("{message}");
        self.push_notice(message, true);
    }

    /// Shows a notice in the status bar and keeps it for the bell.
    pub fn push_notice(&mut self, message: String, error: bool) {
        let at = Instant::now();
        self.notice = Some((message.clone(), error, at));
        self.notices.push(Notice { message, error, at });
        if self.notices.len() > NOTICE_HISTORY {
            self.notices.remove(0);
        }
        self.unread += 1;
    }

    /// Whether the undo step with this id was an attached assistant's doing.
    pub fn assistant_made(&self, id: u64) -> bool {
        self.assistant_edits.iter().any(|range| range.contains(&id))
    }

    /// Reports the error of a fallible editor action, if any.
    pub fn report<T>(&mut self, result: Result<T, String>) -> Option<T> {
        match result {
            Ok(value) => Some(value),
            Err(message) => {
                self.error(message);
                None
            }
        }
    }
}

/// Where the editor lives while the window owns it.
///
/// It is an `Option` because an attached assistant borrows it: `EditorApp::serve_mcp` hands
/// it to the MCP session for one round of calls between frames and takes it straight back.
/// Everything else reaches it through `Deref`, so the field reads as an `Editor`.
#[derive(Debug)]
pub struct EditorSlot(Option<Editor>);

impl std::ops::Deref for EditorSlot {
    type Target = Editor;

    fn deref(&self) -> &Editor {
        self.0
            .as_ref()
            .expect("the editor is only ever lent out between frames")
    }
}

impl std::ops::DerefMut for EditorSlot {
    fn deref_mut(&mut self) -> &mut Editor {
        self.0
            .as_mut()
            .expect("the editor is only ever lent out between frames")
    }
}

impl EditorSlot {
    /// Takes the editor out for the caller to lend on.
    fn lend(&mut self) -> Option<Editor> {
        self.0.take()
    }

    fn give_back(&mut self, editor: Editor) {
        self.0 = Some(editor);
    }
}

/// An assistant attached over the Model Context Protocol (`ackee edit --mcp`).
struct Assistant {
    host: ackee_mcp::bridge::Host,
    server: ackee_mcp::Server,
    session: ackee_mcp::session::Shared,
    /// What the project and the command line allow, which the toggle narrows.
    granted: Vec<ackee_mcp::Permission>,
    editing: bool,
}

impl std::fmt::Debug for Assistant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Assistant")
            .field("host", &self.host)
            .finish()
    }
}

#[derive(Debug)]
pub struct EditorApp {
    pub editor: EditorSlot,
    pub dock: DockState<Tab>,
    pub ui: UiState,
    /// Set by `ackee edit --mcp`: a socket an assistant can attach to.
    assistant: Option<Assistant>,
    /// The Blender live link, while it listens.
    live_link: Option<ackee_editor_core::live_link::LiveLink>,
    /// `ackee edit --live-link` asked for it, whatever the preference says.
    live_link_forced: bool,
}

impl EditorApp {
    pub fn new(editor: Editor, log: LogBuffer) -> Self {
        let mut app = Self {
            editor: EditorSlot(Some(editor)),
            assistant: None,
            live_link: None,
            live_link_forced: false,
            dock: default_layout(),
            ui: UiState {
                gizmo: transform_gizmo_egui::Gizmo::default(),
                gizmo_kind: GizmoKind::Translate,
                gizmo_local: false,
                snapping: false,
                snap: Default::default(),
                pivot: Default::default(),
                pivot_here: None,
                surface_snap: false,
                align_to_surface: false,
                measure: Default::default(),
                material: Default::default(),
                particles: Default::default(),
                sequencer: Default::default(),
                audio: Default::default(),
                animation: Default::default(),
                place_search: String::new(),
                recent_presets: Vec::new(),
                show: Default::default(),
                language_preview: None,
                language_before: None,
                device_preview: None,
                touch_sim: Default::default(),
                device_inserted: false,
                prefs: Default::default(),
                prefs_keyboard: false,
                last_autosave: Instant::now(),
                pilot: None,
                gizmo_dragging: false,
                marquee: None,
                context_point: None,
                clipboard: None,
                to_system_clipboard: None,
                view: ViewCamera::Scene,
                debug_view: ackee_engine::render::DebugView::None,
                gbuffer_view: ackee_engine::render::GBufferView::None,
                wireframe: false,
                layout: Default::default(),
                panes: Default::default(),
                physics_debug: false,
                nav_overlay: false,
                nav_agent: 0,
                rooms_overlay: false,
                weather_overlay: false,
                forecast_span: 48.0,
                forecast_hours: 0.0,
                room_culling: true,
                nav_bake: None,
                collider_handles: false,
                ragdoll_preview: None,
                ragdoll_panel: None,
                terrain: Default::default(),
                procedural: Default::default(),
                tiles: Default::default(),
                level_design: Default::default(),
                ui_designer: Default::default(),
                world: Default::default(),
                water: Default::default(),
                character: Default::default(),
                model: Default::default(),
                weather_transition: crate::settings::DEFAULT_TRANSITION,
                weather_shown: None,
                viewport_pixels: None,
                device_pixels: false,
                viewport_rect: None,
                viewport_texture: None,
                client_views: Vec::new(),
                game_has_focus: false,
                navigation: None,
                content_dir: None,
                content_listing: None,
                content_tree: None,
                thumbnails: Default::default(),
                content_rect: None,
                import: None,
                pending_drop: None,
                import_warnings: Vec::new(),
                gpu_features_off: None,
                asset_selection: None,
                asset: Default::default(),
                library: Default::default(),
                help: Default::default(),
                project_picture_due: false,
                project_picture: Default::default(),
                recent_projects: None,
                sky: Default::default(),
                offscreen: false,
                open_graphics_menu: false,
                reveal_tab: None,
                reveal_scroll: None,
                hierarchy_filter: String::new(),
                hierarchy_follow: None,
                hierarchy_scroll: None,
                renaming: None,
                collapsed: Default::default(),
                name_buffer: None,
                pending: None,
                console_filter: String::new(),
                console_levels: [true; 4],
                console_collapse: true,
                content_kind: None,
                content_search: String::new(),
                content_results: None,
                content_selected: Default::default(),
                content_tag: None,
                content_licence: None,
                content_collection: None,
                palette: None,
                graph_was_paused: false,
                assistant_edits: Vec::new(),
                log,
                build: None,
                packaging: false,
                device_run: None,
                device_scan: None,
                devices: None,
                bake: None,
                bake_on_gpu: false,
                dialog: None,
                graphs: Default::default(),
                graph_find: Default::default(),
                debugger: Default::default(),
                open_graphs: None,
                notice: None,
                notices: Vec::new(),
                unread: 0,
                frame_time: Duration::ZERO,
                exit: false,
            },
        };
        app.load_layout();
        app.load_preferences();
        if let Some(autosave) = app.editor.newer_autosave() {
            app.ui.notify(format!(
                "{} has edits that were never saved: File > Recover Autosave brings them back",
                autosave.display()
            ));
        }
        app
    }

    /// Reads the project's editor preferences and puts them to use.
    fn load_preferences(&mut self) {
        if let Some(project) = self.editor.project() {
            self.ui.prefs = crate::prefs::Preferences::load(&project.dir);
            // Counting from launch: on as soon as the project's preferences say so (an
            // `--count-memory` run turned it on before anything loaded).
            if self.ui.prefs.count_memory {
                ackee_engine::core::memory::set_enabled(true);
            }
        }
        if let Some(scene) = self.editor.scene_path().map(std::path::Path::to_path_buf) {
            self.ui.prefs.opened(&scene);
        }
        self.apply_preferences();
    }

    /// Makes the preferences the snapping, the scene view and the camera's.
    pub fn apply_preferences(&mut self) {
        let prefs = &self.ui.prefs;
        self.ui.snap = prefs.snap;
        self.ui.snapping = prefs.snapping;
        self.ui.show = prefs.show;
        self.ui.layout = prefs.layout;
        self.editor.camera.speed = prefs.camera_speed;
        self.editor.camera.fov_y_degrees = prefs.camera_fov;
        self.sync_live_link();
    }

    /// Turns the live link on for this session, as `ackee edit --live-link` does, whatever
    /// the preference says. Returns the port it listens on.
    pub fn force_live_link(&mut self) -> Result<u16, String> {
        self.live_link_forced = true;
        self.sync_live_link();
        self.live_link_port()
            .ok_or_else(|| "the live link could not start; see the log".to_owned())
    }

    /// The port the live link listens on, while it does.
    pub fn live_link_port(&self) -> Option<u16> {
        self.live_link.as_ref().map(|link| link.port())
    }

    /// Starts or stops the live link to match the preference (or the command line). It needs
    /// a project, since the add-on finds it through the project's `.ackee/livelink.json`.
    fn sync_live_link(&mut self) {
        let wanted = self.ui.prefs.live_link || self.live_link_forced;
        match (wanted, self.live_link.is_some()) {
            (true, false) => {
                let Some(project) = self.editor.project().map(|p| p.dir.clone()) else {
                    if self.live_link_forced {
                        self.ui
                            .error("the live link needs a project: open the editor on one");
                    }
                    return;
                };
                match ackee_editor_core::live_link::LiveLink::start(&project) {
                    Ok(link) => self.live_link = Some(link),
                    Err(error) => self
                        .ui
                        .error(format!("cannot start the live link: {error}")),
                }
            }
            (false, true) => self.live_link = None,
            _ => {}
        }
    }

    /// Imports whatever the live link has received, between frames.
    fn poll_live_link(&mut self) {
        let Some(link) = self.live_link.as_mut() else {
            return;
        };
        for received in link.poll(&mut self.editor) {
            match received.result {
                Ok(done) => {
                    let verb = if done.reimported {
                        "Updated"
                    } else {
                        "Imported"
                    };
                    self.ui
                        .notify(format!("Live link: {verb} {}", done.model_reference));
                    for warning in done.warnings {
                        self.ui.import_warnings.push((done.model.clone(), warning));
                    }
                    self.ui.content_listing = None;
                    self.ui.content_tree = None;
                    if let Some(preview) = &mut self.ui.asset.preview {
                        preview.reload();
                    }
                }
                Err(error) => self
                    .ui
                    .error(format!("Live link: {} was refused: {error}", received.name)),
            }
        }
    }

    /// Takes what the toolbar and the view were last set to into the preferences and saves
    /// them with the project.
    pub fn save_preferences(&mut self) {
        let prefs = &mut self.ui.prefs;
        prefs.snap = self.ui.snap;
        prefs.snapping = self.ui.snapping;
        prefs.show = crate::viewport::ShowFlags {
            // Game view is a moment's look, not a way to start the editor.
            game_view: false,
            ..self.ui.show
        };
        prefs.camera_speed = self.editor.camera.speed;
        prefs.camera_fov = self.editor.camera.fov_y_degrees;
        prefs.layout = self.ui.layout;
        let Some(project) = self.editor.project() else {
            return;
        };
        if let Err(error) = prefs.save(&project.dir) {
            ackee_engine::core::log::warn!(%error, "cannot save the editor preferences");
        }
    }

    /// Writes an autosave when the preferences' interval has passed and there is something
    /// unsaved.
    fn autosave(&mut self) {
        let minutes = self.ui.prefs.autosave_minutes;
        if minutes == 0
            || self.ui.last_autosave.elapsed() < Duration::from_secs(u64::from(minutes) * 60)
        {
            return;
        }
        self.ui.last_autosave = Instant::now();
        match self.editor.write_autosave() {
            Ok(Some(path)) => {
                ackee_engine::core::log::info!(path = %path.display(), "autosaved the scene");
            }
            Ok(None) => {}
            Err(error) => self.ui.error(format!("autosave failed: {error}")),
        }
    }

    /// The window title for the current scene.
    pub fn title(&self) -> String {
        let project = self
            .editor
            .project()
            .map(|p| format!(" - {}", p.manifest.project.name))
            .unwrap_or_default();
        let state = match self.editor.state() {
            PlayState::Editing => "",
            PlayState::Playing => " [playing]",
            PlayState::Paused => " [paused]",
        };
        format!(
            "Ackee Editor - {}{project}{state}",
            self.editor.scene_title()
        )
    }

    /// The device preview, while the Game view shows it.
    pub fn device_preview(&self) -> Option<ackee_editor_core::device_preview::DevicePreview> {
        self.ui
            .device_preview
            .filter(|_| self.ui.view == ViewCamera::Game)
    }

    /// Tells the played world what the device preview shows (Phase 100A18): the screen's size,
    /// its safe area and orientation in a `Device`, and gesture distances in the device's
    /// points. Follows a lock the game set, logs the haptics it played, and takes the `Device`
    /// out and lifts the mouse's fingers when the preview is turned off or play stops.
    pub fn sync_device_preview(&mut self) {
        use ackee_platform::device::Device;
        let playing = !self.editor.is_editing();
        let Some(mut preview) = self.device_preview().filter(|_| playing) else {
            let lifted = self.ui.touch_sim.cancel();
            if let Some(input) = self.editor.game_input_mut() {
                for finger in lifted {
                    input.touch_event(finger.id, finger.phase, finger.position, None);
                }
            }
            if std::mem::take(&mut self.ui.device_inserted)
                && let Some(world) = self.editor.game_world_mut()
            {
                world.remove_resource::<Device>();
            }
            return;
        };
        let Some([width, height]) = self.ui.viewport_pixels else {
            return;
        };
        let pixels = [width as f32, height as f32];
        let Some(world) = self.editor.game_world_mut() else {
            return;
        };
        let haptics = match world.resource_mut::<Device>() {
            Some(device) => {
                preview.follow(device);
                device.take_haptics()
            }
            None => Vec::new(),
        };
        world.insert_resource(preview.device(pixels));
        if let Some(input) = world.resource_mut::<ackee_platform::Input>() {
            input.set_window_size(ackee_engine::core::math::Vec2::new(pixels[0], pixels[1]));
            let points = preview.profile().size(preview.orientation)[0];
            input.set_scale_factor(pixels[0] / points.max(1.0));
        }
        for (kind, intensity) in haptics {
            ackee_engine::core::log::info!("device preview: haptic {kind:?} at {intensity:.2}");
        }
        self.ui.device_preview = Some(preview);
        self.ui.device_inserted = true;
    }

    /// Whether keyboard and mouse events should reach the game.
    pub fn game_wants_input(&self) -> bool {
        self.ui.game_has_focus && self.editor.state() == PlayState::Playing
    }

    /// The window rectangle of the view that has the keyboard: the focused client's, or the
    /// main viewport.
    pub fn game_view_rect(&self) -> Option<[f32; 4]> {
        match self.editor.focused_play_client() {
            Some(index) => self.ui.client_views.get(index).and_then(|v| v.rect),
            None => self.ui.viewport_rect,
        }
    }

    /// Brings a panel forward, opening it where it is not in the layout.
    ///
    /// Only ever called from an action the user asked for (double-clicking a recipe, say),
    /// so the default layout — which the CI screenshots are taken of — is left alone.
    fn focus(&mut self, tab: Tab) {
        if self.dock.find_tab(&tab).is_none() {
            self.dock.push_to_focused_leaf(tab);
        }
        if let Some(found) = self.dock.find_tab(&tab) {
            let _ = self.dock.set_active_tab(found);
        }
        self.ui.reveal_tab = Some(tab);
    }

    /// Reopens the graph tabs the user file lists (once, at start), then keeps the list
    /// there current as tabs open and close.
    fn sync_open_graphs(&mut self) {
        let Some(project) = self.editor.project().map(|p| p.dir.clone()) else {
            return;
        };
        if self.ui.open_graphs.is_none() {
            let listed = self.editor.user_file().open_graphs;
            for graph in &listed {
                let path = project.join(graph);
                if path.is_file() {
                    let _ = self.open_graph(&path);
                }
            }
            self.ui.open_graphs = Some(listed);
            return;
        }
        let open: Vec<String> = self
            .ui
            .graphs
            .tabs
            .iter()
            .filter_map(|tab| tab.doc.path().strip_prefix(&project).ok())
            .map(|path| path.to_string_lossy().replace('\\', "/"))
            .collect();
        if self.ui.open_graphs.as_ref() != Some(&open) {
            let result = self
                .editor
                .update_user_file(|file| file.open_graphs.clone_from(&open));
            if let Err(error) = result {
                ackee_engine::core::log::warn!(%error, "cannot remember the open graphs");
            }
            self.ui.open_graphs = Some(open);
        }
    }

    /// Opens a graph file in a graph tab beside the viewport (or shows its tab) and returns
    /// the tab's id.
    pub fn open_graph(&mut self, path: &std::path::Path) -> Option<u32> {
        let result = self.ui.graphs.open(&self.editor, path);
        let id = self.ui.report(result)?;
        let tab = Tab::Graph(id);
        if self.dock.find_tab(&tab).is_none() {
            if let Some(viewport) = self.dock.find_tab(&Tab::Viewport) {
                self.dock.set_focused_node_and_surface(viewport.node_path());
            }
            self.dock.push_to_focused_leaf(tab);
        }
        if let Some(found) = self.dock.find_tab(&tab) {
            let _ = self.dock.set_active_tab(found);
            self.dock.set_focused_node_and_surface(found.node_path());
        }
        self.ui.reveal_tab = Some(tab);
        Some(id)
    }

    /// Opens the graph that defines the component type `graph` and centers `node`.
    fn show_graph_node(
        &mut self,
        graph: &str,
        section: ackee_engine::graph::Section,
        node: ackee_engine::graph::NodeId,
    ) {
        let open = self
            .ui
            .graphs
            .tab_of_type(graph)
            .map(|tab| tab.doc.path().to_path_buf());
        let path = open.or_else(|| {
            self.editor
                .graph_files()
                .into_iter()
                .map(|(_, path)| path)
                .find(|path| {
                    self.editor
                        .graph_type_name(path)
                        .is_some_and(|name| name == graph || name.rsplit('.').next() == Some(graph))
                })
        });
        let Some(path) = path else {
            self.ui
                .error(format!("no graph in the project defines `{graph}`"));
            return;
        };
        if let Some(id) = self.open_graph(&path)
            && let Some(tab) = self.ui.graphs.tab_mut(id)
        {
            tab.open_section(section);
            tab.selection = [node].into_iter().collect();
            tab.focus_node = Some(node);
        }
    }

    /// Brings the debugger forward when a graph stops at a breakpoint, opening it beside the
    /// console if it was closed.
    fn follow_graph_pause(&mut self) {
        let paused = self.editor.graph_pause().is_some();
        if paused && !self.ui.graph_was_paused {
            if self.dock.find_tab(&Tab::Debugger).is_none() {
                if let Some(console) = self.dock.find_tab(&Tab::Console) {
                    self.dock.set_focused_node_and_surface(console.node_path());
                }
                self.dock.push_to_focused_leaf(Tab::Debugger);
            }
            if let Some(found) = self.dock.find_tab(&Tab::Debugger) {
                let _ = self.dock.set_active_tab(found);
            }
        }
        self.ui.graph_was_paused = paused;
    }

    /// The graph tab the keyboard works in: the focused dock tab, when it's a graph.
    fn focused_graph(&mut self) -> Option<u32> {
        match self.dock.find_active_focused() {
            Some((_, Tab::Graph(id))) => Some(*id),
            _ => None,
        }
    }

    /// Opens a view per client world while networked play runs, and closes them after.
    fn sync_client_tabs(&mut self) {
        let clients = self.editor.play_clients();
        self.dock
            .retain_tabs(|tab| !matches!(tab, Tab::Client(i) if usize::from(*i) >= clients));
        self.ui.client_views.truncate(clients);
        let mut added = false;
        for index in 0..clients.min(usize::from(u8::MAX)) {
            let tab = Tab::Client(index as u8);
            if self.dock.find_tab(&tab).is_none() {
                if let Some(viewport) = self.dock.find_tab(&Tab::Viewport) {
                    self.dock.set_focused_node_and_surface(viewport.node_path());
                }
                self.dock.push_to_focused_leaf(tab);
                added = true;
            }
        }
        // New client views open beside the viewport, which stays in front.
        if added && let Some(viewport) = self.dock.find_tab(&Tab::Viewport) {
            let _ = self.dock.set_active_tab(viewport);
        }
    }

    /// Opens a socket an assistant can attach to with `ackee mcp --attach`, and writes
    /// `<project>/.ackee/mcp.json` so it knows where to find it.
    ///
    /// The server runs on this thread, between frames, so a call never sees a half-drawn
    /// frame and the window never waits for one.
    pub fn serve_mcp(&mut self, allow: Option<Vec<ackee_mcp::Permission>>) -> Result<u16, String> {
        let project = self
            .editor
            .project()
            .ok_or("no project is open, so there is nothing to serve")?;
        // `--allow` replaces `[mcp] allow`, which replaces the default.
        let allow = match allow {
            Some(allow) => allow,
            None => ackee_mcp::desc::parse_allowed(&project.manifest.mcp.allow_list())?,
        };
        let project = project.dir.clone();
        let session = ackee_mcp::Session::detached(&project)?.shared();
        let cancellations = std::sync::Arc::new(ackee_mcp::Cancellations::default());
        let host = ackee_mcp::bridge::Host::bind(&project, "editor", cancellations.clone())?;
        let port = host.endpoint().port;
        let mut server = ackee_mcp::Server::new(
            ackee_mcp::ServerInfo {
                instructions: format!(
                    "This server drives the Ackee Editor that is open on `{}`. Edits show in \
                     the History panel and undo with Ctrl+Z.",
                    project.display()
                ),
                ..Default::default()
            },
            // Replaced by the real one when a client connects.
            ackee_mcp::Outbox::new(Box::new(std::io::sink())),
            cancellations,
        );
        ackee_mcp::tools::add_all(&mut server, session.clone(), Some(self.ui.log.clone()));
        server.set_allowed(allow.clone());
        self.assistant = Some(Assistant {
            host,
            server,
            session,
            granted: allow,
            editing: true,
        });
        ackee_engine::core::log::info!(port, "an assistant can attach with `ackee mcp --attach`");
        Ok(port)
    }

    /// Whether an assistant is attached right now.
    pub fn assistant_attached(&self) -> bool {
        self.assistant
            .as_ref()
            .is_some_and(|assistant| assistant.host.is_connected())
    }

    /// Whether an attached assistant may change anything, or only look.
    pub fn assistant_editing(&self) -> bool {
        self.assistant
            .as_ref()
            .is_some_and(|assistant| assistant.editing)
    }

    /// Narrows an attached assistant to reading, or gives it back what the project allows.
    /// This is the editor's own switch: nothing a client sends can widen it.
    pub fn set_assistant_editing(&mut self, editing: bool) {
        let Some(assistant) = self.assistant.as_mut() else {
            return;
        };
        assistant.editing = editing;
        let allow = if editing {
            assistant.granted.clone()
        } else {
            vec![ackee_mcp::Permission::Read]
        };
        assistant.server.set_allowed(allow);
    }

    /// Answers whatever an attached assistant has asked, with the editor lent to it.
    fn poll_mcp(&mut self) {
        let Some(assistant) = self.assistant.as_mut() else {
            return;
        };
        let before = self.editor.history().next_id();
        let Some(editor) = self.editor.lend() else {
            return;
        };
        assistant.session.borrow_mut().lend(editor);
        assistant.host.poll(&mut assistant.server);
        if let Some(editor) = assistant.session.borrow_mut().reclaim() {
            self.editor.give_back(editor);
        }
        // Whatever was recorded while the assistant had the editor is its doing; the History
        // panel marks those steps.
        let after = self.editor.history().next_id();
        if after > before {
            match self.ui.assistant_edits.last_mut() {
                Some(last) if last.end == before => last.end = after,
                _ => self.ui.assistant_edits.push(before..after),
            }
        }
    }

    /// Advances the editor (gameplay while playing) and collects build output.
    pub fn update(&mut self, delta: Duration) {
        self.poll_mcp();
        self.poll_live_link();
        // Editor extensions reload when their library changes, as modules do (Phase 47e).
        let extension_lines = self.editor.poll_extensions();
        for line in extension_lines
            .into_iter()
            .chain(self.editor.take_extension_log())
        {
            ackee_engine::core::log::info!("{line}");
        }
        crate::library::finish_download(&mut self.editor, &mut self.ui);
        crate::source_control::finish_task(&mut self.editor, &mut self.ui);
        self.autosave();
        self.ui.frame_time = delta;
        self.editor.update(delta.min(Duration::from_millis(100)));
        // The sources imported models came from, a couple of times a second at most.
        let changes = self.editor.poll_source_changes();
        crate::asset::sources_changed(&mut self.editor, &mut self.ui, changes);
        // The asset database's file watcher (Phase 73b): the registry and the rules over what
        // changed on disk, every couple of seconds.
        if self.editor.poll_asset_db().is_some() {
            self.ui.content_listing = None;
        }
        self.poll_bake();
        self.poll_device_run();
        // Live point-graph volumes regenerate when their graph or box changes (Phase 79c).
        crate::procedural::tick(&mut self.editor, &mut self.ui);
        if let Some(job) = &mut self.ui.build {
            for event in job.poll() {
                match event {
                    BuildEvent::Line(line) => self.ui.log.push(format!("[build] {line}")),
                    BuildEvent::Finished(true) => {
                        let message = if self.ui.packaging {
                            "Packaged the game; see the console for its location"
                        } else {
                            "Build succeeded; the module reloads automatically"
                        };
                        self.ui.push_notice(message.into(), false);
                    }
                    BuildEvent::Finished(false) => {
                        let message = if self.ui.packaging {
                            "Packaging failed; see the console"
                        } else {
                            "Build failed; see the console"
                        };
                        self.ui.push_notice(message.into(), true);
                    }
                }
            }
        }
    }

    /// Fills the scene's light probe volumes from the dynamic probes as they stand, so the
    /// Downlevel tier sees the same light. Instant, where the path tracer takes seconds.
    pub fn bake_from_dynamic_gi(&mut self) {
        match self.editor.bake_from_dynamic_gi() {
            Ok(written) => self.ui.notify(format!(
                "Baked {} light probe volume{} from the dynamic probes",
                written.len(),
                if written.len() == 1 { "" } else { "s" }
            )),
            Err(error) => self.ui.notify(&error),
        }
    }

    /// Bakes the scene's navigation in the background and shows it.
    /// Fits the selected entity's room to what is under it (adding a room if it has none):
    /// a group becomes the room it holds.
    pub fn fit_room_to_children(&mut self) {
        let Some(entity) = self.editor.selection() else {
            self.ui
                .error("select the group to fit a room to".to_owned());
            return;
        };
        match self.editor.fit_room_to_children(entity, 0.0) {
            Ok(_) => self.ui.notify("Room fitted to the selection's children"),
            Err(error) => self.ui.error(format!("cannot fit a room: {error}")),
        }
    }

    pub fn bake_navigation(&mut self) {
        if self.ui.nav_bake.is_some() {
            return;
        }
        match self.editor.start_navigation_bake() {
            Ok(job) => {
                self.ui.nav_bake = Some(job);
                self.ui.notify("Baking navigation...");
            }
            Err(error) => self.ui.error(format!("cannot bake navigation: {error}")),
        }
    }

    fn poll_navigation_bake(&mut self) {
        let ready = self.ui.nav_bake.as_mut().is_some_and(|job| job.poll());
        if !ready {
            return;
        }
        let job = self.ui.nav_bake.take().expect("checked above");
        match self.editor.finish_navigation_bake(job) {
            Ok(summary) => {
                for (agent, polygons, tiles) in &summary.agents {
                    self.ui.log.push(format!(
                        "[nav] {agent}: {polygons} polygons in {tiles} tiles"
                    ));
                }
                self.ui.nav_overlay = true;
                self.ui
                    .notify(format!("Baked navigation in {:.0} ms", summary.millis));
            }
            Err(error) => self.ui.error(format!("navigation bake failed: {error}")),
        }
    }

    /// Bakes the scene's light probe volumes in the background.
    pub fn bake_lighting(&mut self) {
        if self.ui.bake.is_some() {
            return;
        }
        let device = match self.ui.bake_on_gpu {
            true => ackee_editor_core::bake::BakeDevice::Gpu,
            false => ackee_editor_core::bake::BakeDevice::Cpu,
        };
        self.ui.bake = Some(self.editor.bake_lighting_on(device));
        self.ui.notify(match device {
            ackee_editor_core::bake::BakeDevice::Gpu => "Baking lighting on the GPU...",
            ackee_editor_core::bake::BakeDevice::Cpu => "Baking lighting...",
        });
    }

    fn poll_bake(&mut self) {
        self.poll_navigation_bake();
        let Some(result) = self.ui.bake.as_mut().and_then(|job| job.poll().cloned()) else {
            return;
        };
        self.ui.bake = None;
        match result {
            Ok(lines) => {
                for line in lines {
                    self.ui.log.push(format!("[bake] {line}"));
                }
                self.editor.reload_light_probes();
                self.ui.notify("Baked lighting");
            }
            Err(error) => self.ui.error(format!("baking failed: {error}")),
        }
    }

    /// Draws the whole editor UI.
    pub fn ui(&mut self, ui: &mut egui::Ui, painter_texture: Option<egui::TextureId>) {
        self.ui.viewport_texture = painter_texture;
        if let Some(text) = self.ui.to_system_clipboard.take() {
            ui.ctx().copy_text(text);
        }
        self.sync_client_tabs();
        self.sync_open_graphs();
        self.follow_graph_pause();
        self.shortcuts(ui.ctx());
        crate::import::handle_drops(ui.ctx(), &mut self.editor, &mut self.ui);

        let window = ui.max_rect();
        let bar = |fill: egui::Color32, vertical: i8| {
            egui::Frame::new()
                .fill(fill)
                .inner_margin(egui::Margin::symmetric(10, vertical))
        };
        egui::Panel::top("ackee_menu")
            .frame(bar(theme::WINDOW, 4))
            .show(ui, |ui| {
                egui::MenuBar::new().ui(ui, |ui| self.menu_bar(ui));
            });
        egui::Panel::top("ackee_toolbar")
            .exact_size(40.0)
            .frame(bar(theme::PANEL, 0))
            .show(ui, |ui| self.toolbar(ui));
        egui::Panel::bottom("ackee_status")
            .exact_size(24.0)
            .frame(bar(theme::WINDOW, 0))
            .show(ui, |ui| self.status_bar(ui));

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                let mut viewer = Panels {
                    editor: &mut self.editor,
                    ui: &mut self.ui,
                };
                DockArea::new(&mut self.dock)
                    .style(theme::dock(ui.style()))
                    .show_close_buttons(true)
                    .show_leaf_close_all_buttons(false)
                    .show_leaf_collapse_buttons(false)
                    .show_inside(ui, &mut viewer);
            });
        // A tab that was asked to be shown and was drawn past its bar's edge: its bar is
        // scrolled by what it was short, and on the next frame it is in view.
        if let Some((tab, delta)) = self.ui.reveal_scroll.take()
            && let Some(found) = self.dock.find_tab(&tab)
            && let Ok(leaf) = self.dock.leaf_mut(found.node_path())
        {
            leaf.scroll += delta;
        }

        // While the game runs, the window wears the play color along its top edge.
        if !self.editor.is_editing() {
            ui.ctx()
                .layer_painter(egui::LayerId::new(
                    egui::Order::Foreground,
                    egui::Id::new("ackee_play_frame"),
                ))
                .rect_filled(
                    egui::Rect::from_min_size(window.min, egui::vec2(window.width(), 2.0)),
                    0.0,
                    theme::STOP,
                );
        }

        if let Some(action) = crate::palette::show(
            ui.ctx(),
            &mut self.ui.palette,
            &self.editor,
            &self.ui.prefs.keys,
        ) {
            self.run_palette(action);
        }

        if let Some(action) = self.ui.pending.take() {
            if action.discards_document() {
                self.guarded(action);
            } else {
                self.run_pending(action);
            }
        }
        self.advance_ragdoll_preview();
        self.dialogs(ui.ctx());
        crate::import::show(ui.ctx(), &mut self.editor, &mut self.ui);

        if !ui.ctx().input(|i| i.pointer.any_down()) {
            self.editor.end_interaction();
        }
    }

    /// Renders the scene into the renderer's target at the viewport's size.
    pub fn render_scene(&mut self) {
        let _scope = ackee_engine::core::profile::scope("render scene");
        // The material editor's preview, while its tab is open.
        if self.dock.find_tab(&Tab::Material).is_some() {
            let result = self.ui.material.render();
            if let Err(error) = result {
                self.ui
                    .error(format!("the material preview failed: {error}"));
            }
        }
        // The Preview tab's picture, while the tab is open.
        if self.dock.find_tab(&Tab::Preview).is_some()
            && let Err(error) = self.ui.asset.render_preview()
        {
            self.ui.error(format!("the asset preview failed: {error}"));
        }
        // One model or material thumbnail at a time, after the scene.
        self.ui.thumbnails.render_next(&self.editor);
        let game_view = self.ui.view == ViewCamera::Game && self.editor.has_game_camera();
        let scene_camera = (self.editor.camera.transform(), self.editor.camera.camera());
        let orthographic = self.editor.camera.render_orthographic();
        let editing = self.editor.is_editing();
        let physics_debug = self.ui.physics_debug;
        // The navigation overlay: the path tester is the path between the first two selected
        // entities, for the agent type chosen in the Show menu.
        let nav_path = match self.editor.selected().as_slice() {
            [a, b, ..] => self
                .editor
                .world_transform(*a)
                .zip(self.editor.world_transform(*b))
                .map(|(a, b)| (a.translation, b.translation)),
            _ => None,
        };
        let nav_overlay = self.ui.nav_overlay;
        let nav_agent = self.ui.nav_agent;
        let world = self.editor.world_mut();
        if ackee_engine::render::is_headless(world) {
            return;
        }
        // The game schedule streams terrain around game cameras while playing; the scene
        // camera isn't an entity, so terrain streams around it here.
        if editing || !game_view {
            ackee_engine::terrain_streaming::stream_terrain_with_views(
                world,
                &[scene_camera.0.translation],
            );
            ackee_engine::terrain_foliage::update_terrain_foliage_with_views(
                world,
                &[scene_camera.0.translation],
            );
            // And painted foliage, put up again as the brush changes its file (Phase 77f).
            ackee_engine::painted_foliage::update_painted_foliage(world);
        }
        world.insert_resource(ackee_engine::game::PhysicsDebugDraw {
            enabled: physics_debug,
            mode: ackee_engine::physics::PhysicsDebugMode {
                contacts: true,
                ..Default::default()
            },
            on_top: false,
        });
        world.insert_resource(ackee_engine::navigation::NavDebugDraw {
            enabled: nav_overlay,
            agent: nav_agent,
            path: nav_path,
        });
        if nav_overlay && editing {
            ackee_engine::navigation::draw_navigation_debug(world);
        }
        // Play mode's schedule draws them; while editing, bring physics up to date with the
        // scene (without simulating) and draw them here.
        if physics_debug && editing {
            if world.resource::<ackee_engine::physics::Physics>().is_some() {
                world.resource_scope::<ackee_engine::physics::Physics, _>(|world, physics| {
                    physics.sync(world);
                });
            }
            ackee_engine::game::draw_physics_debug(world);
        }
        let pixels = self.ui.viewport_pixels;
        let debug_view = self.ui.debug_view;
        let gbuffer_view = self.ui.gbuffer_view;
        // The project's `[render] pipeline` (ADR 0069), which the scene view's toggle and a game
        // camera go over.
        let project_pipeline = self.editor.project().and_then(|project| {
            ackee_engine::render::RenderPipeline::named(project.manifest.render.pipeline.name())
        });
        // A wireframe scene view is drawn by the editor, not rendered.
        if self.ui.wireframe && !game_view && self.editor.play_clients() == 0 {
            return;
        }
        // What the scene view hides stays hidden while editing; the game draws everything.
        let hidden = if editing {
            self.editor.hidden_entities()
        } else {
            Default::default()
        };
        let (rooms_overlay, room_culling) = (self.ui.rooms_overlay, self.ui.room_culling);
        // The colour-vision preview (Phase 59e) wins over a game's own setting while it is on;
        // off, editing shows the scene as it is and play shows what the game's setting asks.
        let vision_preview = match self.ui.show.color_vision {
            0 if editing => Some(ackee_engine::render::color_vision::ColorVision::Normal),
            0 => None,
            value => Some(
                ackee_engine::render::color_vision::ColorVision::from_setting(f64::from(value)),
            ),
        };
        // The Show menu's language (Phase 70f): the played game switches to it, and back to
        // its own when it is turned off.
        if !editing {
            let preview = self.ui.language_preview.clone();
            let world = self.editor.world_mut();
            let current = world
                .resource::<ackee_engine::strings::Strings>()
                .map(|s| s.locale.clone());
            match (preview, current) {
                (Some(wanted), Some(current)) if wanted != current => {
                    self.ui.language_before.get_or_insert(current);
                    ackee_engine::strings::set_locale(world, &wanted);
                }
                (None, Some(current)) => {
                    if let Some(before) = self.ui.language_before.take()
                        && before != current
                    {
                        ackee_engine::strings::set_locale(world, &before);
                    }
                }
                _ => {}
            }
        } else {
            self.ui.language_before = None;
        }
        let world = self.editor.world_mut();
        let result = world.resource_scope::<Renderer, _>(|world, renderer| {
            if let Some([width, height]) = pixels {
                renderer.resize(width, height);
            }
            // The rooms, green where the last frame reached them (ADR 0064).
            renderer.set_room_culling(room_culling);
            if rooms_overlay && !game_view {
                let report = renderer.room_report();
                renderer.draw_debug_lines(ackee_engine::render::rooms::debug_lines(world, &report));
            }
            renderer.set_hidden(hidden);
            if let Some(vision) = vision_preview {
                renderer.set_color_vision(vision.matrix(
                    ackee_engine::render::color_vision::VisionFilter::Simulate,
                    1.0,
                ));
            }
            renderer.set_orthographic(if game_view { None } else { orthographic });
            renderer.set_debug_view(debug_view);
            renderer.set_gbuffer_view(gbuffer_view);
            renderer.set_project_pipeline(project_pipeline);
            if game_view {
                renderer.render_world(world)
            } else {
                renderer.render_world_with_camera(world, Some(scene_camera))
            }
        });
        if let Err(error) = result {
            self.ui.error(format!("rendering failed: {error}"));
        } else if std::mem::take(&mut self.ui.project_picture_due) {
            // The scene was saved since the last frame: this one is its picture.
            self.keep_project_picture();
        }
        // Networked play: each client world renders its game camera into its own target.
        for index in 0..self.editor.play_clients() {
            let Some([width, height]) = self.ui.client_views.get(index).and_then(|v| v.pixels)
            else {
                continue;
            };
            let Some(world) = self.editor.play_client_world_mut(index) else {
                continue;
            };
            if ackee_engine::render::is_headless(world) {
                continue;
            }
            let result = world.resource_scope::<Renderer, _>(|world, renderer| {
                renderer.resize(width, height);
                renderer.render_world(world)
            });
            if let Err(error) = result {
                self.ui
                    .error(format!("rendering client {} failed: {error}", index + 1));
            }
        }
    }

    /// Refreshes the egui textures for the scene view and the client views after rendering.
    pub fn sync_viewport_texture(&mut self, painter: &mut UiPainter) -> Option<egui::TextureId> {
        let clients = self.editor.play_clients();
        painter.release_client_textures(clients);
        for index in 0..clients {
            let texture = self
                .editor
                .play_client_world(index)
                .and_then(|world| world.resource::<Renderer>())
                .and_then(|renderer| painter.client_texture(index, renderer));
            if let Some(view) = self.ui.client_views.get_mut(index) {
                view.texture = texture;
            }
        }
        self.ui.asset.preview_texture = self
            .ui
            .asset
            .preview
            .as_ref()
            .and_then(|preview| preview.renderer())
            .and_then(|renderer| painter.asset_texture(renderer));
        self.ui.material.texture = self
            .ui
            .material
            .preview
            .as_ref()
            .and_then(|preview| preview.renderer())
            .and_then(|renderer| painter.material_texture(renderer));
        let renderer = self.editor.world().resource::<Renderer>()?;
        painter.viewport_texture(renderer)
    }

    // ----- Actions shared by menus, toolbar and shortcuts ---------------------------------

    pub fn save(&mut self) {
        if self.editor.scene_path().is_none() {
            self.ui.dialog = Some(Dialog::SaveAs("level.ron".into()));
            return;
        }
        // A prefab being edited is saved by the same call, and is not the scene.
        let scene = self.editor.editing_prefab().is_none();
        if let Some(path) = self.ui.report(self.editor.save()) {
            self.ui.notify(format!("Saved {}", path.display()));
            self.ui.project_picture_due = scene;
        }
    }

    /// Keeps the scene view, as the frame just rendered left it, as the project's picture
    /// (`.ackee/thumbnail.png`, which the launcher shows on the project's card). Reading it
    /// back from the GPU happens here; the rest happens on a thread, so a save does not wait
    /// for a PNG. Nothing is kept without a project.
    fn keep_project_picture(&mut self) {
        let Some(dir) = self.editor.project().map(|project| project.dir.clone()) else {
            return;
        };
        let view = self
            .editor
            .world()
            .resource::<Renderer>()
            .map(Renderer::read_pixels);
        match view {
            Some(Ok(view)) => self.ui.project_picture.start(dir, view),
            Some(Err(error)) => {
                ackee_engine::core::log::warn!(%error, "the project's picture was not read back");
            }
            None => {}
        }
    }

    /// Waits for the project's picture, if one is being written, and returns its file. The
    /// editor does this as it closes; tests do it to read the file.
    pub fn finish_project_picture(&mut self) -> Option<PathBuf> {
        self.ui.project_picture.finish()
    }

    /// The projects File > Recent Projects lists: the launcher's list, read again no more
    /// than every two seconds while the menu is open.
    fn recent_projects(&mut self) -> Vec<crate::launcher::RecentProject> {
        const FRESH: Duration = Duration::from_secs(2);
        if let Some((read, projects)) = &self.ui.recent_projects
            && read.elapsed() < FRESH
        {
            return projects.clone();
        }
        let current = self.editor.project().map(|project| project.dir.clone());
        let projects = crate::launcher::recent_projects_now(current.as_deref());
        self.ui.recent_projects = Some((Instant::now(), projects.clone()));
        projects
    }

    /// Opens another project in an editor of its own, through `ackee edit`. The project in
    /// this window stays as it is.
    pub fn open_project(&mut self, dir: &std::path::Path) {
        match crate::launcher::edit(dir) {
            Ok(()) => self
                .ui
                .notify(format!("Opening {} in an editor of its own", dir.display())),
            Err(error) => self.ui.error(error),
        }
    }

    /// Runs `action`, first asking about unsaved changes.
    pub fn guarded(&mut self, action: PendingAction) {
        let graphs_dirty = action == PendingAction::Exit && self.ui.graphs.any_dirty();
        if self.editor.is_dirty() || graphs_dirty {
            self.ui.dialog = Some(Dialog::ConfirmDiscard(action));
        } else {
            self.run_pending(action);
        }
    }

    fn run_pending(&mut self, action: PendingAction) {
        match action {
            PendingAction::NewScene => {
                self.editor.new_scene();
                self.ui.content_dir = None;
            }
            PendingAction::OpenScene(path) => {
                let result = self.editor.open_scene(&path);
                if self.ui.report(result).is_some() {
                    self.ui.content_dir = None;
                    self.ui.prefs.opened(&path);
                    self.save_preferences();
                    self.ui.notify(format!("Opened {}", path.display()));
                    if self.editor.newer_autosave().is_some() {
                        self.ui.notify(
                            "This scene has an autosave with unsaved edits: File > Recover \
                             Autosave",
                        );
                    }
                }
            }
            PendingAction::RecoverAutosave(path) => {
                let result = self.editor.recover_autosave(&path);
                if self.ui.report(result).is_some() {
                    self.ui.notify("Recovered the autosave: save to keep it");
                }
            }
            PendingAction::Exit => {
                self.save_layout();
                self.save_preferences();
                self.ui.exit = true;
            }
            PendingAction::OpenGraph(path) => {
                let _ = self.open_graph(&path);
            }
            PendingAction::ShowGraphAt {
                path,
                section,
                node,
                view,
            } => {
                if let Some(id) = self.open_graph(&path)
                    && let Some(tab) = self.ui.graphs.tab_mut(id)
                {
                    if matches!(
                        section,
                        ackee_engine::graph::Section::EventGraph(_)
                            | ackee_engine::graph::Section::Function(_)
                            | ackee_engine::graph::Section::Macro(_)
                    ) {
                        tab.open_section(section);
                    }
                    if let Some((offset, zoom)) = view {
                        tab.view.offset = egui::vec2(offset[0], offset[1]);
                        tab.view.zoom = zoom;
                        tab.framed = true;
                    }
                    if let Some(node) = node {
                        tab.selection = [node].into_iter().collect();
                        tab.focus_node = Some(node);
                    }
                }
            }
            PendingAction::ShowGraphNode {
                graph,
                section,
                node,
            } => self.show_graph_node(&graph, section, node),
            PendingAction::ShowTab(tab) => self.show_tab(tab),
            PendingAction::FocusGraphNode { tab, section, node } => {
                self.show_tab(Tab::Graph(tab));
                if let Some(graph) = self.ui.graphs.tab_mut(tab)
                    && matches!(
                        section,
                        ackee_engine::graph::Section::EventGraph(_)
                            | ackee_engine::graph::Section::Function(_)
                            | ackee_engine::graph::Section::Macro(_)
                    )
                {
                    graph.open_section(section);
                    graph.selection = node.into_iter().collect();
                    graph.focus_node = node;
                }
            }
            PendingAction::GenerateRagdoll(entity) => {
                self.ui.ragdoll_panel = None;
                if let Some(path) = self.ui.report(self.editor.generate_ragdoll(entity)) {
                    self.ui.notify(format!("Generated {}", path.display()));
                }
            }
            PendingAction::EditRagdoll {
                entity,
                asset,
                label,
                merge_key,
            } => {
                self.ui.ragdoll_panel = None;
                let result = self
                    .editor
                    .edit_ragdoll_merged(entity, &label, merge_key, |target| *target = asset);
                self.ui.report(result);
            }
            PendingAction::PreviewRagdoll(entity) => {
                if self
                    .ui
                    .ragdoll_preview
                    .as_ref()
                    .is_some_and(|p| p.entity == entity)
                {
                    self.ui.ragdoll_preview = None;
                } else {
                    self.ui.ragdoll_preview = Some(RagdollPreview {
                        entity,
                        started: Instant::now(),
                        lines: Vec::new(),
                    });
                }
            }
            PendingAction::SimulateSelection => {
                if let Some(moved) = self.ui.report(self.editor.simulate_selection(2.0)) {
                    self.ui.notify(format!("Simulated 2 s: {moved} moved"));
                }
            }
            PendingAction::OpenCreator(path) => {
                self.ui.character.open(&self.editor, path.as_deref());
                self.focus(Tab::Character);
            }
            PendingAction::OpenMaterial(path) => {
                if self.ui.material.is_dirty() {
                    self.ui
                        .notify("The open material has unsaved changes: save or revert it first");
                } else {
                    let result = self.ui.material.open(&self.editor, &path);
                    if self.ui.report(result).is_some() {
                        self.show_tab(Tab::Material);
                    }
                }
            }
            PendingAction::OpenParticles(path) => {
                if self.ui.particles.is_dirty() {
                    self.ui.notify(
                        "The open particles have unsaved changes: save or revert them first",
                    );
                } else {
                    let result = self.ui.particles.open_file(&self.editor, &path);
                    if self.ui.report(result).is_some() {
                        self.show_tab(Tab::Particles);
                    }
                }
            }
            PendingAction::OpenSequence(path) => {
                let result = self.ui.sequencer.open(&mut self.editor, &path);
                if self.ui.report(result).is_some() {
                    self.show_tab(Tab::Sequencer);
                }
            }
            PendingAction::ShowAsset(path) => {
                self.ui.content_dir = path.parent().map(std::path::Path::to_path_buf);
                self.ui.content_listing = None;
                crate::asset::select(&self.editor, &mut self.ui, path);
                self.focus(Tab::Content);
                self.focus(Tab::Inspector);
            }
            PendingAction::OpenModel(path) => {
                let relative = path
                    .strip_prefix(self.editor.asset_root())
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                self.ui.model.forget();
                let result = self.editor.open_preview(&relative).map(|_| ());
                if self.ui.report(result).is_some() {
                    self.ui.notify(format!("Previewing {relative}"));
                }
                self.focus(Tab::Inspector);
            }
        }
    }

    /// Re-simulates the running ragdoll preview for the time since it started, and ends it
    /// after [`PREVIEW_SECONDS`] or when the entity is no longer selected.
    fn advance_ragdoll_preview(&mut self) {
        let Some(preview) = &self.ui.ragdoll_preview else {
            return;
        };
        let elapsed = preview.started.elapsed().as_secs_f32();
        let entity = preview.entity;
        if elapsed > PREVIEW_SECONDS
            || !self.editor.is_selected(entity)
            || !self.editor.is_editing()
        {
            self.ui.ragdoll_preview = None;
            return;
        }
        match self.editor.ragdoll_preview_lines(entity, elapsed) {
            Ok(lines) => {
                if let Some(preview) = &mut self.ui.ragdoll_preview {
                    preview.lines = lines;
                }
            }
            Err(error) => {
                self.ui.ragdoll_preview = None;
                self.ui.error(error);
            }
        }
    }

    pub fn toggle_play(&mut self) {
        match self.editor.state() {
            PlayState::Editing => {
                self.editor.play();
                self.ui.view = ViewCamera::Game;
                self.ui.game_has_focus = true;
                self.sync_client_tabs();
            }
            _ => {
                self.editor.stop();
                self.ui.view = ViewCamera::Scene;
                self.ui.game_has_focus = false;
            }
        }
    }

    pub fn build_module(&mut self) {
        self.start_job(false);
    }

    /// Packages the game (`ackee package`) in the background.
    pub fn package_game(&mut self) {
        self.start_job(true);
    }

    /// Play on Device: `ackee run --device` on the device with this UDID, or on the one
    /// connected device (else the one booted simulator) for `None`.
    pub fn play_on_device(&mut self, device: Option<&str>) {
        let Some(project) = self.editor.project() else {
            self.ui.error("open a project to play it on a device");
            return;
        };
        let Some(ackee) = ackee_editor_core::build::ackee_executable() else {
            self.ui.error("the `ackee` tool was not found next to the editor; build it with `cargo build -p ackee_cli`");
            return;
        };
        if let Some(run) = &self.ui.device_run {
            run.stop();
        }
        let dir = project.dir.clone();
        match BuildJob::run_on_device(&ackee, &dir, device) {
            Ok(job) => {
                self.ui.log.push(format!(
                    "[device] ackee run {} --device{}",
                    dir.display(),
                    device.map(|udid| format!("={udid}")).unwrap_or_default()
                ));
                self.ui.device_run = Some(job);
                self.ui
                    .notify("Building for the device; the console follows the run");
            }
            Err(error) => self
                .ui
                .error(format!("cannot start `ackee run --device`: {error}")),
        }
    }

    /// Stops the run on the device: the launch ends, and the game with it.
    pub fn stop_on_device(&mut self) {
        if let Some(run) = &self.ui.device_run {
            run.stop();
            self.ui.log.push("[device] stopped".to_owned());
        }
    }

    fn device_running(&self) -> bool {
        self.ui
            .device_run
            .as_ref()
            .is_some_and(|run| run.result().is_none())
    }

    /// Lists the devices again, in the background.
    fn scan_devices(&mut self) {
        if let Some(ackee) = ackee_editor_core::build::ackee_executable() {
            self.ui.device_scan = Some(ackee_editor_core::build::DeviceScan::start(&ackee));
        } else {
            self.ui.devices = Some(Err(
                "the `ackee` tool was not found next to the editor".into()
            ));
        }
    }

    fn poll_device_run(&mut self) {
        if let Some(scan) = &self.ui.device_scan
            && let Some(found) = scan.poll()
        {
            self.ui.devices = Some(found);
            self.ui.device_scan = None;
        }
        let Some(run) = &mut self.ui.device_run else {
            return;
        };
        for event in run.poll() {
            match event {
                BuildEvent::Line(line) => {
                    if line.starts_with("ackee: the game is up") {
                        self.ui
                            .push_notice("The game is running on the device".into(), false);
                    }
                    self.ui.log.push(format!("[device] {line}"));
                }
                BuildEvent::Finished(true) => {
                    self.ui
                        .push_notice("The run on the device ended".into(), false);
                }
                BuildEvent::Finished(false) => {
                    self.ui.push_notice(
                        "The run on the device stopped; see the console".into(),
                        true,
                    );
                }
            }
        }
    }

    /// The Project menu's Play on Device: the devices `ackee devices` found, each a run.
    fn device_menu(&mut self, ui: &mut egui::Ui) {
        if self.ui.devices.is_none() && self.ui.device_scan.is_none() {
            self.scan_devices();
        }
        let running = self.device_running();
        let has_project = self.editor.project().is_some();
        if running && ui.button("Stop on Device").clicked() {
            self.stop_on_device();
            ui.close();
        }
        if ui
            .add_enabled(
                has_project,
                egui::Button::new("Play on the Connected Device"),
            )
            .on_hover_text("The one connected iPhone or iPad, or else the one booted simulator")
            .clicked()
        {
            self.play_on_device(None);
            ui.close();
        }
        ui.separator();
        let mut chosen = None;
        match &self.ui.devices {
            None => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Looking for devices...");
                });
            }
            Some(Err(error)) => {
                ui.label(RichText::new(error).color(theme::TEXT_TERTIARY));
            }
            Some(Ok(devices)) if devices.is_empty() => {
                ui.label("No iPhone, iPad or simulator was found");
            }
            Some(Ok(devices)) => {
                for device in devices {
                    let button = egui::Button::new(device.label());
                    if ui
                        .add_enabled(has_project && device.can_run(), button)
                        .on_hover_text(format!("{} ({})", device.model, device.udid))
                        .clicked()
                    {
                        chosen = Some(device.udid.clone());
                    }
                }
            }
        }
        if let Some(udid) = chosen {
            self.play_on_device(Some(&udid));
            ui.close();
        }
        ui.separator();
        if ui
            .add_enabled(
                self.ui.device_scan.is_none(),
                egui::Button::new("Look Again"),
            )
            .clicked()
        {
            self.scan_devices();
        }
    }

    fn start_job(&mut self, package: bool) {
        let Some(project) = self.editor.project() else {
            self.ui
                .error("open a project (--project) to build its module");
            return;
        };
        let Some(ackee) = ackee_editor_core::build::ackee_executable() else {
            self.ui.error("the `ackee` tool was not found next to the editor; build it with `cargo build -p ackee_cli`");
            return;
        };
        let dir = project.dir.clone();
        let (job, command) = if package {
            (BuildJob::package_project(&ackee, &dir), "package")
        } else {
            (BuildJob::build_project(&ackee, &dir), "build")
        };
        match job {
            Ok(job) => {
                self.ui
                    .log
                    .push(format!("[build] ackee {command} {}", dir.display()));
                self.ui.build = Some(job);
                self.ui.packaging = package;
                self.ui.notify(if package {
                    "Packaging..."
                } else {
                    "Building..."
                });
            }
            Err(error) => self
                .ui
                .error(format!("cannot start `ackee {command}`: {error}")),
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        let command = |key| KeyboardShortcut::new(Modifiers::COMMAND, key);
        let command_shift = |key| KeyboardShortcut::new(Modifiers::COMMAND | Modifiers::SHIFT, key);
        let pressed = |shortcut: KeyboardShortcut| ctx.input_mut(|i| i.consume_shortcut(&shortcut));

        // A key being given to a command in the preferences goes there, not here.
        if crate::prefs::capturing(ctx) {
            return;
        }
        // The palette opens from anywhere, a graph tab included.
        if pressed(command(Key::K)) {
            self.toggle_palette();
        }

        // In a graph tab, saving and undo work on the graph; its canvas handles the rest.
        if let Some(id) = self.focused_graph() {
            if pressed(command(Key::S)) {
                let result = self.ui.graphs.save(&self.editor, id);
                self.ui.report(result);
            }
            if let Some(tab) = self.ui.graphs.tab_mut(id) {
                if pressed(command_shift(Key::Z)) || pressed(command(Key::Y)) {
                    tab.doc.redo();
                }
                if pressed(command(Key::Z)) {
                    tab.doc.undo();
                }
            }
            if pressed(command(Key::P)) {
                self.toggle_play();
            }
            return;
        }

        // The keymap: the user's shortcuts over the defaults, more modifiers first.
        let bindings = crate::keymap::bindings(&self.ui.prefs.keys);
        let fire = |binding: crate::keymap::Binding| {
            ctx.input_mut(|i| i.consume_key(binding.modifiers(), binding.key))
        };
        // Ctrl+Shift+Z redoes as well as the Redo shortcut, as it does everywhere.
        if pressed(command_shift(Key::Z)) {
            let result = self.editor.redo();
            self.ui.report(result);
        }
        for &(command, binding) in &bindings {
            if crate::keymap::works_while_typing(command) && fire(binding) {
                self.run_palette(crate::palette::Action::Run(command));
            }
        }

        // Esc gives the keyboard back from the game first; only then does it deselect.
        let game_had_focus = self.game_wants_input();
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.ui.game_has_focus = false;
        }
        if ctx.egui_wants_keyboard_input()
            || self.game_wants_input()
            || ctx.input(|i| i.pointer.secondary_down())
        {
            return;
        }
        // The clipboard: egui turns Ctrl+C, Ctrl+X and Ctrl+V into events of their own, so
        // while those are the shortcuts the events are what count.
        use crate::palette::Command;
        let keys = &self.ui.prefs.keys;
        let default = |command: Command, text: &str| {
            crate::keymap::binding(keys, command) == crate::keymap::Binding::parse(text)
        };
        let clipboard_events = [
            default(Command::Copy, "Ctrl+C"),
            default(Command::Cut, "Ctrl+X"),
            default(Command::Paste, "Ctrl+V"),
        ];
        let (copied, cut, pasted) = ctx.input(|i| {
            (
                i.events.iter().any(|e| matches!(e, egui::Event::Copy)),
                i.events.iter().any(|e| matches!(e, egui::Event::Cut)),
                i.events.iter().find_map(|e| match e {
                    egui::Event::Paste(text) => Some(text.clone()),
                    _ => None,
                }),
            )
        });
        if clipboard_events[0] && copied {
            crate::level::copy(&self.editor, &mut self.ui);
        }
        if clipboard_events[1] && cut {
            crate::level::cut(&mut self.editor, &mut self.ui);
        }
        if clipboard_events[2]
            && let Some(text) = pasted
        {
            crate::level::paste(&mut self.editor, &mut self.ui, Some(text), None);
        }
        for &(command, binding) in &bindings {
            let by_event = match command {
                Command::Copy => clipboard_events[0],
                Command::Cut => clipboard_events[1],
                Command::Paste => clipboard_events[2],
                _ => false,
            };
            // Esc has its own work to do first (below).
            if crate::keymap::works_while_typing(command) || by_event || binding.key == Key::Escape
            {
                continue;
            }
            if fire(binding) {
                self.run_palette(crate::palette::Action::Run(command));
            }
        }
        let key = |k| ctx.input(|i| i.key_pressed(k) && i.modifiers.is_none());
        if key(Key::Escape) && !game_had_focus {
            if self.ui.measure.on {
                self.ui.measure = Default::default();
            } else {
                self.editor.select(None);
            }
        }
        // Number keys go to saved views; with Ctrl they save the view.
        for (slot, number) in [
            Key::Num1,
            Key::Num2,
            Key::Num3,
            Key::Num4,
            Key::Num5,
            Key::Num6,
            Key::Num7,
            Key::Num8,
            Key::Num9,
        ]
        .into_iter()
        .enumerate()
        {
            let slot = slot as u8 + 1;
            if pressed(command(number)) {
                self.editor.set_bookmark(slot);
                self.ui.notify(format!("Saved the view as bookmark {slot}"));
            } else if key(number) && !self.editor.recall_bookmark(slot) {
                self.ui.notify(format!(
                    "No view saved as {slot}: {} saves one",
                    crate::keymap::label(&format!("Ctrl+{slot}"))
                ));
            }
        }
    }

    /// Starts piloting the selected entity (the scene view becomes its point of view and
    /// moving the view moves it), or stops.
    pub fn toggle_pilot(&mut self) {
        if self.ui.pilot.take().is_some() {
            return;
        }
        let Some(entity) = self.editor.selection() else {
            self.ui.notify("Select an entity to pilot");
            return;
        };
        if !self.editor.is_editing() || self.editor.path_of(entity).is_none() {
            self.ui
                .notify("Only an entity of the scene can be piloted, while editing");
            return;
        }
        self.editor.view_from_entity(entity);
        self.ui.view = ViewCamera::Scene;
        self.ui.pilot = Some(entity);
    }

    fn default_save_name(&self) -> String {
        self.editor
            .scene_path()
            .and_then(|p| p.file_name())
            .map_or_else(|| "level.ron".into(), |n| n.to_string_lossy().into_owned())
    }

    // ----- Chrome ------------------------------------------------------------------------

    fn menu_bar(&mut self, ui: &mut egui::Ui) {
        let editing = self.editor.is_editing();
        let bar = ui.max_rect();
        let (mark, _) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::hover());
        crate::icons::paint_mark(ui.painter(), mark);
        ui.add_space(4.0);
        ui.menu_button("File", |ui| {
            if ui.button("New Scene").clicked() {
                self.guarded(PendingAction::NewScene);
            }
            ui.menu_button("Open Graph", |ui| {
                let graphs = self.editor.graph_files();
                if graphs.is_empty() {
                    ui.label("The project lists no graph modules");
                }
                for (module, path) in graphs {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    if ui.button(format!("{module}: {name}")).clicked() {
                        self.open_graph(&path);
                        ui.close();
                    }
                }
            });
            ui.menu_button("Open Scene", |ui| {
                let scenes = scene_files(self.editor.asset_root());
                if scenes.is_empty() {
                    ui.label("No scenes in the asset directory");
                }
                for scene in scenes {
                    let name = scene
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    if ui.button(name).clicked() {
                        self.guarded(PendingAction::OpenScene(scene));
                    }
                }
            });
            let recent: Vec<PathBuf> = self
                .ui
                .prefs
                .recent_scenes
                .iter()
                .filter(|p| p.is_file() && Some(p.as_path()) != self.editor.scene_path())
                .cloned()
                .collect();
            ui.add_enabled_ui(!recent.is_empty(), |ui| {
                ui.menu_button("Open Recent", |ui| {
                    for scene in recent {
                        let name = scene
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        if ui
                            .button(name)
                            .on_hover_text(scene.display().to_string())
                            .clicked()
                        {
                            self.guarded(PendingAction::OpenScene(scene));
                            ui.close();
                        }
                    }
                });
            });
            let autosave = self.editor.newer_autosave();
            if ui
                .add_enabled(
                    editing && autosave.is_some(),
                    egui::Button::new("Recover Autosave"),
                )
                .on_hover_text("Bring back edits the editor autosaved but that were never saved")
                .clicked()
                && let Some(autosave) = autosave
            {
                self.guarded(PendingAction::RecoverAutosave(autosave));
            }
            ui.separator();
            // Other projects open in editors of their own: this window keeps its project.
            if ui
                .button("Open Project...")
                .on_hover_text("Open another project in an editor of its own")
                .clicked()
            {
                self.ui.dialog = Some(Dialog::OpenProject {
                    folder: String::new(),
                    problem: None,
                });
                ui.close();
            }
            let recent = self.recent_projects();
            ui.add_enabled_ui(!recent.is_empty(), |ui| {
                ui.menu_button("Recent Projects", |ui| {
                    for project in recent {
                        if ui
                            .button(&project.title)
                            .on_hover_text(project.dir.display().to_string())
                            .clicked()
                        {
                            self.open_project(&project.dir);
                            ui.close();
                        }
                    }
                });
            });
            if ui
                .button("Project Launcher")
                .on_hover_text(
                    "The Ackee Launcher: every project, new ones, and the engines on this machine",
                )
                .clicked()
            {
                match crate::launcher::open_launcher() {
                    Ok(()) => self.ui.notify("Opened the Ackee Launcher"),
                    Err(error) => self.ui.error(error),
                }
                ui.close();
            }
            ui.separator();
            if ui
                .button("Import...")
                .on_hover_text(
                    "Bring models (glTF, FBX, OBJ, BVH) and images into the asset directory",
                )
                .clicked()
            {
                self.open_import(Vec::new(), None, None);
                ui.close();
            }
            ui.separator();
            if ui
                .add_enabled(
                    editing,
                    egui::Button::new("Save").shortcut_text(crate::keymap::label("Ctrl+S")),
                )
                .clicked()
            {
                self.save();
            }
            if ui
                .add_enabled(
                    editing,
                    egui::Button::new("Save As...")
                        .shortcut_text(crate::keymap::label("Ctrl+Shift+S")),
                )
                .clicked()
            {
                self.ui.dialog = Some(Dialog::SaveAs(self.default_save_name()));
            }
            ui.separator();
            if ui.button("Exit").clicked() {
                self.guarded(PendingAction::Exit);
            }
        });
        ui.menu_button("Edit", |ui| {
            let undo = self
                .editor
                .history()
                .undo_label()
                .map(|l| format!("Undo {l}"));
            if ui
                .add_enabled(
                    editing && undo.is_some(),
                    egui::Button::new(undo.unwrap_or_else(|| "Undo".into()))
                        .shortcut_text(crate::keymap::label("Ctrl+Z")),
                )
                .clicked()
            {
                let result = self.editor.undo();
                self.ui.report(result);
            }
            let redo = self
                .editor
                .history()
                .redo_label()
                .map(|l| format!("Redo {l}"));
            if ui
                .add_enabled(
                    editing && redo.is_some(),
                    egui::Button::new(redo.unwrap_or_else(|| "Redo".into()))
                        .shortcut_text(crate::keymap::label("Ctrl+Y")),
                )
                .clicked()
            {
                let result = self.editor.redo();
                self.ui.report(result);
            }
            ui.separator();
            crate::level::clipboard_items(ui, &mut self.editor, &mut self.ui, None);
            ui.separator();
            let selection = self.editor.selection();
            if ui
                .add_enabled(
                    editing && selection.is_some(),
                    egui::Button::new("Duplicate").shortcut_text(crate::keymap::label("Ctrl+D")),
                )
                .clicked()
            {
                let result = self.editor.duplicate_selection();
                self.ui.report(result);
            }
            if ui
                .add_enabled(
                    editing && selection.is_some(),
                    egui::Button::new("Delete").shortcut_text("Del"),
                )
                .clicked()
            {
                let result = self.editor.delete_selection();
                self.ui.report(result);
            }
            if ui
                .add_enabled(
                    selection.is_some(),
                    egui::Button::new("Frame Selection").shortcut_text("F"),
                )
                .clicked()
            {
                self.editor.frame_selection();
            }
            ui.separator();
            if ui.button("Editor Preferences...").clicked() {
                self.ui.dialog = Some(Dialog::Preferences);
            }
        });
        ui.menu_button("Select", |ui| {
            crate::level::select_menu(ui, &mut self.editor, &self.ui.prefs.keys);
        });
        ui.menu_button("Entity", |ui| {
            crate::level::entity_menu(ui, &mut self.editor, &mut self.ui);
        });
        ui.menu_button("Create", |ui| {
            for preset in ackee_editor_core::Preset::ALL {
                if ui
                    .add_enabled(editing, egui::Button::new(preset.label()))
                    .clicked()
                {
                    self.create_preset(preset);
                }
            }
        });
        ui.menu_button("Project", |ui| {
            let has_project = self.editor.project().is_some();
            let building = self.ui.build.as_ref().is_some_and(|b| b.result().is_none());
            if ui
                .add_enabled(
                    has_project && !building,
                    egui::Button::new("Build Gameplay Module"),
                )
                .clicked()
            {
                self.build_module();
            }
            let scene_game = self
                .editor
                .project()
                .is_some_and(|project| project.manifest.game.is_some());
            if ui
                .add_enabled(scene_game && !building, egui::Button::new("Package Game"))
                .on_hover_text(
                    "Release build, cooked assets and the player in <project>/dist/<name>/",
                )
                .clicked()
            {
                self.package_game();
            }
            // The Mac reaches iPhones, iPads and the Simulator; Android comes with 100B5.
            if cfg!(target_os = "macos") {
                ui.menu_button("Play on Device", |ui| self.device_menu(ui));
            }
            let baking = self.ui.bake.is_some();
            if ui
                .add_enabled(
                    !baking,
                    egui::Button::new(if baking {
                        "Baking Lighting..."
                    } else {
                        "Bake Lighting"
                    }),
                )
                .on_hover_text(
                    "Trace the scene's light into its light probe volumes and save their files",
                )
                .clicked()
            {
                self.bake_lighting();
            }
            if ui
                .button("Capture Reflections")
                .on_hover_text(
                    "Draw the scene from each reflection probe that names a captured file into \
                     its cube: what the Downlevel tier lights a room inside the probe's box from",
                )
                .clicked()
                && let Some(lines) = self.ui.report(self.editor.capture_reflections())
            {
                for line in &lines {
                    self.ui.log.push(format!("[capture] {line}"));
                }
                self.ui
                    .notify(format!("Captured {} reflection probes", lines.len()));
            }
            ui.add_enabled(
                !baking,
                egui::Checkbox::new(&mut self.ui.bake_on_gpu, "Bake Lighting on the GPU"),
            )
            .on_hover_text(
                "Trace the same paths as the CPU in a compute shader: several times faster, the \
                 same bytes run to run on this GPU, but not bit for bit the CPU's. Without a GPU \
                 it bakes on the CPU and says why in the log.",
            );
            let baking_nav = self.ui.nav_bake.is_some();
            let has_nav = self.editor.navigation_desc().is_some();
            if ui
                .add_enabled(
                    has_nav && !baking_nav,
                    egui::Button::new(if baking_nav {
                        "Baking Navigation..."
                    } else {
                        "Bake Navigation"
                    }),
                )
                .on_hover_text(
                    "Bake the navigation meshes environment.navigation asks for, and write \
                     <scene>.nav beside the scene",
                )
                .clicked()
            {
                self.bake_navigation();
            }
            if ui
                .add_enabled(!baking, egui::Button::new("Bake from Dynamic GI"))
                .on_hover_text(
                    "Fill the scene's light probe volumes from the probes the viewport is already tracing, so WebGL2-class GPUs see the same light",
                )
                .clicked()
            {
                self.bake_from_dynamic_gi();
            }
            if ui
                .add_enabled(has_project, egui::Button::new("Project Settings..."))
                .clicked()
            {
                self.ui.dialog = Some(Dialog::ProjectSettings);
            }
        });
        ui.menu_button("Window", |ui| {
            for tab in Tab::ALL {
                let open = self.dock.find_tab(&tab).is_some();
                if ui
                    .add_enabled(!open, egui::Button::new(tab.title()))
                    .clicked()
                {
                    // Where the palette would open it: the library beside the content browser,
                    // an editor of one thing beside the inspector, the rest where the focus is.
                    self.show_tab(tab);
                }
            }
            // The project's editor extensions' panels (Phase 47e).
            let panels = self.editor.extension_panels();
            if !panels.is_empty() {
                ui.separator();
            }
            for (index, title) in panels.iter().enumerate() {
                let tab = Tab::Extension(index as u32);
                let open = self.dock.find_tab(&tab).is_some();
                if ui.add_enabled(!open, egui::Button::new(title)).clicked() {
                    self.dock.push_to_focused_leaf(tab);
                }
            }
            ui.separator();
            if ui.button("Reset Layout").clicked() {
                self.dock = default_layout();
            }
        });
        crate::extension_ui::tools_menu(ui, &mut self.editor);
        ui.menu_button("Help", |ui| {
            // Phase 91c: the first steps, the templates and the book.
            if ui.button("Getting Started").clicked() {
                self.show_tab(Tab::GettingStarted);
            }
            if ui.button("Templates & Samples").clicked() {
                self.show_tab(Tab::Samples);
            }
            if ui.button("The Ackee Book").clicked() {
                crate::help::open(
                    ui.ctx(),
                    crate::help::BookLink {
                        page: "introduction.md",
                        anchor: "",
                    },
                );
            }
            ui.separator();
            if ui.button("About Ackee Editor").clicked() {
                self.ui.dialog = Some(Dialog::About);
            }
        });

        self.breadcrumb(ui, bar);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            self.bell(ui);
            if crate::widgets::button(
                ui,
                Some(crate::icons::Icon::Search),
                &format!("Search or run    {}", crate::keymap::label("Ctrl+K")),
                crate::widgets::ButtonKind::Normal,
            )
            .on_hover_text("Run any command, create, select an entity, open an asset or a panel")
            .clicked()
            {
                self.toggle_palette();
            }
            self.assistant_pill(ui);
        });
    }

    /// Creates a preset entity where the camera is looking.
    pub fn create_preset(&mut self, preset: ackee_editor_core::Preset) {
        let point = self.editor.placement_point();
        crate::place::create_at(&mut self.editor, &mut self.ui, preset, point);
    }

    /// Opens the import dialog on `files`, importing into `into` (the content browser's
    /// folder without one) and placing the models at `place_at` when given. With the dialog
    /// already open, the files join its batch.
    pub fn open_import(
        &mut self,
        files: Vec<PathBuf>,
        into: Option<PathBuf>,
        place_at: Option<ackee_engine::core::math::Vec3>,
    ) {
        match &mut self.ui.import {
            Some(dialog) => dialog.add(files, None),
            None => {
                let into =
                    into.unwrap_or_else(|| crate::import::content_folder(&self.editor, &self.ui));
                self.ui.import = Some(crate::import::ImportDialog::new(
                    &self.editor,
                    files,
                    &into,
                    place_at,
                    None,
                ));
            }
        }
    }

    /// Shows an asset in the inspector (and the Preview tab), reading it at once rather than
    /// on a worker: what a click on its tile does, for scripts and screenshots.
    pub fn select_asset(&mut self, path: PathBuf) {
        let path = ackee_project::normalize(&path).unwrap_or(path);
        self.ui.asset.load_now(&self.editor, &path);
        crate::asset::select(&self.editor, &mut self.ui, path);
    }

    /// Opens the command palette, or closes it.
    pub fn toggle_palette(&mut self) {
        self.ui.palette = match self.ui.palette {
            Some(_) => None,
            None => Some(crate::palette::Palette::open(self.editor.asset_root())),
        };
    }

    /// Brings a panel to the front, opening it if it was closed.
    pub fn show_tab(&mut self, tab: Tab) {
        if self.dock.find_tab(&tab).is_none() {
            // An editor of one thing opens beside the inspector, where there is height for it.
            if matches!(tab, Tab::Material | Tab::Particles | Tab::Preview)
                && let Some(inspector) = self.dock.find_tab(&Tab::Inspector)
            {
                self.dock
                    .set_focused_node_and_surface(inspector.node_path());
            }
            // The library is another place assets come from, so it sits with the content
            // browser it imports into.
            if tab == Tab::Library
                && let Some(content) = self.dock.find_tab(&Tab::Content)
            {
                self.dock.set_focused_node_and_surface(content.node_path());
            }
            self.dock.push_to_focused_leaf(tab);
        }
        if let Some(found) = self.dock.find_tab(&tab) {
            let _ = self.dock.set_active_tab(found);
        }
        self.ui.reveal_tab = Some(tab);
    }

    /// Does what a row of the command palette stands for.
    pub fn run_palette(&mut self, action: crate::palette::Action) {
        use crate::palette::{Action, Command};
        let editing = self.editor.is_editing();
        // The scene is read-only while the game runs, whatever asks.
        let needs_editing = match &action {
            Action::Create(_) => true,
            Action::Run(command) => matches!(
                command,
                Command::Save
                    | Command::SaveAs
                    | Command::NewScene
                    | Command::Undo
                    | Command::Redo
                    | Command::Duplicate
                    | Command::Delete
                    | Command::Cut
                    | Command::Paste
                    | Command::SnapToFloor
                    | Command::Group
                    | Command::Ungroup
                    | Command::ReimportChanged
            ),
            _ => false,
        };
        if needs_editing && !editing {
            self.ui.error("stop play mode to change the scene");
            return;
        }
        match action {
            Action::Create(preset) => self.create_preset(preset),
            Action::Select(entity) => {
                self.editor.select(Some(entity));
                self.editor.frame_selection();
            }
            Action::Show(tab) => self.show_tab(tab),
            Action::Open(entry) => {
                if entry.kind == ackee_editor_core::assets::AssetKind::Folder {
                    self.show_tab(Tab::Content);
                }
                crate::content::open(&mut self.editor, &mut self.ui, entry);
            }
            Action::Run(command) => match command {
                Command::Save => self.save(),
                Command::SaveAs => self.ui.dialog = Some(Dialog::SaveAs(self.default_save_name())),
                Command::NewScene => self.guarded(PendingAction::NewScene),
                Command::Undo => {
                    let result = self.editor.undo();
                    self.ui.report(result);
                }
                Command::Redo => {
                    let result = self.editor.redo();
                    self.ui.report(result);
                }
                Command::Duplicate => {
                    let result = self.editor.duplicate_selection();
                    self.ui.report(result);
                }
                Command::Delete => {
                    let result = self.editor.delete_selection();
                    self.ui.report(result);
                }
                Command::FrameSelection => self.editor.frame_selection(),
                Command::FrameAll => self.editor.frame_all(),
                Command::Copy => crate::level::copy(&self.editor, &mut self.ui),
                Command::Cut => crate::level::cut(&mut self.editor, &mut self.ui),
                Command::Paste => crate::level::paste(&mut self.editor, &mut self.ui, None, None),
                Command::SelectAll => self.editor.select_all(),
                Command::DeselectAll => self.editor.select(None),
                Command::InvertSelection => self.editor.invert_selection(),
                Command::SelectChildren => self.editor.select_children(false),
                Command::SelectDescendants => self.editor.select_children(true),
                Command::SelectParent => self.editor.select_parents(),
                Command::SelectMatching(rule) => self.editor.select_matching(rule),
                Command::HideSelection => self.editor.hide_selection(),
                Command::IsolateSelection => self.editor.isolate_selection(),
                Command::ShowAll => self.editor.show_all(),
                Command::ToggleLock => self.editor.toggle_lock_selection(),
                Command::UnlockAll => self.editor.unlock_all(),
                Command::SnapToFloor => crate::level::snap_to_floor(&mut self.editor, &mut self.ui),
                Command::Group => crate::level::group(&mut self.editor, &mut self.ui),
                Command::ToggleSurfaceSnap => self.ui.surface_snap = !self.ui.surface_snap,
                Command::ToggleGameView => self.ui.show.game_view = !self.ui.show.game_view,
                Command::NextTool => {
                    self.ui.gizmo_kind = match self.ui.gizmo_kind {
                        GizmoKind::Translate => GizmoKind::Rotate,
                        GizmoKind::Rotate => GizmoKind::Scale,
                        GizmoKind::Scale => GizmoKind::Translate,
                    };
                }
                Command::Rename => {
                    if let Some(entity) = self.editor.selection()
                        && self.editor.is_editing()
                        && self.editor.path_of(entity).is_some()
                    {
                        let name = self
                            .editor
                            .description(entity)
                            .and_then(|d| d.name)
                            .unwrap_or_default();
                        self.ui.renaming = Some((entity, name));
                        self.show_tab(Tab::Hierarchy);
                    }
                }
                Command::Pilot => self.toggle_pilot(),
                Command::Measure => self.ui.measure.on = !self.ui.measure.on,
                Command::Ungroup => crate::level::ungroup(&mut self.editor, &mut self.ui),
                Command::Pivot(mode) => {
                    self.ui.pivot = mode;
                    self.ui.pivot_here = None;
                }
                Command::PlayOrStop => self.toggle_play(),
                Command::PauseOrResume => match self.editor.state() {
                    PlayState::Playing => self.editor.pause(),
                    PlayState::Paused => self.editor.play(),
                    PlayState::Editing => {}
                },
                Command::StepFrame => {
                    if self.editor.state() == PlayState::Paused {
                        self.editor.step();
                    }
                }
                Command::MoveTool => self.ui.gizmo_kind = GizmoKind::Translate,
                Command::RotateTool => self.ui.gizmo_kind = GizmoKind::Rotate,
                Command::ScaleTool => self.ui.gizmo_kind = GizmoKind::Scale,
                Command::ToggleSnap => self.ui.snapping = !self.ui.snapping,
                Command::ToggleLocalAxes => self.ui.gizmo_local = !self.ui.gizmo_local,
                Command::SceneView => self.ui.view = ViewCamera::Scene,
                Command::GameView => self.ui.view = ViewCamera::Game,
                Command::TogglePhysicsOverlay => self.ui.physics_debug = !self.ui.physics_debug,
                Command::BuildModule => self.build_module(),
                Command::PackageGame => self.package_game(),
                Command::PlayOnDevice => self.play_on_device(None),
                Command::BakeLighting => self.bake_lighting(),
                Command::BakeNavigation => self.bake_navigation(),
                Command::ToggleNavigationOverlay => self.ui.nav_overlay = !self.ui.nav_overlay,
                Command::ToggleRoomsOverlay => self.ui.rooms_overlay = !self.ui.rooms_overlay,
                Command::FitRoomToChildren => self.fit_room_to_children(),
                Command::BakeFromDynamicGi => self.bake_from_dynamic_gi(),
                Command::ProjectSettings => self.ui.dialog = Some(Dialog::ProjectSettings),
                Command::EditorPreferences => self.ui.dialog = Some(Dialog::Preferences),
                Command::ResetLayout => self.dock = default_layout(),
                Command::Import => self.open_import(Vec::new(), None, None),
                Command::ReimportChanged => {
                    self.editor.check_source_changes();
                    if self.editor.pending_source_changes().is_empty() {
                        self.ui.notify("No imported model's source has changed");
                    } else {
                        crate::asset::reimport_all(&mut self.editor, &mut self.ui);
                    }
                }
                Command::About => self.ui.dialog = Some(Dialog::About),
            },
        }
    }

    /// The project and the open document, in the middle of the menu bar, with a dot while
    /// there are unsaved changes.
    fn breadcrumb(&self, ui: &egui::Ui, bar: egui::Rect) {
        let font = egui::FontId::monospace(11.0);
        let painter = ui.painter();
        let playing = !self.editor.is_editing();
        let project = self
            .editor
            .project()
            .map(|p| format!("{}  /  ", p.manifest.project.name))
            .unwrap_or_default();
        let scene = self.editor.scene_title();
        let scene = scene.trim_end_matches('*');
        let (lead, lead_color, name_color) = if playing {
            (
                if self.editor.state() == PlayState::Paused {
                    "PAUSED  ".to_owned()
                } else {
                    "PLAYING  ".to_owned()
                },
                theme::LIVE,
                theme::LIVE,
            )
        } else {
            (project, theme::TEXT_TERTIARY, theme::TEXT)
        };
        let lead = painter.layout_no_wrap(lead, font.clone(), lead_color);
        let name = painter.layout_no_wrap(scene.to_owned(), font, name_color);
        let dirty = self.editor.is_dirty() && !playing;
        let width = lead.size().x + name.size().x + if dirty { 12.0 } else { 0.0 };
        let mut at = egui::pos2(
            bar.center().x - width * 0.5,
            bar.center().y - name.size().y * 0.5,
        );
        let lead_width = lead.size().x;
        painter.galley(at, lead, lead_color);
        at.x += lead_width;
        let name_width = name.size().x;
        painter.galley(at, name, name_color);
        if dirty {
            painter.circle_filled(
                egui::pos2(at.x + name_width + 8.0, bar.center().y),
                3.0,
                theme::ACCENT,
            );
        }
    }

    /// The bell: every notice the status bar has shown, newest first, with a count of the
    /// ones since it was last opened. The status bar forgets; this is where to look back.
    fn bell(&mut self, ui: &mut egui::Ui) {
        let response = crate::widgets::icon_button(ui, crate::icons::Icon::Bell, "Notices");
        if self.ui.unread > 0 {
            let errors = self
                .ui
                .notices
                .iter()
                .rev()
                .take(self.ui.unread)
                .any(|notice| notice.error);
            ui.painter().circle_filled(
                response.rect.right_top() + egui::vec2(-6.0, 6.0),
                3.5,
                if errors { theme::ERROR } else { theme::ACCENT },
            );
        }
        if response.clicked() {
            self.ui.unread = 0;
        }
        let mut clear = false;
        egui::Popup::menu(&response)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_width(380.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Notices")
                            .font(theme::semibold(12.5))
                            .color(theme::TEXT),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_enabled_ui(!self.ui.notices.is_empty(), |ui| {
                            clear = crate::widgets::button(
                                ui,
                                None,
                                "Clear",
                                crate::widgets::ButtonKind::Quiet,
                            )
                            .clicked();
                        });
                    });
                });
                if self.ui.notices.is_empty() {
                    ui.label(
                        RichText::new("Nothing yet. Saves, builds, bakes and errors list here.")
                            .size(11.5)
                            .color(theme::TEXT_TERTIARY),
                    );
                }
                egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .show(ui, |ui| {
                        for notice in self.ui.notices.iter().rev() {
                            ui.horizontal_top(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                ui.add_space(2.0);
                                crate::widgets::dot(
                                    ui,
                                    if notice.error {
                                        theme::ERROR
                                    } else {
                                        theme::OK
                                    },
                                );
                                let seconds = notice.at.elapsed().as_secs();
                                let age = match seconds {
                                    0..=4 => "now".to_owned(),
                                    5..=59 => format!("{seconds} s"),
                                    60..=3599 => format!("{} min", seconds / 60),
                                    _ => format!("{} h", seconds / 3600),
                                };
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Min),
                                    |ui| {
                                        ui.label(
                                            RichText::new(age)
                                                .monospace()
                                                .size(10.0)
                                                .color(theme::TEXT_TERTIARY),
                                        );
                                        ui.with_layout(
                                            egui::Layout::left_to_right(egui::Align::Min)
                                                .with_main_wrap(true),
                                            |ui| {
                                                ui.label(RichText::new(&notice.message).color(
                                                    if notice.error {
                                                        theme::ERROR
                                                    } else {
                                                        theme::TEXT_SECONDARY
                                                    },
                                                ));
                                            },
                                        );
                                    },
                                );
                            });
                        }
                    });
            });
        if clear {
            self.ui.notices.clear();
        }
    }

    /// Where this project keeps the dock layout: beside the breakpoints, out of version
    /// control, because how the panels are arranged is the user's and not the project's.
    fn layout_path(&self) -> Option<PathBuf> {
        self.editor
            .project()
            .map(|project| project.dir.join(".ackee").join("layout.ron"))
    }

    /// Saves the dock layout for the next time the project opens. Graph tabs and client
    /// views come and go with what is open and what is playing, so they are left out.
    pub fn save_layout(&self) {
        let Some(path) = self.layout_path() else {
            return;
        };
        let layout = self
            .dock
            .filter_tabs(|tab| !matches!(tab, Tab::Graph(_) | Tab::Client(_) | Tab::Extension(_)));
        let written = ron::to_string(&layout)
            .map_err(|error| error.to_string())
            .and_then(|text| {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
                }
                std::fs::write(&path, text).map_err(|error| error.to_string())
            });
        if let Err(error) = written {
            ackee_engine::core::log::warn!(%error, "cannot save the editor layout");
        }
    }

    /// Restores the layout the project was last closed with, if it still makes sense.
    fn load_layout(&mut self) {
        let Some(text) = self
            .layout_path()
            .and_then(|path| std::fs::read_to_string(path).ok())
        else {
            return;
        };
        match ron::from_str::<DockState<Tab>>(&text) {
            // A layout without a viewport is not one anybody saved on purpose.
            Ok(dock) if dock.find_tab(&Tab::Viewport).is_some() => self.dock = dock,
            Ok(_) => {}
            Err(error) => {
                ackee_engine::core::log::warn!(%error, "ignoring a saved editor layout that does not read");
            }
        }
    }

    /// Whether an assistant is attached and what it may do; clicking switches it between
    /// editing and read-only.
    fn assistant_pill(&mut self, ui: &mut egui::Ui) {
        use crate::widgets::ButtonKind;
        if self.assistant.is_none() {
            return;
        }
        if !self.assistant_attached() {
            crate::widgets::button(
                ui,
                Some(crate::icons::Icon::Spark),
                "Assistant: waiting",
                ButtonKind::Quiet,
            )
            .on_hover_text("An assistant can attach with `ackee mcp --attach`");
            return;
        }
        let editing = self.assistant_editing();
        let label = if editing {
            "Assistant attached \u{b7} can edit"
        } else {
            "Assistant attached \u{b7} read-only"
        };
        let kind = if editing {
            ButtonKind::Accent
        } else {
            ButtonKind::Quiet
        };
        if crate::widgets::button(ui, Some(crate::icons::Icon::Spark), label, kind)
            .on_hover_text(if editing {
                "Its edits show in the History panel and undo with Ctrl+Z. Click to make it read-only."
            } else {
                "It can look but not change anything. Click to let it edit."
            })
            .clicked()
        {
            self.set_assistant_editing(!editing);
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        use crate::icons::Icon;
        use crate::widgets::{self, ButtonKind};
        let bar = ui.max_rect();
        let state = self.editor.state();
        let editing = state == PlayState::Editing;
        let paused = state == PlayState::Paused;
        let scene_tools = !self.game_wants_input();

        ui.horizontal_centered(|ui| {
            // The tools belong to the scene view: they rest while the game has the keyboard.
            ui.add_enabled_ui(scene_tools, |ui| {
                egui::Frame::new()
                    .fill(theme::INSET)
                    .stroke(egui::Stroke::new(1.0, theme::LINE))
                    .corner_radius(6)
                    .inner_margin(2)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.x = 1.0;
                        for (kind, icon, tip) in [
                            (GizmoKind::Translate, Icon::Move, "Move (W)"),
                            (GizmoKind::Rotate, Icon::Rotate, "Rotate (E)"),
                            (GizmoKind::Scale, Icon::Scale, "Scale (R)"),
                        ] {
                            if widgets::tool_button(ui, self.ui.gizmo_kind == kind, icon, tip)
                                .clicked()
                            {
                                self.ui.gizmo_kind = kind;
                            }
                        }
                    });
                let local = self.ui.gizmo_local;
                if widgets::button(
                    ui,
                    Some(if local { Icon::Local } else { Icon::Globe }),
                    if local { "Local" } else { "World" },
                    if local { ButtonKind::On } else { ButtonKind::Normal },
                )
                .on_hover_text("Move along the world's axes, or the entity's own")
                .clicked()
                {
                    self.ui.gizmo_local = !local;
                }
                let snapping = self.ui.snapping;
                if widgets::button(
                    ui,
                    Some(Icon::Magnet),
                    "Snap",
                    if snapping { ButtonKind::On } else { ButtonKind::Normal },
                )
                .on_hover_text("Snap moves, turns and scales to the steps beside this (or hold Ctrl)")
                .clicked()
                {
                    self.ui.snapping = !snapping;
                }
                crate::level::snap_sizes(ui, &mut self.ui.snap);
                crate::level::snap_presets(ui, &mut self.ui);
                // The rest are icons: the toolbar has to leave the middle to Play.
                if widgets::tool_button(
                    ui,
                    self.ui.surface_snap,
                    Icon::Surface,
                    "Surface snapping: moving puts the selection on the surface under the \
                     cursor. Hold V while moving to snap to the nearest vertex instead.",
                )
                .clicked()
                {
                    self.ui.surface_snap = !self.ui.surface_snap;
                }
                if self.ui.surface_snap
                    && widgets::tool_button(
                        ui,
                        self.ui.align_to_surface,
                        Icon::Axes,
                        "Align to the surface: also turn the selection to stand on it",
                    )
                    .clicked()
                {
                    self.ui.align_to_surface = !self.ui.align_to_surface;
                }
                if widgets::tool_button(
                    ui,
                    self.ui.measure.on,
                    Icon::Ruler,
                    "Measure (M): drag in the scene view to measure between two points. Hold \
                     V to measure from vertex to vertex.",
                )
                .clicked()
                {
                    self.ui.measure.on = !self.ui.measure.on;
                }
                let can_simulate = self.editor.is_editing() && self.editor.selection().is_some();
                if ui
                    .add_enabled_ui(can_simulate, |ui| {
                        widgets::tool_button(ui, false, Icon::Physics, "Simulate")
                    })
                    .inner
                    .on_hover_text("Run two seconds of physics on the selected bodies (everything else stays put) and keep where they land; undo restores them")
                    .clicked()
                {
                    self.ui.pending = Some(PendingAction::SimulateSelection);
                }
            });

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                crate::graphics::menu_button(ui, &mut self.editor, &mut self.ui);
                let building = self.ui.build.as_ref().is_some_and(|b| b.result().is_none());
                if self.editor.project().is_some() {
                    let label = if building { "Building..." } else { "Build" };
                    if ui
                        .add_enabled_ui(!building, |ui| {
                            widgets::button(ui, Some(Icon::Box), label, ButtonKind::Normal)
                        })
                        .inner
                        .on_hover_text("Build the gameplay module; the editor hot-reloads it")
                        .clicked()
                    {
                        self.build_module();
                    }
                    if building {
                        ui.spinner();
                    }
                }
            });
        });

        // Play, pause and step sit in the middle of the bar whatever is either side of them.
        let net = self.editor.net_play.mode;
        let play_label = match (editing, net) {
            (false, _) => "Stop".to_owned(),
            (true, ackee_editor_core::NetPlayMode::Standalone) => "Play".to_owned(),
            (true, _) => format!(
                "Play ({}, {} client{})",
                match net {
                    ackee_editor_core::NetPlayMode::ListenServer => "listen server",
                    _ => "dedicated server",
                },
                self.editor.net_play.clients,
                if self.editor.net_play.clients == 1 {
                    ""
                } else {
                    "s"
                }
            ),
        };
        let label_width = ui
            .painter()
            .layout_no_wrap(
                play_label.clone(),
                egui::FontId::proportional(12.5),
                egui::Color32::PLACEHOLDER,
            )
            .size()
            .x;
        let width = 38.0 + label_width + 2.0 * (28.0 + 6.0);
        let cluster = egui::Rect::from_center_size(bar.center(), egui::vec2(width, bar.height()));
        let mut cluster_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(cluster)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        let ui = &mut cluster_ui;
        let kind = if editing {
            ButtonKind::Solid(theme::PLAY, theme::ON_PLAY)
        } else {
            ButtonKind::Solid(theme::STOP, egui::Color32::WHITE)
        };
        let icon = if editing { Icon::Play } else { Icon::Stop };
        if widgets::button(ui, Some(icon), &play_label, kind)
            .on_hover_text(format!(
                "Play the scene in the editor ({})",
                crate::keymap::label("Ctrl+P")
            ))
            .clicked()
        {
            self.toggle_play();
        }
        ui.add_enabled_ui(!editing, |ui| {
            let tip = if paused { "Resume" } else { "Pause" };
            if widgets::tool_button(ui, paused, Icon::Pause, tip).clicked() {
                if paused {
                    self.editor.play();
                } else {
                    self.editor.pause();
                }
            }
        });
        ui.add_enabled_ui(paused, |ui| {
            if widgets::tool_button(ui, false, Icon::Step, "Advance one frame").clicked() {
                self.editor.step();
            }
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        /// A short rule between two things the bar says.
        fn status_divider(ui: &mut egui::Ui) {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(1.0, 12.0), egui::Sense::hover());
            ui.painter().rect_filled(rect, 0.0, theme::LINE);
        }
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            ui.style_mut().override_font_id = Some(egui::FontId::proportional(11.5));
            ui.visuals_mut().override_text_color = Some(theme::TEXT_TERTIARY);
            match self.editor.state() {
                PlayState::Editing => {
                    ui.label(RichText::new(self.editor.scene_title()).color(theme::TEXT_SECONDARY));
                }
                PlayState::Playing => {
                    ui.label(RichText::new("Playing").color(theme::LIVE));
                }
                PlayState::Paused => {
                    ui.label(RichText::new("Paused").color(theme::LIVE));
                }
            }
            status_divider(ui);
            let count = self.editor.selected().len();
            let selection = self
                .editor
                .selection()
                .and_then(|e| self.editor.hierarchy().into_iter().find(|r| r.entity == e))
                .map_or_else(
                    || "Nothing selected".to_owned(),
                    |r| match count {
                        0 | 1 => r.label,
                        _ => format!("{} and {} more", r.label, count - 1),
                    },
                );
            ui.label(selection);
            if let Some((message, error, since)) = &self.ui.notice
                && since.elapsed() < Duration::from_secs(6)
            {
                ui.spacing_mut().item_spacing.x = 5.0;
                crate::widgets::dot(ui, if *error { theme::ERROR } else { theme::OK });
                ui.label(RichText::new(message).color(if *error {
                    theme::ERROR
                } else {
                    theme::TEXT_SECONDARY
                }));
                ui.spacing_mut().item_spacing.x = 12.0;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // A frame's time, and the rate that is the same number the other way up.
                let ms = self.ui.frame_time.as_secs_f32() * 1000.0;
                let rate = if ms > 0.0 { 1000.0 / ms } else { 0.0 };
                ui.label(
                    RichText::new(format!("{ms:.1} ms · {rate:.0} fps"))
                        .monospace()
                        .size(10.5)
                        .color(theme::TEXT_SECONDARY),
                )
                .on_hover_text("The last frame: its time, and frames a second at that time");
                status_divider(ui);
                if let Some(renderer) = self.editor.world().resource::<Renderer>() {
                    let info = renderer.info();
                    // The backend too (Phase 28c), since D3D12 and Vulkan now both run.
                    let backend = ackee_engine::render::backend::backend_name(
                        renderer.backend_outcome().active,
                    );
                    let label = if info.ray_query {
                        format!(
                            "{} · {backend} · {} · RT",
                            info.adapter_name,
                            info.tier.name()
                        )
                    } else {
                        format!("{} · {backend} · {}", info.adapter_name, info.tier.name())
                    };
                    ui.label(RichText::new(label).monospace().size(10.5))
                        .on_hover_text(if info.ray_query {
                            "This GPU traces reflections and probe rays in hardware"
                        } else {
                            "This GPU has no ray queries: reflections stay screen-space"
                        });
                }
                if let Some(port) = self.live_link_port() {
                    ui.label(RichText::new(format!("Live link · {port}")).color(theme::OK))
                        .on_hover_text(
                            "Listening for Blender's Ackee add-on on this machine; \
                             Edit > Preferences > Live link turns it off",
                        );
                }
                if self.game_wants_input() {
                    ui.label(
                        RichText::new("Game has keyboard focus (Esc to release)")
                            .color(theme::LIVE),
                    );
                }
            });
        });
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        let Some(dialog) = self.ui.dialog.clone() else {
            return;
        };
        let mut close = false;
        let kind = std::mem::discriminant(&dialog);
        match dialog {
            Dialog::SaveAs(mut name) => {
                egui::Modal::new(egui::Id::new("ackee_save_as")).show(ctx, |ui| {
                    ui.heading("Save Scene As");
                    ui.label(format!(
                        "File name in {}",
                        self.editor.asset_root().display()
                    ));
                    let response = ui.text_edit_singleline(&mut name);
                    response.request_focus();
                    ui.horizontal(|ui| {
                        let enter =
                            response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                        if (ui.button("Save").clicked() || enter)
                            && let Some(path) = self.ui.report(self.editor.save_as(&name))
                        {
                            self.ui.notify(format!("Saved {}", path.display()));
                            self.ui.project_picture_due = true;
                            close = true;
                        }
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
                });
                if !close {
                    self.ui.dialog = Some(Dialog::SaveAs(name));
                }
            }
            Dialog::OpenProject {
                mut folder,
                mut problem,
            } => {
                egui::Modal::new(egui::Id::new("ackee_open_project")).show(ctx, |ui| {
                    ui.set_width(460.0);
                    ui.heading("Open Project");
                    ui.label(
                        "The project's folder: the one with `ackee.toml` in it. It opens in an \
                         editor of its own, and this one keeps its project.",
                    );
                    let response = ui.add(
                        egui::TextEdit::singleline(&mut folder)
                            .hint_text("D:/games/my_game")
                            .desired_width(f32::INFINITY),
                    );
                    response.request_focus();
                    if let Some(problem) = &problem {
                        ui.colored_label(theme::ERROR, problem);
                    }
                    ui.horizontal(|ui| {
                        let enter =
                            response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                        if ui.button("Open").clicked() || enter {
                            match crate::launcher::project_dir(&folder) {
                                Ok(dir) => {
                                    self.open_project(&dir);
                                    close = true;
                                }
                                Err(why) => problem = Some(why),
                            }
                        }
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
                });
                if !close {
                    self.ui.dialog = Some(Dialog::OpenProject { folder, problem });
                }
            }
            Dialog::ConfirmDiscard(action) => {
                egui::Modal::new(egui::Id::new("ackee_discard")).show(ctx, |ui| {
                    ui.heading("Unsaved changes");
                    ui.label(format!(
                        "Save changes to {} first?",
                        self.editor.scene_title()
                    ));
                    ui.horizontal(|ui| {
                        if ui.button("Save").clicked() {
                            self.save();
                            if !self.editor.is_dirty() {
                                close = true;
                                self.run_pending(action.clone());
                            }
                        }
                        if ui.button("Don't Save").clicked() {
                            close = true;
                            self.run_pending(action.clone());
                        }
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
                });
            }
            Dialog::CloseGraph(id) => {
                let title = self.ui.graphs.tab(id).map(super::graph::GraphTab::title);
                egui::Modal::new(egui::Id::new("ackee_close_graph")).show(ctx, |ui| {
                    ui.heading("Unsaved changes");
                    ui.label(format!(
                        "Save changes to {} first?",
                        title.unwrap_or_default()
                    ));
                    ui.horizontal(|ui| {
                        let mut closing = false;
                        if ui.button("Save").clicked() {
                            let result = self.ui.graphs.save(&self.editor, id);
                            closing = self.ui.report(result).is_some();
                        }
                        if ui.button("Don't Save").clicked() {
                            closing = true;
                        }
                        if closing {
                            self.ui.graphs.close(id);
                            if let Some(found) = self.dock.find_tab(&Tab::Graph(id)) {
                                self.dock.remove_tab(found);
                            }
                            close = true;
                        }
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
                });
            }
            Dialog::Preferences => {
                let mut open = true;
                let mut changed = false;
                egui::Window::new("Editor Preferences")
                    .open(&mut open)
                    .collapsible(false)
                    .resizable(false)
                    .pivot(egui::Align2::CENTER_CENTER)
                    .default_pos(ctx.content_rect().center())
                    .show(ctx, |ui| {
                        changed = crate::prefs::preferences_ui(
                            ui,
                            &mut self.ui.prefs,
                            &mut self.ui.prefs_keyboard,
                        );
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(match self.editor.project() {
                                Some(_) => "Kept with the project in .ackee/editor.ron",
                                None => "Without a project these last until the editor closes",
                            })
                            .size(11.0)
                            .color(theme::TEXT_TERTIARY),
                        );
                    });
                if changed {
                    self.apply_preferences();
                    self.save_preferences();
                }
                close = !open;
            }
            Dialog::ProjectSettings => {
                let mut open = true;
                egui::Window::new("Project Settings")
                    .open(&mut open)
                    .collapsible(false)
                    .resizable(false)
                    .show(ctx, |ui| {
                        crate::settings::project_settings(ui, &mut self.editor, &mut self.ui)
                    });
                close = !open;
            }
            dialog @ (Dialog::RenameAsset { .. }
            | Dialog::DeleteAsset { .. }
            | Dialog::AssetReferences { .. }) => {
                close = crate::content::dialog(ctx, &mut self.editor, &mut self.ui, dialog);
            }
            dialog @ (Dialog::ReferenceViewer { .. }
            | Dialog::SizeMap { .. }
            | Dialog::BulkEdit(_)
            | Dialog::UnusedAssets { .. }
            | Dialog::AddToCollection { .. }) => {
                close = crate::asset_db::dialog(ctx, &mut self.editor, &mut self.ui, dialog);
            }
            Dialog::About => {
                egui::Modal::new(egui::Id::new("ackee_about")).show(ctx, |ui| {
                    ui.heading("Ackee Editor");
                    ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
                    ui.label("Scenes are RON files; gameplay components come from C++20 or Rust 2024 modules.");
                    ui.add_space(6.0);
                    // What is not Ackee's, and whose names the Upscaling card uses.
                    for line in [
                        "Third-party licences are in THIRD-PARTY-NOTICES.md; a packaged game carries its own in THIRD-PARTY-NOTICES.txt.",
                        "NVIDIA, DLSS and RTX are trademarks of NVIDIA Corporation.",
                        "AMD, FidelityFX and FSR are trademarks of Advanced Micro Devices, Inc.",
                    ] {
                        ui.label(RichText::new(line).size(11.0).color(theme::TEXT_TERTIARY));
                    }
                    if ui.button("Close").clicked() {
                        close = true;
                    }
                });
            }
        }
        if close
            && self
                .ui
                .dialog
                .as_ref()
                .is_some_and(|d| std::mem::discriminant(d) == kind)
        {
            self.ui.dialog = None;
        }
    }
}

/// Scene files directly in the asset directory.
pub fn scene_files(dir: &std::path::Path) -> Vec<PathBuf> {
    ackee_editor_core::assets::list_directory(dir)
        .map(|entries| {
            entries
                .into_iter()
                .filter(|e| e.kind == ackee_editor_core::assets::AssetKind::Scene)
                .map(|e| e.path)
                .collect()
        })
        .unwrap_or_default()
}

/// Dispatches docked tabs to their panels.
struct Panels<'a> {
    editor: &'a mut Editor,
    ui: &'a mut UiState,
}

impl TabViewer for Panels<'_> {
    type Tab = Tab;

    fn id(&mut self, tab: &mut Tab) -> egui::Id {
        egui::Id::new(*tab)
    }

    fn title(&mut self, tab: &mut Tab) -> egui::WidgetText {
        match tab {
            Tab::Client(index) => format!("Client {}", usize::from(*index) + 1).into(),
            Tab::Graph(id) => self
                .ui
                .graphs
                .tab(*id)
                .map_or_else(|| "Graph".to_owned(), crate::graph::GraphTab::title)
                .into(),
            Tab::Extension(index) => self
                .editor
                .extension_panels()
                .get(*index as usize)
                .cloned()
                .unwrap_or_else(|| "Extension".to_owned())
                .into(),
            _ => tab.title().into(),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, tab: &mut Tab) {
        // A slider's rail is a fixed hundred points unless told otherwise, which with a label
        // before it and a number after it is wider than a narrow side panel has. In one, the
        // rail gives way; in a panel with the room it is as long as it always was.
        let seen = ui.available_width().min(ui.clip_rect().width());
        ui.spacing_mut().slider_width = (seen - 190.0).clamp(40.0, 100.0);
        match tab {
            Tab::Viewport => crate::viewport::show(ui, self.editor, self.ui),
            Tab::Hierarchy => crate::hierarchy::show(ui, self.editor, self.ui),
            Tab::Place => crate::place::show(ui, self.editor, self.ui),
            Tab::Material => crate::material::show(ui, self.editor, self.ui),
            Tab::Particles => crate::particles::show(ui, self.editor, self.ui),
            Tab::Sequencer => crate::sequencer::show(ui, self.editor, self.ui),
            Tab::Preview => crate::asset::preview_tab(ui, self.editor, self.ui),
            Tab::Inspector => crate::inspector::show(ui, self.editor, self.ui),
            Tab::Content => crate::content::show(ui, self.editor, self.ui),
            Tab::Console => crate::console::show(ui, self.ui),
            Tab::Scene => crate::settings::scene_settings(ui, self.editor, self.ui),
            Tab::Profiler => crate::profiler::show(ui, self.editor, self.ui),
            Tab::FrameDebugger => crate::frame_debugger::show(ui, self.editor, self.ui),
            Tab::Timeline => crate::timeline::show(ui, self.ui),
            Tab::Network => crate::network::panel(ui, self.editor, self.ui),
            Tab::Audio => crate::audio::show(ui, self.editor, self.ui),
            Tab::Animation => crate::animation::show(ui, self.editor, self.ui),
            Tab::Terrain => crate::terrain::panel(ui, self.editor, self.ui),
            Tab::Tiles => crate::tiles::panel(ui, self.editor, self.ui),
            Tab::LevelDesign => crate::level_design::panel(ui, self.editor, self.ui),
            Tab::UiDesigner => crate::ui_designer::panel(ui, self.editor, self.ui),
            Tab::Character => crate::character::panel(ui, self.editor, self.ui),
            Tab::History => crate::history::show(ui, self.editor, self.ui),
            Tab::Debugger => crate::debugger::show(ui, self.editor, self.ui),
            Tab::Problems => crate::problems::show(ui, self.editor, self.ui),
            Tab::Systems => crate::systems_panel::show(ui, self.editor),
            Tab::Library => crate::library::show(ui, self.editor, self.ui),
            Tab::Pipeline => crate::pipeline::show(ui, self.editor, self.ui),
            Tab::SourceControl => crate::source_control::show(ui, self.editor, self.ui),
            Tab::World => crate::world_panel::show(ui, self.editor, self.ui),
            Tab::Client(index) => {
                crate::network::client_view(ui, self.editor, self.ui, usize::from(*index))
            }
            Tab::Graph(id) => crate::graph::show(ui, self.editor, self.ui, *id),
            Tab::FindInGraphs => crate::graph_find::show(ui, self.editor, self.ui),
            Tab::Extension(index) => crate::extension_ui::panel(ui, self.editor, *index),
            Tab::Procedural => crate::procedural::panel(ui, self.editor, self.ui),
            Tab::GettingStarted => crate::help::getting_started(ui, self.editor, self.ui),
            Tab::Samples => crate::help::templates_and_samples(ui, self.editor, self.ui),
        }
    }

    /// Every panel's tab says what it is for and opens its page in the book (Phase 91c).
    fn on_tab_button(&mut self, tab: &mut Tab, response: &egui::Response) {
        if let Some(hover) = crate::help::tab_hover(*tab) {
            response.clone().on_hover_text(hover);
        }
        // The tab to bring into view: how far its button runs past what the bar shows. Its
        // whole rectangle against the part of it that can be clicked, which is the part
        // inside the bar.
        if self.ui.reveal_tab == Some(*tab) {
            let (whole, seen) = (response.rect, response.interact_rect);
            let delta = if whole.right() > seen.right() + 0.5 {
                -(whole.right() - seen.right() + 8.0)
            } else if whole.left() < seen.left() - 0.5 {
                seen.left() - whole.left() + 8.0
            } else {
                0.0
            };
            if delta == 0.0 {
                self.ui.reveal_tab = None;
            } else {
                self.ui.reveal_scroll = Some((*tab, delta));
            }
        }
    }

    fn context_menu(&mut self, ui: &mut egui::Ui, tab: &mut Tab, _path: egui_dock::NodePath) {
        if let Some(topic) = crate::help::tab_topic(*tab)
            && ui
                .button(format!("{} in the Book", tab.title()))
                .on_hover_text(topic.summary)
                .clicked()
        {
            crate::help::open(ui.ctx(), topic.link);
            ui.close();
        }
    }

    fn tab_style_override(
        &self,
        tab: &Tab,
        global: &egui_dock::TabStyle,
    ) -> Option<egui_dock::TabStyle> {
        matches!(tab, Tab::Viewport | Tab::Client(_) | Tab::Graph(_)).then(|| {
            let mut style = global.clone();
            style.tab_body.inner_margin = egui::Margin::ZERO;
            style
        })
    }

    fn is_closeable(&self, tab: &Tab) -> bool {
        matches!(tab, Tab::Graph(_))
    }

    fn on_close(&mut self, tab: &mut Tab) -> egui_dock::tab_viewer::OnCloseResponse {
        let Tab::Graph(id) = *tab else {
            return egui_dock::tab_viewer::OnCloseResponse::Ignore;
        };
        if self.ui.graphs.tab(id).is_some_and(|t| t.doc.is_dirty()) {
            self.ui.dialog = Some(Dialog::CloseGraph(id));
            egui_dock::tab_viewer::OnCloseResponse::Ignore
        } else {
            self.ui.graphs.close(id);
            egui_dock::tab_viewer::OnCloseResponse::Close
        }
    }

    fn clear_background(&self, tab: &Tab) -> bool {
        !matches!(tab, Tab::Viewport | Tab::Client(_) | Tab::Graph(_))
    }

    fn scroll_bars(&self, tab: &Tab) -> [bool; 2] {
        match tab {
            // These scroll their own lists, under headers that stay put.
            Tab::Viewport
            | Tab::Client(_)
            | Tab::Graph(_)
            | Tab::Hierarchy
            | Tab::Inspector
            | Tab::Content
            | Tab::Console
            | Tab::History
            | Tab::Debugger
            | Tab::Preview
            | Tab::Library
            | Tab::FindInGraphs
            | Tab::SourceControl
            | Tab::Problems
            | Tab::Systems => [false, false],
            _ => [true, true],
        }
    }
}
