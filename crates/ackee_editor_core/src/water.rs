//! Water in the editor (Phase 52h): bodies made from the preset library and changed as one
//! undo step each; what the world draws and floats on follows the file.

use std::path::{Path, PathBuf};

use ackee_engine::core::math::Vec3;
use ackee_engine::ecs::Entity;
use ackee_engine::scene::format::{EntityDesc, TransformDesc};
use ackee_engine::scene::water::WaterBodyDesc;
use ackee_engine::water::WaterBodyComponent;
use ackee_engine::water_core::WaterBody;

use crate::editor::Editor;
use crate::history::Edit;

impl Editor {
    /// Writes `water/<name>.water.ron` and adds an entity placing it at `at`: one undo step.
    pub fn create_water(
        &mut self,
        name: &str,
        body: &WaterBody,
        at: Vec3,
    ) -> Result<Entity, String> {
        self.require_editing()?;
        if name.is_empty() || name.contains(['/', '\\', '.']) {
            return Err(format!("`{name}` is not a water body's name"));
        }
        let relative = PathBuf::from(format!("water/{name}.water.ron"));
        let full = self.asset_root().join(&relative);
        if full.exists() {
            return Err(format!("`{}` already exists", relative.display()));
        }
        self.perform(
            Edit::File {
                path: relative.clone(),
                before: None,
                after: Some(body.to_ron()),
            },
            &format!("Create water {name}"),
            None,
        )?;
        let desc = EntityDesc {
            name: Some(name.to_owned()),
            transform: TransformDesc {
                translation: at.to_array(),
                ..Default::default()
            },
            water_body: Some(WaterBodyDesc {
                asset: relative.to_string_lossy().replace('\\', "/"),
            }),
            ..Default::default()
        };
        let entity = self.create(desc, &format!("Place water {name}"))?;
        self.history.seal();
        Ok(entity)
    }

    /// An entity's water body, as its file says.
    pub fn water_body(&self, entity: Entity) -> Option<(String, WaterBody)> {
        let water = self.world().get::<WaterBodyComponent>(entity)?;
        Some((water.asset.clone(), water.body.clone()))
    }

    /// Rewrites an entity's water file: one undo step, and the world follows.
    pub fn set_water(&mut self, entity: Entity, body: &WaterBody) -> Result<(), String> {
        self.require_editing()?;
        let (asset, _) = self
            .water_body(entity)
            .ok_or("the entity is not a body of water")?;
        let relative = PathBuf::from(&asset);
        let before = std::fs::read_to_string(self.asset_root().join(&relative)).ok();
        self.perform(
            Edit::File {
                path: relative,
                before,
                after: Some(body.to_ron()),
            },
            "Change water",
            None,
        )?;
        self.history.seal();
        Ok(())
    }

    /// After a water file was written (or undone): every entity placing it takes the new
    /// body, and its surface is drawn anew.
    pub(crate) fn refresh_water(&mut self, path: &Path) {
        let asset = path.to_string_lossy().replace('\\', "/");
        let Ok(text) = std::fs::read_to_string(self.asset_root().join(path)) else {
            return;
        };
        let Ok(body) = WaterBody::parse(&text) else {
            return;
        };
        let entities: Vec<Entity> = self
            .world()
            .query_ref::<(Entity, &WaterBodyComponent)>()
            .filter(|(_, water)| water.asset == asset)
            .map(|(entity, _)| entity)
            .collect();
        for entity in entities {
            let world = self.world_mut();
            let _ = world.insert(
                entity,
                WaterBodyComponent {
                    asset: asset.clone(),
                    body: body.clone(),
                },
            );
            let _ = world.remove::<ackee_engine::render::water::WaterSurface>(entity);
        }
    }
}
