//! The problems panel: what is wrong, in one durable list. Every open graph's compile
//! errors and warnings, each a link to its node; imported models whose source has changed,
//! with a button to reimport them; the warnings of this session's imports and what a walk of
//! the asset directory finds (no licence, a texture too large for a tier or not a multiple of
//! four, a missing map), each a link to its asset; the materials whose textures did not fit the
//! GPU's bindless table, which ray-traced reflections show without their maps, each a link to
//! an entity drawn with it; the GPU features the renderer draws without, each with why (most
//! often a missing DXC on D3D12, Phase 28k); the asset database's findings (Phase 73a, 73e):
//! references that cannot be followed and the `[assets]` rules, each with its asset, line and
//! fix, a link to the asset; and the errors the log has seen, which the status bar shows for
//! six seconds and the console scrolls away.

use ackee_editor_core::Editor;
use ackee_editor_core::graph_editor::section_name;
use ackee_engine::core::Handle;
use ackee_engine::ecs::{Entity, World};
use ackee_engine::graph::{NodeId, Section};
use ackee_engine::render::{Material, MeshParts, MeshRenderer, Renderer, SkinnedMeshRenderer};
use ackee_engine::scene::{Name, SceneEntity};
use egui::{Align2, CornerRadius, FontId, Sense};

use crate::app::{PendingAction, Tab, UiState};
use crate::icons::Icon;
use crate::theme::{self, Severity};
use crate::widgets::{self, ButtonKind};

/// How many of the log's latest errors are listed.
const LOG_ERRORS: usize = 30;

pub fn show(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    let graphs = state.graphs.tabs.len();
    let mut compile_all = false;
    ui.horizontal(|ui| {
        ui.add_enabled_ui(graphs > 0, |ui| {
            compile_all = widgets::button(
                ui,
                Some(Icon::Check),
                "Compile open graphs",
                ButtonKind::Normal,
            )
            .on_hover_text("Graphs also compile when they are saved")
            .clicked();
        });
    });
    if compile_all {
        state.graphs.compile_all(editor);
    }
    ui.add_space(2.0);

    // (tab, title, section, node, message, is an error)
    let mut rows: Vec<(u32, String, Section, Option<NodeId>, String, bool)> = Vec::new();
    for tab in &state.graphs.tabs {
        for diagnostic in &tab.diagnostics {
            rows.push((
                tab.id,
                tab.title().trim_end_matches('*').to_owned(),
                diagnostic.location.section.clone(),
                diagnostic.location.node,
                diagnostic.message.clone(),
                diagnostic.is_error(),
            ));
        }
    }
    // Errors lead: a warning can wait, a graph that does not compile cannot run.
    rows.sort_by_key(|row| !row.5);
    let log_errors: Vec<String> = state
        .log
        .lines()
        .into_iter()
        .filter(|line| Severity::of(line) == Severity::Error)
        .rev()
        .take(LOG_ERRORS)
        .collect();

    let root = editor.asset_root().to_path_buf();
    state.asset.scan_problems(ui.ctx(), &root);
    let asset_rows = !editor.pending_source_changes().is_empty()
        || !state.import_warnings.is_empty()
        || !state.asset.problems.is_empty();
    let mut ray_rows = ray_material_rows(editor.world());
    ray_rows.extend(deferred_rows(editor.world()));
    if state.gpu_features_off.is_none()
        && let Some(renderer) = editor.world().resource::<Renderer>()
    {
        state.gpu_features_off = Some(renderer.features_off());
    }
    let gpu_rows = state.gpu_features_off.clone().unwrap_or_default();
    // The asset database's checks, as of its file watcher's last look (errors first).
    let mut rule_rows = editor.asset_problems();
    rule_rows.sort_by_key(|p| !p.error);
    if rows.is_empty()
        && log_errors.is_empty()
        && !asset_rows
        && ray_rows.is_empty()
        && gpu_rows.is_empty()
        && rule_rows.is_empty()
    {
        widgets::empty_state(
            ui,
            Icon::Check,
            "No problems",
            "Compile errors and warnings from open graphs list here and jump to their node, and so do import problems, changed sources and the errors the log has seen.",
        );
        return;
    }

    let mut go_to = None;
    let mut open_console = false;
    let mut select = None;
    let mut select_asset: Option<String> = None;
    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            for (index, (_, graph, section, _, message, error)) in rows.iter().enumerate() {
                let place = format!("{graph} / {}", section_name(section));
                let color = if *error { theme::ERROR } else { theme::WARNING };
                if row(ui, color, message, &place).clicked() {
                    go_to = Some(index);
                }
            }
            if asset_rows {
                if !rows.is_empty() {
                    ui.add_space(6.0);
                }
                crate::asset::problems(ui, editor, state);
            }
            if !ray_rows.is_empty() {
                if !rows.is_empty() || asset_rows {
                    ui.add_space(6.0);
                }
                for ray_row in &ray_rows {
                    if row(ui, theme::WARNING, &ray_row.message, &ray_row.place).clicked() {
                        select = ray_row.entity;
                    }
                }
            }
            if !rule_rows.is_empty() {
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new("ASSET RULES")
                        .monospace()
                        .size(9.5)
                        .color(theme::TEXT_TERTIARY),
                );
                for problem in &rule_rows {
                    let color = if problem.error {
                        theme::ERROR
                    } else {
                        theme::WARNING
                    };
                    let place = match problem.line {
                        Some(line) => format!("{}:{line}", problem.asset),
                        None => problem.asset.clone(),
                    };
                    let message = format!("{} -- {}", problem.message, problem.fix);
                    if row(ui, color, &message, &place)
                        .on_hover_text(format!("{}: {}", problem.rule.label(), problem.fix))
                        .clicked()
                    {
                        select_asset = Some(problem.asset.clone());
                    }
                }
            }
            if !gpu_rows.is_empty() {
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new("THIS GPU")
                        .monospace()
                        .size(9.5)
                        .color(theme::TEXT_TERTIARY),
                );
                for (feature, why) in &gpu_rows {
                    row(
                        ui,
                        theme::WARNING,
                        &format!("{feature} is off: {why}"),
                        feature,
                    );
                }
            }
            if !log_errors.is_empty() {
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new("FROM THE LOG")
                        .monospace()
                        .size(9.5)
                        .color(theme::TEXT_TERTIARY),
                );
                for line in &log_errors {
                    if row(ui, theme::ERROR, line, "console").clicked() {
                        open_console = true;
                    }
                }
            }
        });

    if let Some(index) = go_to {
        let (tab, _, section, node, _, _) = rows.swap_remove(index);
        state.pending = Some(PendingAction::FocusGraphNode { tab, section, node });
    }
    if open_console {
        state.pending = Some(PendingAction::ShowTab(Tab::Console));
    }
    if let Some(entity) = select {
        editor.select(Some(entity));
    }
    if let Some(asset) = select_asset {
        let path = editor.asset_root().join(&asset);
        state.content_dir = path.parent().map(std::path::Path::to_path_buf);
        state.content_listing = None;
        crate::asset::select(editor, state, path);
        state.pending = Some(PendingAction::ShowTab(Tab::Content));
    }
}

