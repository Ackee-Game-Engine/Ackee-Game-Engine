//! The Library tab (Phase 24i): Poly Haven and ambientCG searched from inside the editor, a
//! result downloaded at the resolution picked and imported into the content browser's folder
//! as one undo step, with its `LICENSES.md` line.
//!
//! Nothing here touches the network until **Online asset library** is on in the preferences,
//! and then only when the tab is open and asks: a search, the thumbnails of what it found and
//! a download each run on a worker thread, and only the import — which changes the scene's
//! history — runs on the editor's. Poly Haven's terms ask that the interface say where the
//! content comes from, so each source is named on its own toggle and on every tile.
//!
//! The **Starter pack** (Phase 91d) is the engine's own CC0 pack, `samples/starter_assets`: it
//! needs no network, and an item comes in with everything it names
//! (`ackee_editor_core::starter_pack`), placed in front of the camera when it is a prop.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use ackee_editor_core::Editor;
use ackee_editor_core::library::{
    self, Downloaded, Fetch, HttpFetch, LibraryAsset, LibraryImport, LibraryImportOptions,
    LibraryKind, Query, Source,
};
use egui::{RichText, Sense};

use crate::app::UiState;
use crate::icons::Icon;
use crate::theme;
use crate::widgets::{self, ButtonKind};

/// Something that fetches, shareable with the worker threads.
pub type SharedFetch = Arc<dyn Fetch + Send + Sync>;

/// What a search was for, so a changed toggle searches again.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SearchKey {
    source: Source,
    kind: LibraryKind,
    text: String,
}

/// What a search worker hands back.
type SearchResult = Result<Vec<LibraryAsset>, String>;

/// A tile's picture.
enum Thumb {
    /// Decoded on a worker, waiting to be uploaded.
    Decoded(egui::ColorImage),
    Ready(egui::TextureHandle),
    /// The site gave none, or it did not decode.
    Missing,
}

/// A download under way.
struct Download {
    asset: LibraryAsset,
    resolution: String,
    receiver: Receiver<Result<Downloaded, String>>,
    /// Only to look at (an HDRI's 360° preview): kept in the cache, not imported.
    preview: bool,
}

/// An HDRI opened in the 360° preview (Phase 50g), from the download cache.
pub struct SkyPreview {
    /// The result it is of, by `key_of`.
    key: String,
    sky: ackee_engine::asset::sky::CookedSky,
    generation: u64,
    view: crate::sky::Panorama,
}

impl std::fmt::Debug for SkyPreview {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SkyPreview")
            .field("key", &self.key)
            .finish_non_exhaustive()
    }
}

/// The Library tab's state.
pub struct LibraryPanel {
    pub source: Source,
    pub kind: LibraryKind,
    pub text: String,
    /// The network, made the first time the tab searches with online access on; a recording
    /// in the tests.
    fetch: Option<SharedFetch>,
    /// Where downloads and thumbnails are kept.
    pub cache: PathBuf,
    searching: Option<(SearchKey, Receiver<SearchResult>)>,
    searched: Option<SearchKey>,
    /// A search was asked for while another ran; it starts when that one is in.
    wanted: bool,
    pub results: Vec<LibraryAsset>,
    thumbs: HashMap<String, Thumb>,
    thumbs_arriving: Option<Receiver<(String, Option<egui::ColorImage>)>>,
    /// The result clicked, by index into `results`.
    pub selected: Option<usize>,
    pub resolution: Option<String>,
    download: Option<Download>,
    /// What happened last, and whether it went wrong.
    pub status: Option<(String, bool)>,
    /// Put a model in front of the camera once it is in.
    pub place_model: bool,
    /// Make an HDRI the scene's sky once it is in.
    pub set_sky: bool,
    /// The last asset imported, for placing again or making the sky afterwards.
    pub last: Option<LibraryImport>,
    /// An HDRI opened in the 360° preview.
    pub sky_preview: Option<SkyPreview>,
    /// Showing the engine's starter pack rather than the online sources (Phase 91d).
    pub starter: bool,
    /// The starter pack, read the first time it is shown.
    pub starter_pack: Option<Result<ackee_editor_core::starter_pack::StarterPack, String>>,
    pub starter_kind: Option<ackee_editor_core::starter_pack::PackKind>,
    pub starter_search: String,
}

