//! The Source Control tab (Phase 84b, given a page of its own on 2026-11-07): everything Git or
//! Perforce says about the asset folder, a page at a time, with locking, unlocking and checking
//! out of one file or a selection, and the team's locks as the server holds them.
//!
//! The status is read on a worker thread of its own (`Editor::source_overview`), apart from
//! the content browser's folder, and so are the server's locks (`Editor::server_locks`, only
//! when asked) and every lock, unlock and check-out (`Editor::start_source_task`), so the
//! editor never waits for `git` or `p4`. The tab's state lives in egui's memory.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use ackee_editor_core::Editor;
use ackee_editor_core::source_control::{
    FileState, FileStatus, Kind, Lock, SourceControl, TaskKind, TaskOutcome,
};
use egui::{FontId, RichText};

use crate::app::UiState;
use crate::pipeline::badge_of;
use crate::theme;

/// Which files the list shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Show {
    /// Anything not unchanged, or locked.
    #[default]
    Changed,
    /// Locked, by anyone.
    Locked,
    /// Files that take a lock before they are changed.
    Lockable,
    /// Every file the status names.
    Everything,
}

impl Show {
    pub const ALL: [(Self, &'static str); 4] = [
        (Self::Changed, "Changed"),
        (Self::Locked, "Locked"),
        (Self::Lockable, "Lockable"),
        (Self::Everything, "Everything"),
    ];

    pub fn admits(self, status: &FileStatus) -> bool {
        match self {
            Show::Changed => status.state != FileState::Unchanged || status.lock.is_some(),
            Show::Locked => status.lock.is_some(),
            Show::Lockable => status.lockable,
            Show::Everything => true,
        }
    }
}

/// Rows a page holds, to choose from.
pub const PAGE_SIZES: [usize; 4] = [25, 50, 100, 200];

/// The tab's state, kept in egui's memory between frames.
#[derive(Debug, Clone)]
struct Page {
    show: Show,
    search: String,
    per_page: usize,
    page: usize,
    /// Selected files, by their path relative to the workspace root.
    selected: BTreeSet<String>,
    locks_page: usize,
    /// A lock someone else holds that the person asked to break, waiting for a yes.
    confirm_break: Option<String>,
}

impl Default for Page {
    fn default() -> Self {
        Self {
            show: Show::Changed,
            search: String::new(),
            per_page: 50,
            page: 0,
            selected: BTreeSet::new(),
            locks_page: 0,
            confirm_break: None,
        }
    }
}

/// The rows `show` and `search` leave, sorted by path.
pub fn rows<'a>(
    files: impl IntoIterator<Item = &'a FileStatus>,
    show: Show,
    search: &str,
) -> Vec<&'a FileStatus> {
    let search = search.trim().to_lowercase();
    let mut rows: Vec<&FileStatus> = files
        .into_iter()
        .filter(|status| show.admits(status))
        .filter(|status| search.is_empty() || status.path.to_lowercase().contains(&search))
        .collect();
    rows.sort_by(|a, b| a.path.cmp(&b.path));
    rows
}

/// The page count for `total` rows, and `page` brought inside it.
pub fn clamp_page(total: usize, per_page: usize, page: usize) -> (usize, usize) {
    let pages = total.div_ceil(per_page.max(1)).max(1);
    (pages, page.min(pages - 1))
}

/// A workspace path shown as the content browser names it: relative to the asset folder when
/// inside it.
fn shown(root: &Path, provider: &SourceControl, path: &str) -> String {
    ackee_editor_core::source_control::relative(root, &provider.root().join(path))
        .unwrap_or_else(|| path.to_owned())
}

