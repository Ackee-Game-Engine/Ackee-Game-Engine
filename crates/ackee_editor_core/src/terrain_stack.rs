//! A terrain's layer stack in the editor (Phase 51a and 51h): listing it, changing it as one
//! undo step that also carries the tiles it rebuilt, sculpting into its selected paint layer,
//! and collapsing it.
//!
//! Each stacked terrain keeps its [`StackContext`] between edits: the files the stack names
//! and its generator graphs with their water already routed. A change then rebuilds only the
//! tiles it can reach ([`StackContext::changed_tiles`], and [`StackContext::refresh`] for a
//! file that changed on disk), and a stroke recorded into a paint layer is checked against the
//! stack's own evaluation of the tiles it touched, so what the editor shows is always what a
//! rebuild gives.

use std::path::{Path, PathBuf};

use ackee_engine::ecs::Entity;
use ackee_engine::terragen::stack::{StackContext, Tiles, collapse};
use ackee_engine::terrain::{StackLayer, StackSource, TerrainAsset, TileData, TileRect};

use crate::editor::Editor;
use crate::history::Edit;
use crate::terrain::TerrainPatchData;

/// A tile and what it held before a change, by its coordinates.
pub(crate) type TileBefore = ((u32, u32), TileData);

impl Editor {
    /// An entity's terrain's layer stack, bottom first (empty for a terrain that is just its
    /// tiles).
    pub fn terrain_stack(&mut self, entity: Entity) -> Result<Vec<StackLayer>, String> {
        Ok(self.terrain_manifest(entity)?.stack)
    }

    /// The paint layer sculpting and painting write into, by index in the stack.
    pub fn selected_terrain_layer(&self) -> Option<usize> {
        self.terrain_layer
    }

    pub fn select_terrain_layer(&mut self, layer: Option<usize>) {
        self.terrain_layer = layer;
    }

    /// The stack's context for a terrain, read on first use and kept; its files are read again
    /// (keeping what has not changed). Returns the tiles the changed files reach.
    fn stack_context(
        &mut self,
        entity: Entity,
        asset: &Path,
        stack: &[StackLayer],
    ) -> Result<Tiles, String> {
        let desc = self
            .terrain_desc(entity)
            .ok_or("the entity has no terrain")?;
        let manifest_path = self.terrain_document(asset)?.path().to_path_buf();
        let tiles = self.terrain_document(asset)?.manifest().tiles;
        let fresh = self.terrain_contexts.get(asset).is_none_or(|context| {
            context.world_size != desc.world_size || context.frame.height_range != desc.height_scale
        });
        if fresh {
            let context = StackContext::load(
                &manifest_path,
                stack,
                tiles,
                desc.world_size,
                desc.height_scale,
            )?;
            self.terrain_contexts.insert(asset.to_path_buf(), context);
            return Ok(None);
        }
        self.terrain_contexts
            .get_mut(asset)
            .expect("kept above")
            .refresh(stack)
    }

    /// Replaces an entity's terrain's stack and rebuilds the tiles the change reaches from it:
    /// one undo step holding the stack and every tile that changed. Returns the tiles that
    /// changed.
    pub fn set_terrain_stack(
        &mut self,
        entity: Entity,
        stack: Vec<StackLayer>,
        label: &str,
    ) -> Result<Vec<(u32, u32)>, String> {
        self.change_terrain_stack(entity, stack, label, false)
    }

    fn change_terrain_stack(
        &mut self,
        entity: Entity,
        stack: Vec<StackLayer>,
        label: &str,
        everything: bool,
    ) -> Result<Vec<(u32, u32)>, String> {
        self.require_editing()?;
        self.finish_terrain_stroke();
        let (asset, _) = self.terrain_placement(entity)?;
        let before = self.terrain_document(&asset)?.manifest().stack.clone();
        let (mut terrain, manifest_path) = self.terrain_snapshot(&asset)?;
        terrain.manifest.stack = stack.clone();
        let mut edits = vec![Edit::TerrainStack {
            terrain: asset.clone(),
            before: before.clone(),
            after: stack.clone(),
        }];
        let changed = if stack.is_empty() {
            Vec::new()
        } else {
            let mut reach = self.stack_context(entity, &asset, &stack)?;
            let context = self.terrain_contexts.get_mut(&asset).expect("made above");
            if everything || before.is_empty() {
                reach = None;
            }
            if reach.is_some() {
                ackee_engine::terragen::stack::union_tiles(
                    &mut reach,
                    context.changed_tiles(&before, &stack),
                );
            }
            let only: Option<Vec<(u32, u32)>> = reach.map(|set| set.into_iter().collect());
            let changed = context.rebuild(&mut terrain, only.as_deref())?;
            if let Some(biome) = &context.biome {
                let path = ackee_engine::terrain::biome_path(&manifest_path);
                biome
                    .save(&path)
                    .map_err(|e| format!("cannot write `{}`: {e}", path.display()))?;
            }
            changed
        };
        let doc = self.terrain_document(&asset)?;
        doc.set_stack(stack);
        let mut refreshed = Vec::new();
        for &tile in &changed {
            let rect = TileRect::FULL;
            let original = doc.tile(tile).clone();
            let rebuilt = terrain.tile(tile.0, tile.1).clone();
            edits.push(Edit::TerrainPatch {
                terrain: asset.clone(),
                tile,
                rect,
                before: TerrainPatchData::capture(&original, rect, true),
                after: TerrainPatchData::capture(&rebuilt, rect, true),
            });
            doc.replace_tile(tile, rebuilt);
            refreshed.push((tile, rect));
        }
        self.refresh_terrain(&asset, &refreshed);
        self.history.push(Edit::Batch(edits), label, None);
        Ok(changed)
    }