impl Default for LibraryPanel {
    fn default() -> Self {
        Self {
            source: Source::PolyHaven,
            kind: LibraryKind::Texture,
            text: String::new(),
            fetch: None,
            cache: library::default_cache(),
            searching: None,
            searched: None,
            wanted: false,
            results: Vec::new(),
            thumbs: HashMap::new(),
            thumbs_arriving: None,
            selected: None,
            resolution: None,
            download: None,
            status: None,
            place_model: true,
            set_sky: false,
            last: None,
            sky_preview: None,
            starter: false,
            starter_pack: None,
            starter_kind: None,
            starter_search: String::new(),
        }
    }
}

impl std::fmt::Debug for LibraryPanel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LibraryPanel")
            .field("source", &self.source)
            .field("kind", &self.kind)
            .field("results", &self.results.len())
            .finish_non_exhaustive()
    }
}

fn key_of(asset: &LibraryAsset) -> String {
    format!("{}/{}", asset.source.label(), asset.id)
}

impl LibraryPanel {
    /// Uses `fetch` and `cache` instead of the network and the per-user cache: for tests and
    /// screenshots, with a recording.
    pub fn use_fetch(&mut self, fetch: SharedFetch, cache: PathBuf) {
        self.fetch = Some(fetch);
        self.cache = cache;
    }

    fn key(&self) -> SearchKey {
        SearchKey {
            source: self.source,
            kind: self.kind,
            text: self.text.trim().to_owned(),
        }
    }

    /// Starts a search for what the toggles and the box say, on a worker.
    pub fn search(&mut self, ctx: Option<&egui::Context>) {
        let fetch = self
            .fetch
            .get_or_insert_with(|| Arc::new(HttpFetch::default()))
            .clone();
        let key = self.key();
        let query = Query {
            source: key.source,
            kind: key.kind,
            text: key.text.clone(),
            limit: library::RESULTS,
        };
        let (sender, receiver) = channel();
        let ctx = ctx.cloned();
        std::thread::spawn(move || {
            let _ = sender.send(library::search(&*fetch, &query));
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
        });
        self.searching = Some((key, receiver));
        self.status = None;
    }

    /// Takes a finished search and starts fetching its thumbnails, on one worker, one after
    /// another: a site run by one person is not sent forty requests at once.
    fn receive(&mut self, result: SearchResult, key: SearchKey) {
        self.searched = Some(key);
        self.selected = None;
        self.resolution = None;
        match result {
            Ok(results) => {
                self.results = results;
                if self.results.is_empty() {
                    self.status = Some(("Nothing found".into(), false));
                }
            }
            Err(error) => {
                self.results.clear();
                self.status = Some((format!("The search failed: {error}"), true));
            }
        }
        let wanted: Vec<LibraryAsset> = self
            .results
            .iter()
            .filter(|asset| !self.thumbs.contains_key(&key_of(asset)))
            .cloned()
            .collect();
        let Some(fetch) = self.fetch.clone() else {
            return;
        };
        if wanted.is_empty() {
            return;
        }
        let cache = self.cache.clone();
        let (sender, receiver) = channel();
        std::thread::spawn(move || {
            for asset in wanted {
                let image = library::thumbnail(&*fetch, &asset, &cache)
                    .ok()
                    .map(|image| {
                        egui::ColorImage::from_rgba_unmultiplied(
                            [image.width as usize, image.height as usize],
                            &image.rgba8,
                        )
                    });
                if sender.send((key_of(&asset), image)).is_err() {
                    break;
                }
            }
        });
        self.thumbs_arriving = Some(receiver);
    }

    /// Takes whatever the workers have finished.
    fn poll(&mut self, ctx: &egui::Context) {
        if let Some((key, receiver)) = &self.searching
            && let Ok(result) = receiver.try_recv()
        {
            let key = key.clone();
            self.searching = None;
            self.receive(result, key);
        }
        if let Some(receiver) = &self.thumbs_arriving {
            let mut repaint = false;
            while let Ok((key, image)) = receiver.try_recv() {
                self.thumbs
                    .insert(key, image.map_or(Thumb::Missing, Thumb::Decoded));
                repaint = true;
            }
            if repaint {
                ctx.request_repaint();
            }
        }
        for (key, thumb) in &mut self.thumbs {
            if let Thumb::Decoded(image) = thumb {
                let image = std::mem::take(image);
                *thumb = Thumb::Ready(ctx.load_texture(
                    format!("library {key}"),
                    image,
                    egui::TextureOptions::LINEAR,
                ));
            }
        }
    }