/// Says what a finished lock, unlock or check-out came to. Called every frame.
pub fn finish_task(editor: &mut Editor, state: &mut UiState) {
    let Some(TaskOutcome {
        kind,
        files,
        result,
    }) = editor.poll_source_task()
    else {
        return;
    };
    match result {
        Ok(lines) => {
            let noun = if files == 1 { "file" } else { "files" };
            match kind {
                TaskKind::CheckOut if lines.is_empty() => state.notify(format!(
                    "Source control: {files} {noun} needed no check-out"
                )),
                TaskKind::CheckOut if lines.len() == 1 => {
                    state.notify(format!("Source control: {}", lines[0]))
                }
                _ => state.notify(format!("{} {files} {noun}", kind.done())),
            }
            for line in lines {
                ackee_engine::core::log::info!("source control: {} {line}", kind.done());
            }
        }
        Err(error) => state.error(error),
    }
}

/// Starts a task, saying why when it cannot start.
fn run_task(editor: &mut Editor, state: &mut UiState, kind: TaskKind, paths: Vec<PathBuf>) {
    state.report(editor.start_source_task(kind, paths));
}

pub fn show(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    let id = egui::Id::new("ackee source control page");
    let mut page: Page = ui.data_mut(|data| data.get_temp(id)).unwrap_or_default();
    let Some(provider) = editor.source_control().cloned() else {
        let why = editor
            .source_control_error()
            .map(str::to_owned)
            .unwrap_or_else(|| {
                "The project is under neither Git nor Perforce. `[source_control]` in \
                 ackee.toml names one."
                    .into()
            });
        ui.label(RichText::new(why).color(theme::TEXT_TERTIARY));
        return;
    };
    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            header(ui, editor, &provider);
            ui.separator();
            files(ui, editor, state, &provider, &mut page);
            ui.separator();
            team_locks(ui, editor, state, &provider, &mut page);
        });
    // Keep reading while something is on its way, so the answer shows without a mouse move.
    if editor.source_task_running()
        || editor.source_overview(false).reading()
        || editor.server_locks(false).reading()
    {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(150));
    }
    ui.data_mut(|data| data.insert_temp(id, page));
}

fn header(ui: &mut egui::Ui, editor: &mut Editor, provider: &SourceControl) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(match provider.kind() {
                Kind::Git => "Git",
                Kind::Perforce => "Perforce",
            })
            .font(theme::semibold(13.0))
            .color(theme::TEXT),
        );
        ui.label(RichText::new(provider.root().display().to_string()).color(theme::TEXT_TERTIARY));
    });
    ui.horizontal(|ui| {
        let mut checkout = editor.checkout_on_edit();
        if ui
            .checkbox(&mut checkout, "Check out on edit")
            .on_hover_text(
                "Lock a Git LFS lockable file, or open a Perforce file for edit, before the \
                 editor writes it. `checkout_on_edit` in ackee.toml sets it for the project.",
            )
            .changed()
        {
            editor.set_checkout_on_edit(checkout);
        }
        if editor.source_task_running() {
            ui.spinner();
            ui.label(RichText::new("Working…").color(theme::TEXT_SECONDARY));
        }
    });
}

