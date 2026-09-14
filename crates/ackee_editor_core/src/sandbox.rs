//! A scratch copy of the document with physics, for simulating without touching the edited
//! scene: "simulate selection" drops the selected bodies into place, and the ragdoll panel
//! previews a ragdoll.

use std::sync::Arc;
use std::time::Duration;

use ackee_engine::animation::{Animator, update_animations_fixed};
use ackee_engine::asset::ModelData;
use ackee_engine::ecs::{Entity, World};
use ackee_engine::game::{attach_entity_tree, finish_entity_refs};
use ackee_engine::physics::Physics;
use ackee_engine::ragdoll::{
    Ragdoll, RagdollAsset, RagdollMode, drive_ragdolls, read_back_ragdolls,
};
use ackee_engine::scene::Transform;
use ackee_engine::scene::format::EntityDesc;
use ackee_engine::scene::hierarchy;

use crate::Editor;

pub(crate) const STEP: Duration = Duration::from_micros(16_667);

pub(crate) struct Sandbox {
    pub(crate) world: World,
    /// The top-level entities, in document order.
    roots: Vec<Entity>,
}

impl Sandbox {
    /// Spawns the resolved document (without a renderer: primitive colliders and bodies only)
    /// into a fresh world with physics. `keep_body` says which entities (by document path)
    /// keep their rigid body; the rest become fixed.
    pub(crate) fn new(editor: &Editor, keep_body: impl Fn(&[usize]) -> bool) -> Self {
        let mut world = World::new();
        let mut physics = Physics::default();
        if let Ok(layers) = editor.collision_layers() {
            physics.set_collision_layers(&world, layers);
        }
        world.insert_resource(physics);
        let mut roots = Vec::new();
        for (index, desc) in editor.resolved_entities().iter().enumerate() {
            let mut desc = desc.clone();
            let mut path = vec![index];
            fn strip(
                desc: &mut EntityDesc,
                path: &mut Vec<usize>,
                keep: &impl Fn(&[usize]) -> bool,
            ) {
                if !keep(path) {
                    desc.rigid_body = None;
                }
                for (i, child) in desc.children.iter_mut().enumerate() {
                    path.push(i);
                    strip(child, path, keep);
                    path.pop();
                }
            }
            strip(&mut desc, &mut path, &keep_body);
            let entity = world.spawn();
            attach_entity_tree(&mut world, entity, &desc, editor.asset_root());
            roots.push(entity);
        }
        finish_entity_refs(&mut world);
        Self { world, roots }
    }

    /// The sandbox entity at a document path.
    pub(crate) fn entity_at(&self, path: &[usize]) -> Option<Entity> {
        let (&first, rest) = path.split_first()?;
        let mut entity = *self.roots.get(first)?;
        for &index in rest {
            entity = *hierarchy::children(&self.world, entity).get(index)?;
        }
        Some(entity)
    }

    /// Gives an entity an animator (playing `clip`, or the model's first) and a ragdoll.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn add_ragdoll(
        &mut self,
        entity: Entity,
        model: &ModelData,
        asset: RagdollAsset,
        clip: Option<&str>,
        mode: RagdollMode,
        strength: f32,
        balance: f32,
    ) -> Result<(), String> {
        let skeleton = model.skeleton.clone().ok_or("the model has no skeleton")?;
        let mut animator = Animator::new(Arc::new(skeleton), Arc::new(model.animations.clone()));
        let clip = clip
            .map(str::to_owned)
            .or_else(|| animator.clip_names().next().map(str::to_owned));
        if let Some(clip) = clip {
            animator.play(&clip, 0.0, true);
        }
        animator.update(0.0);
        let mut ragdoll = Ragdoll::new(Arc::new(asset));
        ragdoll.strength = strength;
        ragdoll.balance = balance;
        ragdoll.set_mode(mode, 0.0);
        self.world
            .insert(entity, animator)
            .map_err(|e| e.to_string())?;
        self.world
            .insert(entity, ragdoll)
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Runs `ticks` fixed steps in the game's order.
    pub(crate) fn run(&mut self, ticks: usize) {
        for _ in 0..ticks {
            update_animations_fixed(&mut self.world, STEP.as_secs_f32());
            drive_ragdolls(&mut self.world);
            self.world
                .resource_scope::<Physics, _>(|world, physics| physics.step_fixed(world));
            read_back_ragdolls(&mut self.world, STEP.as_secs_f32());
        }
    }

    /// An entity's transform relative to its parent.
    pub(crate) fn local_transform(&self, entity: Entity) -> Option<Transform> {
        self.world.get::<Transform>(entity).copied()
    }
}