    /// Waits for the search and the thumbnails under way: for screenshots, which want the
    /// finished grid on their first frame.
    pub fn wait(&mut self) {
        if let Some((key, receiver)) = self.searching.take()
            && let Ok(result) = receiver.recv()
        {
            self.receive(result, key);
        }
        if let Some(receiver) = self.thumbs_arriving.take() {
            while let Ok((key, image)) = receiver.recv() {
                self.thumbs
                    .insert(key, image.map_or(Thumb::Missing, Thumb::Decoded));
            }
        }
    }

    fn start_download(
        &mut self,
        asset: LibraryAsset,
        resolution: String,
        ctx: &egui::Context,
        preview: bool,
    ) {
        let Some(fetch) = self.fetch.clone() else {
            return;
        };
        let cache = self.cache.clone();
        let (sender, receiver) = channel();
        let (worker_asset, worker_resolution, ctx) =
            (asset.clone(), resolution.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = sender.send(library::download(
                &*fetch,
                &worker_asset,
                &worker_resolution,
                &cache,
            ));
            ctx.request_repaint();
        });
        self.status = Some((
            format!(
                "Downloading {} at {resolution} from {}...",
                asset.name,
                asset.source.label()
            ),
            false,
        ));
        self.download = Some(Download {
            asset,
            resolution,
            receiver,
            preview,
        });
    }
}

/// The Library tab.
pub fn show(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    ui.horizontal(|ui| {
        widgets::segmented(
            ui,
            &mut state.library.starter,
            &[(true, "Starter pack"), (false, "Online")],
        );
        crate::help::help_button(
            ui,
            "The starter pack and the online libraries",
            crate::help::BookLink {
                page: "editor.md",
                anchor: "the-asset-library",
            },
        );
    });
    ui.add_space(4.0);
    if state.library.starter {
        starter(ui, editor, state);
        return;
    }
    if !state.prefs.online_library {
        offline(ui, editor, state);
        return;
    }
    let ctx = ui.ctx().clone();
    state.library.poll(&ctx);
    let panel = &mut state.library;

    // What to look in and for.
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        let before = panel.source;
        widgets::segmented(
            ui,
            &mut panel.source,
            &Source::ALL.map(|source| (source, source.label())),
        );
        changed |= before != panel.source;
        ui.add_space(8.0);
        for kind in [LibraryKind::Model, LibraryKind::Texture, LibraryKind::Hdri] {
            if widgets::chip(ui, panel.kind == kind, kind.label()).clicked() && panel.kind != kind {
                panel.kind = kind;
                changed = true;
            }
        }
    });
    ui.add_space(4.0);
    let width = ui.available_width();
    let response = widgets::filter_field(
        ui,
        &mut panel.text,
        &format!("Search {}", panel.source.label()),
        width,
    );
    let entered = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    // The tab lists what is popular as soon as it opens, and again whenever a toggle changes.
    panel.wanted |= changed || entered || panel.searched.is_none();
    if panel.wanted && panel.searching.is_none() {
        panel.wanted = false;
        panel.search(Some(&ctx));
    }
    ui.add_space(4.0);

    status_line(ui, panel);
    ui.add_space(2.0);

    // The tab usually sits along the bottom, wide and short, so the details of the result
    // clicked go beside the tiles; in a narrow tab they go below.
    let selected = panel
        .selected
        .and_then(|index| panel.results.get(index).cloned());
    let height = ui.available_height();
    let width = ui.available_width();
    match selected {
        Some(asset) if width >= 640.0 => {
            ui.horizontal_top(|ui| {
                let column = egui::Layout::top_down(egui::Align::Min);
                ui.allocate_ui_with_layout(
                    egui::vec2(width - DETAILS_WIDTH - 12.0, height),
                    column,
                    |ui| results(ui, &mut state.library, height),
                );
                ui.separator();
                ui.allocate_ui_with_layout(egui::vec2(DETAILS_WIDTH, height), column, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("library_details")
                        .max_height(height)
                        .auto_shrink([false, false])
                        .show(ui, |ui| details(ui, editor, state, &asset));
                });
            });
        }
        Some(asset) => {
            results(ui, &mut state.library, (height - 200.0).max(80.0));
            ui.separator();
            details(ui, editor, state, &asset);
        }
        None => results(ui, &mut state.library, height),
    }
}