fn files(
    ui: &mut egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    provider: &SourceControl,
    page: &mut Page,
) {
    let root = editor.asset_root().to_path_buf();
    let refresh = ui
        .horizontal(|ui| {
            for (show, label) in Show::ALL {
                if ui.selectable_label(page.show == show, label).clicked() {
                    page.show = show;
                    page.page = 0;
                }
            }
            ui.separator();
            let search = ui.add(
                egui::TextEdit::singleline(&mut page.search)
                    .hint_text("Filter by path")
                    .desired_width(180.0),
            );
            if search.changed() {
                page.page = 0;
            }
            ui.button("Refresh").clicked()
        })
        .inner;
    let cache = editor.source_overview(refresh);
    let reading = cache.reading();
    let has_read = cache.has_read();
    let error = cache.error.clone();
    // Owned rows, so the editor is free again for the buttons below.
    let rows: Vec<FileStatus> = rows(cache.files.values(), page.show, &page.search)
        .into_iter()
        .cloned()
        .collect();
    if let Some(error) = error {
        ui.label(RichText::new(error).color(theme::ERROR));
    }
    if !has_read {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new("Reading the status…").weak());
        });
        return;
    }
    // Forget selected files the status no longer lists.
    let listed: BTreeSet<&str> = rows.iter().map(|status| status.path.as_str()).collect();
    page.selected.retain(|path| listed.contains(path.as_str()));

    let (pages, current) = clamp_page(rows.len(), page.per_page, page.page);
    page.page = current;
    let start = current * page.per_page;
    let end = (start + page.per_page).min(rows.len());

    // What to do with the selection.
    let busy = editor.source_task_running();
    ui.horizontal(|ui| {
        let chosen: Vec<PathBuf> = page
            .selected
            .iter()
            .map(|path| provider.root().join(path))
            .collect();
        ui.label(RichText::new(format!("{} selected", chosen.len())).color(theme::TEXT_SECONDARY));
        let any = !chosen.is_empty() && !busy;
        if ui
            .add_enabled(any, egui::Button::new("Lock"))
            .on_hover_text("Lock the selected files so no one else changes them")
            .clicked()
        {
            run_task(editor, state, TaskKind::Lock, chosen.clone());
        }
        if ui
            .add_enabled(any, egui::Button::new("Unlock"))
            .on_hover_text("Give the selected files' locks back")
            .clicked()
        {
            run_task(
                editor,
                state,
                TaskKind::Unlock { force: false },
                chosen.clone(),
            );
        }
        if ui
            .add_enabled(any, egui::Button::new("Check Out"))
            .on_hover_text(
                "Lock lockable Git LFS files, open Perforce files for edit, mark new ones for add",
            )
            .clicked()
        {
            run_task(editor, state, TaskKind::CheckOut, chosen);
        }
        if ui
            .add_enabled(!page.selected.is_empty(), egui::Button::new("Clear"))
            .clicked()
        {
            page.selected.clear();
        }
        if reading {
            ui.spinner();
        }
    });

    if rows.is_empty() {
        ui.label(
            RichText::new(match page.show {
                Show::Changed => "Nothing changed or locked under the asset folder.",
                Show::Locked => "Nothing under the asset folder is locked.",
                Show::Lockable => "No file under the asset folder takes a lock.",
                Show::Everything => "Source control names no file under the asset folder.",
            })
            .weak(),
        );
        return;
    }

    egui::Grid::new("source control files")
        .num_columns(5)
        .striped(true)
        .spacing([10.0, 4.0])
        .show(ui, |ui| {
            let shown_rows = &rows[start..end];
            let mut all = shown_rows
                .iter()
                .all(|status| page.selected.contains(&status.path));
            if ui
                .checkbox(&mut all, "")
                .on_hover_text("Select this page")
                .changed()
            {
                for status in shown_rows {
                    if all {
                        page.selected.insert(status.path.clone());
                    } else {
                        page.selected.remove(&status.path);
                    }
                }
            }
            ui.label(RichText::new("").strong());
            ui.label(RichText::new("File").strong());
            ui.label(RichText::new("Lock").strong());
            ui.label("");
            ui.end_row();
            for status in shown_rows {
                let mut on = page.selected.contains(&status.path);
                if ui.checkbox(&mut on, "").changed() {
                    if on {
                        page.selected.insert(status.path.clone());
                    } else {
                        page.selected.remove(&status.path);
                    }
                }
                let badge = badge_of(status);
                let (letter, color) = badge
                    .as_ref()
                    .map_or((" ".to_owned(), theme::TEXT), |badge| {
                        (badge.letter.clone(), badge.color)
                    });
                let mark = ui.label(
                    RichText::new(letter)
                        .font(FontId::monospace(11.0))
                        .color(color),
                );
                if let Some(badge) = &badge {
                    mark.on_hover_text(&badge.tooltip);
                }
                ui.label(shown(&root, provider, &status.path))
                    .on_hover_text(status.state.name().replace('_', " "));
                match &status.lock {
                    Some(lock) if lock.mine => {
                        ui.label(RichText::new("you").color(theme::OK));
                    }
                    Some(lock) => {
                        ui.label(RichText::new(&lock.owner).color(theme::ERROR));
                    }
                    None if status.lockable => {
                        ui.label(RichText::new("lockable").color(theme::TEXT_TERTIARY));
                    }
                    None => {
                        ui.label("");
                    }
                }
                ui.horizontal(|ui| {
                    let path = vec![provider.root().join(&status.path)];
                    match &status.lock {
                        Some(lock) if lock.mine => {
                            if ui.add_enabled(!busy, egui::Button::new("Unlock")).clicked() {
                                run_task(editor, state, TaskKind::Unlock { force: false }, path);
                            }
                        }
                        Some(_) => {}
                        None => {
                            if status.lockable
                                && ui.add_enabled(!busy, egui::Button::new("Lock")).clicked()
                            {
                                run_task(editor, state, TaskKind::Lock, path.clone());
                            }
                            if provider.kind() == Kind::Perforce
                                && ui
                                    .add_enabled(!busy, egui::Button::new("Check Out"))
                                    .clicked()
                            {
                                run_task(editor, state, TaskKind::CheckOut, path);
                            }
                        }
                    }
                });
                ui.end_row();
            }
        });

    pager(
        ui,
        "files",
        &mut page.page,
        pages,
        start,
        end,
        rows.len(),
        Some(&mut page.per_page),
    );
}

