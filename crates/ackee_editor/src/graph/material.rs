//! A material graph's card in the graph panel (Phase 74): whether it compiles on each tier and
//! why not, its parameters and the naga instruction estimate, and the live preview -- the
//! material on a sphere, cube or plane, or the selected node's value -- drawn by the CPU
//! reference evaluator as the graph is edited.

use std::collections::BTreeMap;

use egui::{Color32, TextureHandle, TextureOptions};

use ackee_engine::materials::preview::{
    PreviewImage, PreviewMesh, preview_surface, preview_value, program_for_node,
};
use ackee_engine::materials::{Bindings, CompileOptions, CpuTexture, Program, Tier};

use super::GraphTab;
use crate::icons::Icon;
use crate::theme;
use crate::widgets;

/// The preview's side, in pixels.
const PREVIEW_SIZE: u32 = 96;

/// What the card remembers between frames, in egui's memory by tab.
#[derive(Clone, Default)]
struct PreviewState {
    mesh: PreviewMesh,
    /// The graph's text the picture was drawn from, and the node it showed.
    drawn: Option<(String, Option<u32>, PreviewMesh)>,
    texture: Option<TextureHandle>,
    /// Per tier: the instruction estimate, or why it does not compile.
    status: [Option<Result<usize, String>>; 2],
    parameters: Vec<String>,
}

/// The textures a program's parameters name, loaded for the evaluator from the asset root.
fn bindings(program: &Program, asset_root: &std::path::Path) -> Bindings {
    let mut bindings = Bindings::default();
    for texture in &program.textures {
        let Some(file) = &texture.default else {
            continue;
        };
        if let Ok(image) = ackee_engine::asset::load_image(asset_root.join(file)) {
            bindings.textures[usize::from(texture.slot)] = Some(CpuTexture::from_rgba8(
                image.width,
                image.height,
                &image.rgba8,
                texture.srgb,
            ));
        }
    }
    bindings
}

/// Draws the preview again where the graph, the selection or the mesh changed.
fn refresh(state: &mut PreviewState, tab: &GraphTab, ctx: &egui::Context) {
    let asset = tab.doc.asset().clone();
    let text = asset.to_ron();
    let selected = (tab.selection.len() == 1)
        .then(|| tab.selection.iter().next().map(|n| n.0))
        .flatten();
    let key = (text, selected, state.mesh);
    if state.drawn.as_ref() == Some(&key) {
        return;
    }
    // The asset root: where a material's paths start, above the graph's own folder.
    let asset_root = tab
        .doc
        .path()
        .ancestors()
        .find(|dir| dir.join("level.ron").exists() || dir.join("ackee.toml").exists())
        .unwrap_or_else(|| tab.doc.path().parent().unwrap_or(std::path::Path::new(".")))
        .to_owned();
    let loader = |path: &str| {
        ackee_engine::graph::GraphAsset::load(&asset_root.join(path)).map_err(|e| e.to_string())
    };
    let switches = BTreeMap::new();
    let options = |tier| CompileOptions {
        tier,
        switches: &switches,
        loader: &loader,
    };
    for (i, tier) in [Tier::Full, Tier::Downlevel].into_iter().enumerate() {
        state.status[i] = Some(
            ackee_engine::materials::compile_material(&asset, options(tier))
                .map(|c| c.instructions)
                .map_err(|e| e.to_string()),
        );
    }
    let program = ackee_engine::materials::compile(&asset, options(Tier::Full)).ok();
    state.parameters = program
        .as_ref()
        .map(|p| p.parameters.iter().map(|p| p.name.clone()).collect())
        .unwrap_or_default();
    let time = ctx.input(|i| i.time) as f32;
    let image: Option<PreviewImage> = match selected {
        Some(node) => asset.event_graphs.first().and_then(|graph| {
            let found = graph.nodes.iter().find(|n| n.id.0 == node)?;
            let entry = ackee_engine::graph::material_node(&found.key)?;
            let (_, outputs) = ackee_engine::graph::material_pins(entry, &found.settings);
            let pin = outputs.first()?.0.clone();
            let (program, value) =
                program_for_node(&asset, found.id, &pin, options(Tier::Full)).ok()?;
            let bindings = bindings(&program, &asset_root);
            Some(preview_value(
                &program,
                value,
                &bindings,
                state.mesh,
                PREVIEW_SIZE,
                time,
            ))
        }),
        None => program
            .filter(|p| p.domain == ackee_engine::graph::MaterialDomain::Surface)
            .map(|program| {
                let bindings = bindings(&program, &asset_root);
                preview_surface(&program, &bindings, state.mesh, PREVIEW_SIZE, time)
            }),
    };
    state.texture = image.map(|image| {
        ctx.load_texture(
            format!("material preview {}", tab.id),
            egui::ColorImage::from_rgba_unmultiplied(
                [image.width as usize, image.height as usize],
                &image.rgba8,
            ),
            TextureOptions::LINEAR,
        )
    });
    state.drawn = Some(key);
}

/// The card.
pub(super) fn material_card(ui: &mut egui::Ui, tab: &mut GraphTab) {
    let id = egui::Id::new(("ackee material preview", tab.id));
    let mut state: PreviewState = ui.ctx().data_mut(|d| d.get_temp(id)).unwrap_or_default();
    refresh(&mut state, tab, ui.ctx());
    widgets::card(
        ui,
        "Material",
        Icon::Graph,
        theme::GRAPH,
        "Material",
        None,
        |_| {},
        |ui| {
            for (i, tier) in ["Full", "Downlevel"].into_iter().enumerate() {
                match &state.status[i] {
                    Some(Ok(instructions)) => {
                        ui.label(format!(
                            "{tier}: compiles, about {instructions} instructions"
                        ));
                    }
                    Some(Err(why)) => {
                        ui.colored_label(
                            Color32::from_rgb(230, 120, 100),
                            format!("{tier}: {why}"),
                        );
                    }
                    None => {}
                }
            }
            if !state.parameters.is_empty() {
                ui.weak(format!("Parameters: {}", state.parameters.join(", ")));
            }
            ui.horizontal(|ui| {
                for (mesh, label) in [
                    (PreviewMesh::Sphere, "Sphere"),
                    (PreviewMesh::Cube, "Cube"),
                    (PreviewMesh::Plane, "Plane"),
                ] {
                    if ui.selectable_label(state.mesh == mesh, label).clicked() {
                        state.mesh = mesh;
                    }
                }
            });
            match &state.texture {
                Some(texture) => {
                    ui.image((texture.id(), egui::vec2(192.0, 192.0)));
                    ui.weak(match tab.selection.len() {
                        1 => "The selected node's value",
                        _ => "The material, lit by a fixed light",
                    });
                }
                None => {
                    ui.weak("Select a node to see its value, or wire the output to preview it");
                }
            }
        },
    );
    ui.ctx().data_mut(|d| d.insert_temp(id, state));
}