/// How wide the details of a result are beside the tiles.
const DETAILS_WIDTH: f32 = 300.0;

fn results(ui: &mut egui::Ui, panel: &mut LibraryPanel, height: f32) {
    egui::ScrollArea::vertical()
        .id_salt("library_results")
        .max_height(height)
        .auto_shrink([false, false])
        .show(ui, |ui| grid(ui, panel));
}

/// What the tab is doing, or did last.
fn status_line(ui: &mut egui::Ui, panel: &LibraryPanel) {
    let busy = panel.searching.is_some() || panel.download.is_some();
    let text = match &panel.status {
        Some((message, error)) => Some((
            message.clone(),
            match error {
                true => theme::ERROR,
                false => theme::TEXT_SECONDARY,
            },
        )),
        None if panel.searching.is_some() => Some((
            format!("Searching {}...", panel.source.label()),
            theme::TEXT_TERTIARY,
        )),
        None => Some((
            format!(
                "{} result{} from {}, all CC0",
                panel.results.len(),
                if panel.results.len() == 1 { "" } else { "s" },
                panel.source.label()
            ),
            theme::TEXT_TERTIARY,
        )),
    };
    ui.horizontal(|ui| {
        if busy {
            ui.spinner();
        }
        if let Some((text, color)) = text {
            ui.label(RichText::new(text).size(11.5).color(color));
        }
    });
}

/// What the tab says before it may use the network.
fn offline(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    ui.add_space(12.0);
    widgets::empty_state(
        ui,
        Icon::Globe,
        "The asset library is offline",
        "Turned on, this tab searches Poly Haven and ambientCG for models, textures and HDRIs, \
         all CC0, and imports what you pick into the content browser's folder with its \
         licence line written. It needs no account. Nothing is sent anywhere until you turn it \
         on: the searches, thumbnails and downloads go to polyhaven.com and ambientcg.com, and \
         downloads are kept in a cache of your own.",
    );
    ui.vertical_centered(|ui| {
        if widgets::button(
            ui,
            Some(Icon::Globe),
            "Turn On Online Library",
            ButtonKind::Accent,
        )
        .on_hover_text("Edit > Preferences > Online asset library turns it off again")
        .clicked()
        {
            state.prefs.online_library = true;
            if let Some(project) = editor.project()
                && let Err(error) = state.prefs.save(&project.dir)
            {
                state.error(format!("cannot save the preferences: {error}"));
            }
        }
    });
}