/// Previous and next, the page and the rows shown, and (for the file list) the page size.
#[allow(clippy::too_many_arguments)]
fn pager(
    ui: &mut egui::Ui,
    salt: &str,
    page: &mut usize,
    pages: usize,
    start: usize,
    end: usize,
    total: usize,
    per_page: Option<&mut usize>,
) {
    ui.horizontal(|ui| {
        if ui
            .add_enabled(*page > 0, egui::Button::new("◀ Previous"))
            .clicked()
        {
            *page -= 1;
        }
        ui.label(format!("Page {} of {pages}", *page + 1));
        if ui
            .add_enabled(*page + 1 < pages, egui::Button::new("Next ▶"))
            .clicked()
        {
            *page += 1;
        }
        ui.label(
            RichText::new(format!("{}–{end} of {total}", start + 1)).color(theme::TEXT_TERTIARY),
        );
        if let Some(per_page) = per_page {
            ui.separator();
            egui::ComboBox::from_id_salt(("source control page size", salt))
                .selected_text(format!("{per_page} a page"))
                .show_ui(ui, |ui| {
                    for size in PAGE_SIZES {
                        if ui
                            .selectable_value(per_page, size, format!("{size} a page"))
                            .clicked()
                        {
                            *page = 0;
                        }
                    }
                });
        }
    });
}