/// A material the renderer drew without its maps in ray-traced reflections, as the panel
/// lists it.
#[derive(Debug, Clone, PartialEq)]
struct RayMaterialRow {
    message: String,
    /// The entity it names: the first drawn with the material, where one is.
    place: String,
    entity: Option<Entity>,
}

/// The materials whose textures were past the GPU's bindless limit the last time a frame
/// traced ([`Renderer::ray_materials_without_maps`]), each named by an entity drawn with it.
/// Empty without a renderer, on a GPU that does not trace, and on every scene a desktop GPU's
/// limit holds, which is all but the very largest.
fn ray_material_rows(world: &World) -> Vec<RayMaterialRow> {
    let Some(renderer) = world.resource::<Renderer>() else {
        return Vec::new();
    };
    let dropped = renderer.ray_materials_without_maps();
    if dropped.is_empty() {
        return Vec::new();
    }
    let limit = renderer.ray_texture_limit().unwrap_or(0);
    dropped
        .iter()
        .map(|&material| {
            let entity = entities_drawn_with(world, material).into_iter().next();
            let (name, asset) = entity.map_or((None, None), |entity| describe(world, entity));
            let what = match (&name, &asset) {
                (_, Some(asset)) => format!("The material {asset}"),
                (Some(name), None) => format!("The material on {name}"),
                (None, None) => format!("Material {}", material.index()),
            };
            RayMaterialRow {
                message: format!(
                    "{what} has textures past this GPU's bindless limit of {limit}: ray-traced \
                     reflections show it with its base colour and factors, without its maps"
                ),
                place: name.unwrap_or_else(|| format!("material {}", material.index())),
                entity,
            }
        })
        .collect()
}