/// The results as tiles: a thumbnail, the name, and where it comes from.
fn grid(ui: &mut egui::Ui, panel: &mut LibraryPanel) {
    if panel.results.is_empty() {
        return;
    }
    let tile = egui::vec2(124.0, 112.0);
    let spacing = 8.0;
    let columns = (((ui.available_width() + spacing) / (tile.x + spacing)).floor() as usize).max(1);
    let mut clicked = None;
    for (row, chunk) in panel.results.chunks(columns).enumerate() {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = spacing;
            for (column, asset) in chunk.iter().enumerate() {
                let index = row * columns + column;
                let (rect, response) = ui.allocate_exact_size(tile, Sense::click());
                let selected = panel.selected == Some(index);
                let painter = ui.painter_at(rect);
                painter.rect_filled(
                    rect,
                    6.0,
                    match (selected, response.hovered()) {
                        (true, _) => theme::ACCENT_TINT,
                        (false, true) => theme::HOVER,
                        (false, false) => theme::RAISED,
                    },
                );
                if selected {
                    painter.rect_stroke(
                        rect,
                        6.0,
                        egui::Stroke::new(1.0, theme::ACCENT_LINE),
                        egui::StrokeKind::Inside,
                    );
                }
                let picture = egui::Rect::from_min_size(
                    rect.min + egui::vec2(6.0, 6.0),
                    egui::vec2(tile.x - 12.0, tile.y - 42.0),
                );
                painter.rect_filled(picture, 4.0, theme::INSET);
                match panel.thumbs.get(&key_of(asset)) {
                    Some(Thumb::Ready(texture)) => {
                        // The picture fills the tile and loses its edges, as a site's grid
                        // shows it, rather than floating in bars.
                        let size = texture.size_vec2();
                        let (image, space) = (size.x / size.y, picture.width() / picture.height());
                        let uv = match image > space {
                            true => {
                                let w = space / image;
                                egui::Rect::from_min_max(
                                    egui::pos2((1.0 - w) * 0.5, 0.0),
                                    egui::pos2((1.0 + w) * 0.5, 1.0),
                                )
                            }
                            false => {
                                let h = image / space;
                                egui::Rect::from_min_max(
                                    egui::pos2(0.0, (1.0 - h) * 0.5),
                                    egui::pos2(1.0, (1.0 + h) * 0.5),
                                )
                            }
                        };
                        painter.image(texture.id(), picture, uv, egui::Color32::WHITE);
                    }
                    _ => {
                        crate::icons::paint(
                            &painter,
                            egui::Rect::from_center_size(picture.center(), egui::Vec2::splat(22.0)),
                            kind_icon(asset.kind),
                            theme::TEXT_DISABLED,
                        );
                    }
                }
                // One line of name, cut at the tile's edge, and the source under it: the
                // hover text has the whole name.
                painter.text(
                    egui::pos2(rect.left() + 6.0, picture.bottom() + 4.0),
                    egui::Align2::LEFT_TOP,
                    &asset.name,
                    egui::FontId::proportional(11.5),
                    theme::TEXT,
                );
                painter.text(
                    egui::pos2(rect.left() + 6.0, rect.bottom() - 5.0),
                    egui::Align2::LEFT_BOTTOM,
                    asset.source.label(),
                    egui::FontId::proportional(10.0),
                    theme::TEXT_TERTIARY,
                );
                let response = response.on_hover_text(format!(
                    "{}\n{} · CC0",
                    asset.name,
                    asset.source.label()
                ));
                if response.clicked() {
                    clicked = Some(index);
                }
            }
        });
        ui.add_space(spacing);
    }
    if let Some(index) = clicked {
        panel.selected = Some(index);
        panel.resolution = None;
    }
}

/// The engine's starter pack: its items by kind, each brought into the project with what it
/// names, and placed when it is a prop.
fn starter(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    use ackee_editor_core::starter_pack::{PackKind, StarterPack};

    let panel = &mut state.library;
    let pack = panel
        .starter_pack
        .get_or_insert_with(|| StarterPack::of_engine(&crate::help::engine_root()));
    let pack = match pack {
        Ok(pack) => pack.clone(),
        Err(error) => {
            widgets::empty_state(ui, Icon::Warning, "The starter pack is not here", error);
            return;
        }
    };
    ui.horizontal_wrapped(|ui| {
        if widgets::chip(ui, panel.starter_kind.is_none(), "All").clicked() {
            panel.starter_kind = None;
        }
        for kind in PackKind::ALL {
            if pack.items.iter().any(|item| item.kind == kind)
                && widgets::chip(ui, panel.starter_kind == Some(kind), kind.label()).clicked()
            {
                panel.starter_kind = Some(kind);
            }
        }
    });
    ui.add_space(4.0);
    let width = ui.available_width();
    widgets::filter_field(
        ui,
        &mut panel.starter_search,
        "Search the starter pack",
        width,
    );
    ui.label(
        RichText::new(format!(
            "{}, made for Ackee, all {}",
            pack.name, pack.licence
        ))
        .size(11.5)
        .color(theme::TEXT_TERTIARY),
    );
    ui.add_space(2.0);
    let items: Vec<_> = pack
        .search(panel.starter_kind, &panel.starter_search)
        .into_iter()
        .cloned()
        .collect();
    let mut chosen = None;
    egui::ScrollArea::vertical()
        .id_salt("library_starter")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for item in &items {
                ui.horizontal(|ui| {
                    let icon = match item.kind {
                        PackKind::Prefab | PackKind::Model => Icon::Cube,
                        PackKind::Material | PackKind::Texture => Icon::Image,
                        PackKind::Effect => Icon::Particles,
                        PackKind::Sound => Icon::Sound,
                    };
                    widgets::icon(ui, icon, theme::ACCENT);
                    ui.label(RichText::new(&item.title).size(12.5).color(theme::TEXT))
                        .on_hover_text(&item.description);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let label = if item.kind.placeable() {
                            "Place"
                        } else {
                            "Add"
                        };
                        if widgets::button(ui, Some(Icon::Plus), label, ButtonKind::Quiet)
                            .on_hover_text(format!(
                                "Copies {} and what it names into the project's assets{}",
                                item.path,
                                if item.kind.placeable() {
                                    ", and places it in front of the camera"
                                } else {
                                    ""
                                }
                            ))
                            .clicked()
                        {
                            chosen = Some(item.clone());
                        }
                    });
                });
            }
        });
    let Some(item) = chosen else {
        return;
    };
    let brought = pack.bring_in(&item, editor.asset_root());
    match brought {
        Ok(brought) => {
            let summary = brought.summary(&item.title);
            if item.kind.placeable() {
                let point = editor.placement_point();
                let placed = editor.instantiate(&brought.path, point);
                state.report(placed);
            }
            state.notify(summary);
        }
        Err(error) => state.error(error),
    }
}