fn team_locks(
    ui: &mut egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    provider: &SourceControl,
    page: &mut Page,
) {
    let root = editor.asset_root().to_path_buf();
    ui.add_space(4.0);
    let ask = ui
        .horizontal(|ui| {
            ui.label(
                RichText::new("Team Locks")
                    .font(theme::semibold(12.5))
                    .color(theme::TEXT),
            );
            ui.button("Ask the Server")
                .on_hover_text(match provider.kind() {
                    Kind::Git => "`git lfs locks --verify`: every lock the LFS server holds",
                    Kind::Perforce => "`p4 fstat`: ourLock and otherLock under the asset folder",
                })
                .clicked()
        })
        .inner;
    let locks = editor.server_locks(ask);
    let reading = locks.reading();
    let read_at = locks.read_at;
    let error = locks.error.clone();
    let all: Vec<Lock> = locks.locks.clone();
    if reading {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new("Asking the server…").weak());
        });
    }
    if let Some(error) = error {
        ui.label(RichText::new(error).color(theme::ERROR));
    }
    let Some(read_at) = read_at else {
        if !reading {
            ui.label(
                RichText::new(
                    "The server is asked only when you press Ask the Server; the list above \
                     shows the locks this workspace knows of.",
                )
                .weak(),
            );
        }
        return;
    };
    ui.label(
        RichText::new(format!(
            "{} locks, read {} s ago",
            all.len(),
            read_at.elapsed().as_secs()
        ))
        .color(theme::TEXT_TERTIARY),
    );
    if all.is_empty() {
        return;
    }
    const PER_PAGE: usize = 50;
    let (pages, current) = clamp_page(all.len(), PER_PAGE, page.locks_page);
    page.locks_page = current;
    let start = current * PER_PAGE;
    let end = (start + PER_PAGE).min(all.len());
    let busy = editor.source_task_running();
    egui::Grid::new("source control team locks")
        .num_columns(3)
        .striped(true)
        .spacing([10.0, 4.0])
        .show(ui, |ui| {
            ui.label(RichText::new("File").strong());
            ui.label(RichText::new("Held by").strong());
            ui.label("");
            ui.end_row();
            for lock in &all[start..end] {
                ui.label(shown(&root, provider, &lock.path));
                if lock.mine {
                    ui.label(RichText::new(format!("{} (you)", lock.owner)).color(theme::OK));
                } else {
                    ui.label(RichText::new(&lock.owner).color(theme::ERROR));
                }
                let path = vec![provider.root().join(&lock.path)];
                ui.horizontal(|ui| {
                    if lock.mine {
                        if ui.add_enabled(!busy, egui::Button::new("Unlock")).clicked() {
                            run_task(editor, state, TaskKind::Unlock { force: false }, path);
                        }
                    } else if page.confirm_break.as_deref() == Some(lock.path.as_str()) {
                        ui.label(RichText::new("Break their lock?").color(theme::WARNING));
                        if ui.add_enabled(!busy, egui::Button::new("Yes")).clicked() {
                            run_task(editor, state, TaskKind::Unlock { force: true }, path);
                            page.confirm_break = None;
                        }
                        if ui.button("No").clicked() {
                            page.confirm_break = None;
                        }
                    } else if ui
                        .add_enabled(!busy, egui::Button::new("Break Lock"))
                        .on_hover_text(
                            "Take the lock away from them (Git LFS `--force`; Perforce needs an \
                             admin)",
                        )
                        .clicked()
                    {
                        page.confirm_break = Some(lock.path.clone());
                    }
                });
                ui.end_row();
            }
        });
    pager(
        ui,
        "locks",
        &mut page.locks_page,
        pages,
        start,
        end,
        all.len(),
        None,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_editor_core::source_control::Lock;

    fn status(path: &str, state: FileState, lockable: bool, lock: Option<bool>) -> FileStatus {
        FileStatus {
            path: path.into(),
            state,
            lockable,
            lock: lock.map(|mine| Lock {
                path: path.into(),
                owner: if mine { "Ada".into() } else { "Bo".into() },
                mine,
                id: String::new(),
            }),
        }
    }

    #[test]
    fn the_list_filters_searches_and_sorts() {
        let files = [
            status("assets/b.png", FileState::Unchanged, true, Some(false)),
            status("assets/a.ron", FileState::Modified, false, None),
            status("assets/c.png", FileState::Unchanged, true, None),
            status("assets/d.wav", FileState::Unchanged, false, None),
        ];
        let paths = |show, search| -> Vec<String> {
            rows(&files, show, search)
                .iter()
                .map(|s| s.path.clone())
                .collect()
        };
        assert_eq!(paths(Show::Changed, ""), ["assets/a.ron", "assets/b.png"]);
        assert_eq!(paths(Show::Locked, ""), ["assets/b.png"]);
        assert_eq!(paths(Show::Lockable, ""), ["assets/b.png", "assets/c.png"]);
        assert_eq!(paths(Show::Everything, "").len(), 4);
        assert_eq!(
            paths(Show::Everything, " PNG "),
            ["assets/b.png", "assets/c.png"]
        );
    }

    #[test]
    fn pages_stay_inside_the_list() {
        assert_eq!(clamp_page(0, 50, 3), (1, 0));
        assert_eq!(clamp_page(50, 50, 0), (1, 0));
        assert_eq!(clamp_page(51, 50, 1), (2, 1));
        assert_eq!(
            clamp_page(120, 50, 9),
            (3, 2),
            "a page past the end comes back"
        );
    }
}