    /// Rebuilds every tile from the stack as it is (after one of the files it names changed: a
    /// graph, a spline, rules or a scatter).
    pub fn rebuild_terrain_stack(&mut self, entity: Entity) -> Result<Vec<(u32, u32)>, String> {
        let stack = self.terrain_stack(entity)?;
        self.change_terrain_stack(entity, stack, "Rebuild terrain", true)
    }

    /// Gives a terrain without a stack one: a base paint layer holding its tiles as they are,
    /// which is selected for sculpting.
    pub fn start_terrain_stack(&mut self, entity: Entity) -> Result<(), String> {
        if !self.terrain_stack(entity)?.is_empty() {
            return Ok(());
        }
        let (asset, _) = self.terrain_placement(entity)?;
        let (terrain, manifest_path) = self.terrain_snapshot(&asset)?;
        let base = ackee_engine::terragen::stack::base_layer(&manifest_path, &terrain, "Base")?;
        self.set_terrain_stack(entity, vec![base], "Start a layer stack")?;
        self.terrain_layer = Some(0);
        Ok(())
    }

    /// Adds a layer at `index` (the top for `None`).
    pub fn add_terrain_layer(
        &mut self,
        entity: Entity,
        layer: StackLayer,
        index: Option<usize>,
    ) -> Result<Vec<(u32, u32)>, String> {
        self.start_terrain_stack(entity)?;
        let mut stack = self.terrain_stack(entity)?;
        let at = index.unwrap_or(stack.len()).min(stack.len());
        let label = format!("Add terrain layer {}", layer.name);
        stack.insert(at, layer);
        self.set_terrain_stack(entity, stack, &label)
    }

    /// Flattens the stack into one base layer holding what it evaluates to.
    pub fn collapse_terrain_stack(&mut self, entity: Entity) -> Result<(), String> {
        let (asset, _) = self.terrain_placement(entity)?;
        let (mut terrain, manifest_path) = self.terrain_snapshot(&asset)?;
        collapse(&manifest_path, &mut terrain)?;
        let stack = terrain.manifest.stack.clone();
        self.set_terrain_stack(entity, stack, "Collapse terrain layers")?;
        self.terrain_layer = Some(0);
        Ok(())
    }

    /// The props the stack's scatter layers place, in the terrain's space (metres from its
    /// −X −Z corner).
    pub fn terrain_scatter_props(
        &mut self,
        entity: Entity,
    ) -> Result<Vec<ackee_engine::terragen::apply::Prop>, String> {
        let (asset, _) = self.terrain_placement(entity)?;
        let (terrain, _) = self.terrain_snapshot(&asset)?;
        if terrain.manifest.stack.is_empty() {
            return Ok(Vec::new());
        }
        self.stack_context(entity, &asset, &terrain.manifest.stack)?;
        self.terrain_contexts[&asset].props(&terrain)
    }

    /// Adds scattered props to the scene as children of one group entity (one undo step).
    pub fn place_scatter_props(
        &mut self,
        entity: Entity,
        props: &[ackee_engine::terragen::apply::Prop],
    ) -> Result<Entity, String> {
        let (_, placement) = self.terrain_placement(entity)?;
        let [width, depth] = placement.layout.extent();
        let corner =
            placement.origin - ackee_engine::core::math::Vec3::new(width * 0.5, 0.0, depth * 0.5);
        let children = props
            .iter()
            .map(|prop| {
                let (tilt, lean) = (prop.tilt.0.to_degrees(), prop.tilt.1);
                ackee_engine::scene::format::EntityDesc {
                    prefab: Some(prop.prefab.clone()),
                    transform: ackee_engine::scene::format::TransformDesc {
                        translation: [
                            corner.x + prop.position[0],
                            corner.y + prop.position[1],
                            corner.z + prop.position[2],
                        ],
                        rotation: [tilt * lean.cos(), prop.yaw.to_degrees(), tilt * lean.sin()],
                        scale: [prop.scale; 3],
                        ..Default::default()
                    },
                    // The layer's impostor (Phase 51g), over the prefab's own where it has one.
                    impostor: prop.impostor,
                    ..Default::default()
                }
            })
            .collect();
        let group = ackee_engine::scene::format::EntityDesc {
            name: Some("Scattered props".into()),
            children,
            ..Default::default()
        };
        self.create(group, "Place scattered props")
    }