/// What the deferred pipeline draws forward, and a frame that asked for it and drew forward
/// (ADR 0069): shown only while a frame asks for deferred.
fn deferred_rows(world: &World) -> Vec<RayMaterialRow> {
    let Some(renderer) = world.resource::<Renderer>() else {
        return Vec::new();
    };
    let stats = renderer.stats().deferred;
    if !stats.asked {
        return Vec::new();
    }
    let mut rows = Vec::new();
    if let Some(why) = stats.fallback {
        rows.push(RayMaterialRow {
            message: format!(
                "Deferred was asked for and the frame drew forward: {}",
                why.reason()
            ),
            place: "deferred pipeline".to_owned(),
            entity: None,
        });
    }
    for (material, why) in renderer.non_deferrable_materials() {
        let entity = entities_drawn_with(world, material).into_iter().next();
        let (name, asset) = entity.map_or((None, None), |entity| describe(world, entity));
        let what = match (&name, &asset) {
            (_, Some(asset)) => format!("The material {asset}"),
            (Some(name), None) => format!("The material on {name}"),
            (None, None) => format!("Material {}", material.index()),
        };
        rows.push(RayMaterialRow {
            message: format!("{what} draws forward in the deferred pipeline: {why}"),
            place: name.unwrap_or_else(|| format!("material {}", material.index())),
            entity,
        });
    }
    rows
}

/// The entities drawn with `material`, in the world's order: as a mesh's material, a skinned
/// mesh's, or one of a model's further primitives.
fn entities_drawn_with(world: &World, material: Handle<Material>) -> Vec<Entity> {
    let mut entities: Vec<Entity> = world
        .query_ref::<(Entity, &MeshRenderer)>()
        .filter(|(_, renderer)| renderer.material == material)
        .map(|(entity, _)| entity)
        .collect();
    entities.extend(
        world
            .query_ref::<(Entity, &SkinnedMeshRenderer)>()
            .filter(|(_, renderer)| renderer.material == material)
            .map(|(entity, _)| entity),
    );
    entities.extend(
        world
            .query_ref::<(Entity, &MeshParts)>()
            .filter(|(_, parts)| parts.parts.iter().any(|part| part.material == material))
            .map(|(entity, _)| entity),
    );
    entities
}

/// An entity's name, and the material file its scene entry dresses it in, where it has them.
fn describe(world: &World, entity: Entity) -> (Option<String>, Option<String>) {
    let name = world
        .get::<Name>(entity)
        .map(|name| name.0.clone())
        .or_else(|| {
            world
                .get::<SceneEntity>(entity)
                .and_then(|scene| scene.source.name.clone())
        });
    let asset = world
        .get::<SceneEntity>(entity)
        .and_then(|scene| scene.source.material.as_ref()?.asset.clone());
    (name, asset)
}

/// One problem: its severity's dot, what it says, and where it is.
pub(crate) fn row(
    ui: &mut egui::Ui,
    color: egui::Color32,
    message: &str,
    place: &str,
) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), theme::ROW), Sense::click());
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(theme::RADIUS), theme::HOVER);
    }
    let painter = ui.painter().with_clip_rect(rect);
    painter.circle_filled(egui::pos2(rect.left() + 10.0, rect.center().y), 3.5, color);
    let place_rect = painter.text(
        egui::pos2(rect.right() - 8.0, rect.center().y),
        Align2::RIGHT_CENTER,
        place,
        FontId::monospace(10.0),
        theme::TEXT_TERTIARY,
    );
    ui.painter()
        .with_clip_rect(egui::Rect::from_min_max(
            rect.min,
            egui::pos2(place_rect.left() - 10.0, rect.bottom()),
        ))
        .text(
            egui::pos2(rect.left() + 22.0, rect.center().y),
            Align2::LEFT_CENTER,
            message,
            FontId::proportional(12.5),
            theme::TEXT_SECONDARY,
        );
    response.on_hover_text(message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_engine::render::{GpuMesh, MeshPart};

    /// A material is named by the first entity drawn with it, whichever way it is drawn.
    #[test]
    fn a_dropped_material_is_named_by_an_entity_drawn_with_it() {
        let mut world = World::new();
        let mesh: Handle<GpuMesh> = Handle::from_bits(1);
        let first: Handle<Material> = Handle::from_bits(7);
        let second: Handle<Material> = Handle::from_bits(8);
        let other: Handle<Material> = Handle::from_bits(9);
        let crate_entity = world.spawn_bundle((
            Name("Crate".into()),
            MeshRenderer {
                mesh,
                material: first,
            },
        ));
        let character = world.spawn_bundle((
            Name("Ada".into()),
            MeshRenderer {
                mesh,
                material: other,
            },
            MeshParts {
                parts: vec![MeshPart {
                    mesh,
                    material: second,
                }],
            },
        ));
        assert_eq!(entities_drawn_with(&world, first), vec![crate_entity]);
        assert_eq!(entities_drawn_with(&world, second), vec![character]);
        assert_eq!(describe(&world, character), (Some("Ada".into()), None));
        assert!(entities_drawn_with(&world, Handle::from_bits(99)).is_empty());
        // No renderer, no rows.
        assert!(ray_material_rows(&world).is_empty());
    }
}