fn kind_icon(kind: LibraryKind) -> Icon {
    match kind {
        LibraryKind::Model => Icon::Cube,
        LibraryKind::Texture => Icon::Image,
        LibraryKind::Hdri => Icon::Sun,
    }
}

/// The result clicked: who made it, where it is, its licence, and how to bring it in.
fn details(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState, asset: &LibraryAsset) {
    let into = crate::import::content_folder(editor, state);
    let into_label = ackee_project::relative_to(&into, editor.asset_root())
        .filter(|r| !r.is_empty())
        .unwrap_or_else(|| ".".into());
    let panel = &mut state.library;
    ui.horizontal(|ui| {
        widgets::icon(ui, kind_icon(asset.kind), theme::ACCENT);
        ui.label(
            RichText::new(&asset.name)
                .font(theme::semibold(13.5))
                .color(theme::TEXT),
        );
        widgets::badge(ui, LibraryAsset::LICENCE, theme::OK);
    });
    let by = match asset.authors.is_empty() {
        true => format!("From {}", asset.source.label()),
        false => format!(
            "By {}, from {}",
            asset.authors.join(", "),
            asset.source.label()
        ),
    };
    ui.label(RichText::new(by).size(11.5).color(theme::TEXT_SECONDARY));
    ui.hyperlink_to(
        RichText::new(&asset.page).monospace().size(10.5),
        &asset.page,
    );
    ui.add_space(4.0);

    if panel
        .resolution
        .as_ref()
        .is_none_or(|r| !asset.resolutions.contains(r))
    {
        panel.resolution = asset.resolutions.first().cloned();
    }
    let busy = panel.download.is_some();
    let mut start = false;
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("Resolution")
                .size(11.5)
                .color(theme::TEXT_TERTIARY),
        );
        egui::ComboBox::from_id_salt("library_resolution")
            .selected_text(panel.resolution.clone().unwrap_or_else(|| "-".into()))
            .show_ui(ui, |ui| {
                for resolution in &asset.resolutions {
                    ui.selectable_value(
                        &mut panel.resolution,
                        Some(resolution.clone()),
                        resolution,
                    );
                }
            });
        match asset.kind {
            LibraryKind::Model => {
                ui.checkbox(&mut panel.place_model, "Place in front of the camera");
            }
            LibraryKind::Hdri => {
                ui.checkbox(&mut panel.set_sky, "Use as the scene's sky");
            }
            LibraryKind::Texture => {}
        }
    });
    ui.add_space(2.0);
    ui.horizontal_wrapped(|ui| {
        let ready = !busy && panel.resolution.is_some() && editor.is_editing();
        if ui
            .add_enabled_ui(ready, |ui| {
                widgets::button(
                    ui,
                    Some(Icon::Plus),
                    "Download and Import",
                    ButtonKind::Accent,
                )
            })
            .inner
            .on_hover_text(format!(
                "Download it into the cache and import it into {into_label}, as one undo step \
                 with its LICENSES.md line"
            ))
            .clicked()
        {
            start = true;
        }
        ui.label(
            RichText::new(format!("into {into_label}"))
                .monospace()
                .size(10.5)
                .color(theme::TEXT_TERTIARY),
        );
    });
    if start && let Some(resolution) = panel.resolution.clone() {
        panel.start_download(asset.clone(), resolution, ui.ctx(), false);
    }

    // An HDRI looked round before it is imported (Phase 50g): the smallest file, into the
    // cache only, drawn as the sky it would be.
    if asset.kind == LibraryKind::Hdri {
        let key = key_of(asset);
        let open = panel.sky_preview.as_ref().is_some_and(|p| p.key == key);
        if !open
            && ui
                .add_enabled(!busy, egui::Button::new("360° Preview"))
                .on_hover_text("Download the smallest file into the cache and look round it")
                .clicked()
            && let Some(smallest) = asset.resolutions.first().cloned()
        {
            panel.start_download(asset.clone(), smallest, ui.ctx(), true);
        }
        if let Some(preview) = panel.sky_preview.as_mut().filter(|p| p.key == key) {
            let width = ui.available_width().min(DETAILS_WIDTH);
            let generation = preview.generation;
            preview.view.show(
                ui,
                &key,
                &preview.sky,
                generation,
                egui::vec2(width, width * 0.5),
            );
        }
    }

    // What the last import made, to use again.
    let Some(last) = state.library.last.clone() else {
        return;
    };
    ui.horizontal_wrapped(|ui| {
        let name = last
            .primary
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        ui.label(
            RichText::new(format!("Last: {name}"))
                .size(11.5)
                .color(theme::TEXT_TERTIARY),
        );
        let editing = editor.is_editing();
        match last.kind {
            LibraryKind::Model => {
                if ui
                    .add_enabled(editing, egui::Button::new("Place in Scene").small())
                    .clicked()
                {
                    let point = editor.placement_point();
                    let result = editor.instantiate(&last.primary, point);
                    state.report(result);
                }
            }
            LibraryKind::Hdri => {
                if ui
                    .add_enabled(editing, egui::Button::new("Use as Sky").small())
                    .clicked()
                {
                    let result = editor.use_as_sky(&last.primary);
                    if state.report(result).is_some() {
                        state.notify(format!("{name} is the scene's sky"));
                    }
                }
            }
            LibraryKind::Texture => {
                if ui.small_button("Show in Content").clicked() {
                    state.pending = Some(crate::app::PendingAction::ShowAsset(last.primary));
                }
            }
        }
    });
}