    /// The terrain as the editor has it (every tile loaded), and its manifest's full path.
    fn terrain_snapshot(&mut self, asset: &Path) -> Result<(TerrainAsset, PathBuf), String> {
        let doc = self.terrain_document(asset)?;
        doc.load_all_tiles()?;
        let manifest = doc.manifest().clone();
        let mut terrain = TerrainAsset::new(manifest.tiles, manifest.layers.clone());
        for (x, z) in manifest.tile_coords() {
            *terrain.tile_mut(x, z) = doc.tile((x, z)).clone();
        }
        terrain.manifest = manifest;
        Ok((terrain, doc.path().to_path_buf()))
    }

    /// Applies a stack edit from undo or redo: the stack alone (its tiles come back by the
    /// patches beside it).
    pub(crate) fn apply_terrain_stack(
        &mut self,
        terrain: &Path,
        stack: &[StackLayer],
    ) -> Result<(), String> {
        self.terrain_document(terrain)?.set_stack(stack.to_vec());
        Ok(())
    }

    /// After a stroke on a stacked terrain: what it changed goes into the selected paint
    /// layer, so the stack still says what the terrain is. The tiles it touched (and their
    /// neighbours, whose edges rules read) are then made the stack's own evaluation, which they
    /// already are unless a layer above the selected one changes the same ground. Returns the
    /// stack edit and the tiles that evaluation changed, with what they were before it.
    pub(crate) fn record_stroke_in_layer(
        &mut self,
        asset: &Path,
        touched: &[TileBefore],
    ) -> (Option<Edit>, Vec<TileBefore>) {
        let Some(index) = self.terrain_layer else {
            return (None, Vec::new());
        };
        let Some(doc) = self.terrains.get(asset) else {
            return (None, Vec::new());
        };
        let before = doc.manifest().stack.clone();
        if !before
            .get(index)
            .is_some_and(|layer| matches!(layer.source, StackSource::Paint { .. }))
        {
            return (None, Vec::new());
        }
        let Some(entity) = self.terrain_entity_of(asset) else {
            return (None, Vec::new());
        };
        if let Err(error) = self.stack_context(entity, asset, &before) {
            ackee_engine::core::log::error!(%error, "cannot read the terrain's stack");
            return (None, Vec::new());
        }
        let mut after = before.clone();
        {
            let doc = &self.terrains[asset];
            let context = self.terrain_contexts.get_mut(asset).expect("made above");
            for (tile, original) in touched {
                let current = doc.tile(*tile);
                if let Err(error) =
                    context.record_stroke(&mut after, index, *tile, original, current)
                {
                    ackee_engine::core::log::error!(
                        %error,
                        "cannot record the stroke in its layer"
                    );
                    return (None, Vec::new());
                }
            }
        }
        // The tiles the stroke reached and their neighbours, as the stack now gives them.
        let (width, depth) = self.terrains[asset].manifest().tiles;
        let mut check: Vec<(u32, u32)> = touched
            .iter()
            .flat_map(|((x, z), _)| {
                let (x, z) = (*x, *z);
                (z.saturating_sub(1)..=(z + 1).min(depth - 1)).flat_map(move |z| {
                    (x.saturating_sub(1)..=(x + 1).min(width - 1)).map(move |x| (x, z))
                })
            })
            .collect();
        check.sort_unstable();
        check.dedup();
        let mut evaluated = Vec::new();
        for &(x, z) in &check {
            let Some(doc) = self.terrains.get_mut(asset) else {
                continue;
            };
            if doc.load(x, z).is_err() {
                continue;
            }
            let keep = doc.tile((x, z)).clone();
            match self.terrain_contexts[asset].evaluate_tile(&after, x, z) {
                Ok(working) => {
                    let tile = working.into_tile(&keep);
                    if tile != keep {
                        evaluated.push(((x, z), keep, tile));
                    }
                }
                Err(error) => {
                    ackee_engine::core::log::error!(
                        %error,
                        "cannot evaluate the terrain's stack"
                    );
                }
            }
        }
        let doc = self.terrains.get_mut(asset).expect("open");
        doc.set_stack(after.clone());
        let mut changed = Vec::new();
        for (tile, old, new) in evaluated {
            doc.replace_tile(tile, new);
            changed.push((tile, old));
        }
        (
            Some(Edit::TerrainStack {
                terrain: asset.to_path_buf(),
                before,
                after,
            }),
            changed,
        )
    }

    /// The entity whose terrain a manifest is.
    fn terrain_entity_of(&self, asset: &Path) -> Option<Entity> {
        self.terrain_entities().into_iter().find(|&entity| {
            self.terrain_desc(entity)
                .is_some_and(|desc| Path::new(&desc.asset) == asset)
        })
    }
}