/// Imports a finished download on the editor's thread, as one undo step. Called every frame
/// by the editor rather than by the tab, so a download finishes even with the tab hidden.
pub fn finish_download(editor: &mut Editor, state: &mut UiState) {
    let Some(download) = &state.library.download else {
        return;
    };
    let Ok(result) = download.receiver.try_recv() else {
        return;
    };
    let download = state.library.download.take().expect("checked above");
    let downloaded = match result {
        Ok(downloaded) => downloaded,
        Err(error) => {
            state.library.status = Some((format!("The download failed: {error}"), true));
            return;
        }
    };
    if download.preview {
        // Drawn from the cache as a plain sky; nothing is imported.
        let file = downloaded
            .files
            .iter()
            .find(|f| f.extension().is_some_and(|e| e.eq_ignore_ascii_case("hdr")))
            .map(|f| downloaded.dir.join(f));
        let Some(file) = file else {
            state.library.status = Some(("The download holds no .hdr".into(), true));
            return;
        };
        match ackee_engine::asset::load_sky(&file) {
            Ok(sky) => {
                let generation = state
                    .library
                    .sky_preview
                    .as_ref()
                    .map_or(0, |p| p.generation + 1);
                state.library.sky_preview = Some(SkyPreview {
                    key: key_of(&download.asset),
                    sky,
                    generation,
                    view: Default::default(),
                });
                state.library.status = Some((
                    format!("{}: drag the preview to look round", download.asset.name),
                    false,
                ));
            }
            Err(error) => {
                state.library.status = Some((format!("Cannot preview it: {error}"), true));
            }
        }
        return;
    }
    let into = crate::import::content_folder(editor, state);
    let options = LibraryImportOptions {
        place_at: state.library.place_model.then(|| editor.placement_point()),
        set_sky: state.library.set_sky,
    };
    match editor.import_library_download(&downloaded, &into, &options) {
        Ok(imported) => {
            let name = imported
                .primary
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            state.notify(format!(
                "Imported {name} from {} at {}",
                download.asset.source.label(),
                download.resolution
            ));
            for warning in &imported.warnings {
                state
                    .import_warnings
                    .push((imported.primary.clone(), warning.clone()));
            }
            state.library.status = Some((format!("Imported {name}: {}", imported.credit), false));
            state.content_listing = None;
            state.content_tree = None;
            state.asset.rescan_soon();
            state.library.last = Some(imported);
        }
        Err(error) => {
            state.library.status = Some((format!("The import failed: {error}"), true));
        }
    }
}
