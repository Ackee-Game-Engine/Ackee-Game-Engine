//! Rendering extras in the engine (Phase 63): lens flares on lights, crowds drawn from vertex
//! animation textures, and a game's own post effects.
//!
//! - A `lens_flare` section puts a [`LensFlare`] on its entity, from its `*.flare.ron` or as it
//!   says inline.
//! - A `vat_crowd` section makes a [`VatCrowd`]: its `*.vat.ron` baked (or the cooked `.vat`
//!   read), the baked mesh and its material uploaded once per asset, and its members placed.
//!   Members play on the fixed step (`time += speed * step`), so a crowd is the same at every
//!   frame rate and in a replay. Each frame their frames are worked out and handed to the
//!   renderer's [`VatRenderer`] in world space.
//! - The environment's `post_effects` are loaded into the renderer, each named by its file's
//!   stem, and their parameters are set by name through [`set_post_parameter`].

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::Arc;

use ackee_asset::vat::{VatAsset, VatClip, bake_model, frames_at};
use ackee_core::math::{Quat, Vec3};
use ackee_core::{FixedTime, Handle};
use ackee_ecs::{Component, Entity, World};
use ackee_render::{GpuMesh, GpuVat, LensFlare, PostEffect, Renderer, VatInstance, VatRenderer};
use ackee_scene::format::MaterialDesc as SceneMaterial;
use ackee_scene::hierarchy::world_transform;
use ackee_scene::render_extras::{
    FlareDesc, LensFlareDesc, PostEffectDesc, VatCrowdDesc, VatSourceDesc,
};

use crate::game::GameAssets;

/// The cooked form of a `*.vat.ron`.
pub fn cooked_name(vat: &str) -> String {
    format!("{vat}.vat")
}

/// Reads a flare section's flare: its asset, else its inline flare, else the default.
pub fn load_flare(asset_root: &Path, desc: &LensFlareDesc) -> Result<LensFlare, String> {
    let flare = match (&desc.flare, &desc.inline) {
        (Some(path), _) => {
            let text = ackee_vfs::read_to_string(asset_root.join(path))
                .map_err(|e| format!("cannot read `{path}`: {e}"))?;
            FlareDesc::parse(&text).map_err(|e| format!("`{path}`: {e}"))?
        }
        (None, Some(inline)) => inline.clone(),
        (None, None) => FlareDesc::default(),
    };
    Ok(LensFlare {
        flare: Arc::new(flare),
        intensity: desc.intensity,
    })
}

/// Bakes a `*.vat.ron` from its model. Returns the asset, the model's path and the primitive.
pub fn bake_vat(asset_root: &Path, vat: &str) -> Result<(VatAsset, String, usize), String> {
    let text = ackee_vfs::read_to_string(asset_root.join(vat))
        .map_err(|e| format!("cannot read `{vat}`: {e}"))?;
    let source = VatSourceDesc::parse(&text).map_err(|e| format!("`{vat}`: {e}"))?;
    let model = ackee_asset::load_gltf(asset_root.join(&source.model))
        .map_err(|e| format!("`{vat}`: cannot load `{}`: {e}", source.model))?;
    let clips: Vec<(String, f32)> = source
        .clips
        .iter()
        .map(|c| (c.name.clone(), c.fps))
        .collect();
    let (asset, primitive) =
        bake_model(&model, source.primitive, &clips).map_err(|e| format!("`{vat}`: {e}"))?;
    Ok((asset, source.model, primitive))
}

/// A baked VAT and the mesh it was baked from, shared by every crowd that names it, and its
/// GPU copies once a renderer has asked for them.
#[derive(Debug, Clone)]
pub struct LoadedVat {
    pub asset: Arc<VatAsset>,
    pub mesh: Arc<ackee_asset::MeshData>,
    /// The model's path and the baked primitive's material slot, for its material.
    pub model: String,
    pub material_slot: Option<usize>,
    pub gpu: Option<(Handle<GpuVat>, Handle<GpuMesh>)>,
}

/// Every VAT loaded, by path.
#[derive(Debug, Default)]
pub struct VatLibrary {
    pub loaded: HashMap<String, LoadedVat>,
}

/// A `vat_crowd` section waiting for its first fixed step, with the entity's own material.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingVatCrowd(pub VatCrowdDesc, pub Option<SceneMaterial>);

impl Component for PendingVatCrowd {}

/// One member of a crowd as it plays.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VatMember {
    /// Relative to the crowd's entity.
    pub position: Vec3,
    /// About +Y, radians.
    pub yaw: f32,
    pub scale: f32,
    /// Index into the asset's clips.
    pub clip: u32,
    /// Seconds into the clip; it loops.
    pub time: f32,
    pub speed: f32,
}

/// A crowd in play. It plays with or without a renderer; one is drawn once a renderer is
/// there ([`draw_vat_crowds`]).
#[derive(Debug, Clone)]
pub struct VatCrowd {
    pub asset: Arc<VatAsset>,
    pub members: Vec<VatMember>,
    /// The `*.vat.ron`, the section's own material and whether it casts shadows: what drawing
    /// it needs.
    vat: String,
    material: Option<SceneMaterial>,
    shadows: bool,
    /// What each member was drawn with last frame, for its motion.
    drawn: Vec<VatInstance>,
}

impl Component for VatCrowd {}

impl VatCrowd {
    /// A crowd of `asset`'s members, drawn (once there is a renderer) from the `vat` it was
    /// loaded from.
    pub fn new(asset: Arc<VatAsset>, members: Vec<VatMember>, vat: &str, shadows: bool) -> Self {
        Self {
            asset,
            members,
            vat: vat.to_owned(),
            material: None,
            shadows,
            drawn: Vec::new(),
        }
    }

    /// A clip's index by name.
    pub fn clip_index(&self, name: &str) -> Option<u32> {
        self.asset
            .clips
            .iter()
            .position(|c| c.name == name)
            .map(|i| i as u32)
    }

    fn clip(&self, index: u32) -> Option<&VatClip> {
        self.asset.clips.get(index as usize)
    }

    /// A hash of every member's clip, time and place, for reports and tests.
    pub fn hash(&self) -> u64 {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for member in &self.members {
            for word in [
                member.clip,
                member.time.to_bits(),
                member.speed.to_bits(),
                member.position.x.to_bits(),
                member.position.z.to_bits(),
            ] {
                hash = (hash ^ u64::from(word)).wrapping_mul(0x0100_0000_01b3);
            }
        }
        hash
    }
}

/// Loads (or finds) a VAT and its mesh: the cooked `.vat` where the pack has one, else baked
/// from its model.
fn load_vat(world: &mut World, asset_root: &Path, vat: &str) -> Result<LoadedVat, String> {
    if let Some(found) = world
        .resource::<VatLibrary>()
        .and_then(|library| library.loaded.get(vat))
    {
        return Ok(found.clone());
    }
    let text = ackee_vfs::read_to_string(asset_root.join(vat))
        .map_err(|e| format!("cannot read `{vat}`: {e}"))?;
    let source = VatSourceDesc::parse(&text).map_err(|e| format!("`{vat}`: {e}"))?;
    let model = ackee_asset::load_gltf(asset_root.join(&source.model))
        .map_err(|e| format!("`{vat}`: cannot load `{}`: {e}", source.model))?;
    let (asset, primitive) = match ackee_vfs::read_packed(asset_root.join(cooked_name(vat))) {
        Some(bytes) => {
            let asset = VatAsset::from_bytes(&bytes.map_err(|e| e.to_string())?)?;
            let primitive = source.primitive.unwrap_or_else(|| {
                model
                    .primitives
                    .iter()
                    .position(|p| !p.mesh.joints.is_empty())
                    .unwrap_or(0)
            });
            (asset, primitive)
        }
        None => {
            let clips: Vec<(String, f32)> = source
                .clips
                .iter()
                .map(|c| (c.name.clone(), c.fps))
                .collect();
            bake_model(&model, source.primitive, &clips).map_err(|e| format!("`{vat}`: {e}"))?
        }
    };
    let (mesh, material_slot) = model
        .primitives
        .get(primitive)
        .map(|p| (p.mesh.clone(), p.material))
        .ok_or_else(|| format!("`{vat}`: the model has no primitive {primitive}"))?;
    if mesh.positions.len() != asset.vertex_count as usize {
        return Err(format!(
            "`{vat}`: baked for {} vertices, the mesh has {}",
            asset.vertex_count,
            mesh.positions.len()
        ));
    }
    let loaded = LoadedVat {
        asset: Arc::new(asset),
        mesh: Arc::new(mesh),
        model: source.model,
        material_slot,
        gpu: None,
    };
    if world.resource::<VatLibrary>().is_none() {
        world.insert_resource(VatLibrary::default());
    }
    if let Some(library) = world.resource_mut::<VatLibrary>() {
        library.loaded.insert(vat.to_owned(), loaded.clone());
    }
    Ok(loaded)
}

/// A loaded VAT's textures and mesh on the GPU, uploaded the first time a crowd of it is drawn.
fn gpu_vat(world: &mut World, vat: &str) -> Option<(Handle<GpuVat>, Handle<GpuMesh>)> {
    let loaded = world.resource::<VatLibrary>()?.loaded.get(vat)?.clone();
    if let Some(gpu) = loaded.gpu {
        return Some(gpu);
    }
    let renderer = world.resource_mut::<Renderer>()?;
    let gpu = (
        renderer.create_vat(&loaded.asset),
        renderer.upload_mesh(&loaded.mesh),
    );
    if let Some(entry) = world
        .resource_mut::<VatLibrary>()
        .and_then(|library| library.loaded.get_mut(vat))
    {
        entry.gpu = Some(gpu);
    }
    Some(gpu)
}

/// The members a section places, their clips found by name (the first clip for none).
pub fn members_of(desc: &VatCrowdDesc, asset: &VatAsset) -> Vec<VatMember> {
    desc.members()
        .into_iter()
        .map(|m| VatMember {
            position: Vec3::from(m.position),
            yaw: m.yaw.to_radians(),
            scale: m.scale,
            clip: asset
                .clips
                .iter()
                .position(|c| c.name == m.clip)
                .unwrap_or(0) as u32,
            time: m.time,
            speed: m.speed,
        })
        .collect()
}

/// Makes waiting crowds: their assets loaded (or baked) and their members placed.
pub fn activate_vat_crowds(world: &mut World) {
    let mut pending: Vec<(Entity, VatCrowdDesc, Option<SceneMaterial>)> = world
        .query_ref::<(Entity, &PendingVatCrowd)>()
        .map(|(e, p)| (e, p.0.clone(), p.1.clone()))
        .collect();
    if pending.is_empty() {
        return;
    }
    pending.sort_by_key(|(e, ..)| e.to_bits());
    let root = world
        .resource::<GameAssets>()
        .map(|a| a.root.clone())
        .unwrap_or_default();
    for (entity, desc, material) in pending {
        world.remove::<PendingVatCrowd>(entity);
        let loaded = match load_vat(world, &root, &desc.vat) {
            Ok(loaded) => loaded,
            Err(error) => {
                ackee_core::log::error!(%error, "a crowd is left out");
                continue;
            }
        };
        let members = members_of(&desc, &loaded.asset);
        let mut crowd = VatCrowd::new(loaded.asset.clone(), members, &desc.vat, desc.shadows);
        crowd.material = material;
        let _ = world.insert(entity, crowd);
        if let Some(walk) = desc.walk.clone() {
            let _ = world.insert(entity, crate::crowds::PendingCrowdWalk(walk));
        }
    }
}

/// Fixed update: every member plays on by the step, in entity order.
pub fn step_vat_crowds(world: &mut World) {
    let step = world
        .resource::<FixedTime>()
        .map_or(1.0 / 60.0, FixedTime::step_secs);
    for (_, crowd) in world.query::<(Entity, &mut VatCrowd)>() {
        for member in &mut crowd.members {
            member.time += member.speed * step;
            // Kept within a loop of the clip, so a crowd that plays all day keeps its precision.
            let clip = crowd
                .asset
                .clips
                .get(member.clip as usize)
                .map_or(0.0, |c| c.frames.saturating_sub(1) as f32 / c.fps.max(1e-3));
            if clip > 0.0 && member.time >= clip * 64.0 {
                member.time = member.time.rem_euclid(clip);
            }
        }
    }
}

/// Gives every crowd without a [`VatRenderer`] one, once there is a renderer to draw with.
fn attach_renderers(world: &mut World) {
    if world.resource::<Renderer>().is_none() {
        return;
    }
    let mut bare: Vec<(Entity, String, Option<SceneMaterial>, bool)> = world
        .query_ref::<(Entity, &VatCrowd)>()
        .filter(|(e, _)| world.get::<VatRenderer>(*e).is_none())
        .map(|(e, c)| (e, c.vat.clone(), c.material.clone(), c.shadows))
        .collect();
    bare.sort_by_key(|(e, ..)| e.to_bits());
    let root = world
        .resource::<GameAssets>()
        .map(|a| a.root.clone())
        .unwrap_or_default();
    for (entity, vat, material, shadows) in bare {
        let Some((gpu_vat, mesh)) = gpu_vat(world, &vat) else {
            continue;
        };
        let Some(loaded) = world
            .resource::<VatLibrary>()
            .and_then(|library| library.loaded.get(&vat))
            .cloned()
        else {
            continue;
        };
        let material = crate::game::crowd_material(
            world,
            &root,
            material.as_ref(),
            &loaded.model,
            loaded.material_slot,
        );
        let _ = world.insert(
            entity,
            VatRenderer {
                vat: gpu_vat,
                mesh,
                material,
                shadows,
                instances: Arc::new(Vec::new()),
            },
        );
    }
}

/// Before the frame is drawn: each crowd's members in world space at their frames, for its
/// [`VatRenderer`].
pub fn draw_vat_crowds(world: &mut World) {
    attach_renderers(world);
    let entities: Vec<Entity> = world
        .query_ref::<(Entity, &VatCrowd)>()
        .map(|(e, _)| e)
        .collect();
    for entity in entities {
        let frame = world_transform(world, entity).unwrap_or_default();
        let Some(crowd) = world.get_mut::<VatCrowd>(entity) else {
            continue;
        };
        let mut instances = Vec::with_capacity(crowd.members.len());
        for (i, member) in crowd.members.iter().enumerate() {
            let Some(clip) = crowd.clip(member.clip) else {
                continue;
            };
            let (a, b, t) = frames_at(clip, member.time, true);
            let position = frame.translation + frame.rotation * (member.position * frame.scale);
            let rotation = frame.rotation * Quat::from_rotation_y(member.yaw);
            let mut instance =
                VatInstance::new(position, rotation, member.scale * frame.scale.x, (a, b, t));
            if let Some(last) = crowd.drawn.get(i) {
                instance.previous_placement = last.placement;
                instance.previous_frames = last.frames;
            }
            instances.push(instance);
        }
        crowd.drawn = instances.clone();
        if let Some(renderer) = world.get_mut::<VatRenderer>(entity) {
            renderer.instances = Arc::new(instances);
        }
    }
}

/// Plays `clip` on member `member` of a crowd from `time` at `speed`; `false` where there is
/// no such crowd, member or clip.
pub fn play(
    world: &mut World,
    entity: Entity,
    member: usize,
    clip: &str,
    time: f32,
    speed: f32,
) -> bool {
    let Some(crowd) = world.get_mut::<VatCrowd>(entity) else {
        return false;
    };
    let Some(clip) = crowd.clip_index(clip) else {
        return false;
    };
    match crowd.members.get_mut(member) {
        Some(m) => {
            m.clip = clip;
            m.time = time;
            m.speed = speed;
            true
        }
        None => false,
    }
}

/// A hash of every named crowd, for game reports.
pub fn crowd_hashes(world: &World) -> BTreeMap<String, u64> {
    world
        .query_ref::<(&ackee_scene::Name, &VatCrowd)>()
        .map(|(name, crowd)| (name.0.clone(), crowd.hash()))
        .collect()
}

/// A post effect's name: its file's stem (`effects/vignette.post.ron` is `vignette`).
pub fn post_effect_name(path: &str) -> String {
    let file = Path::new(path)
        .file_name()
        .and_then(|f| f.to_str())
        .unwrap_or(path);
    file.strip_suffix(".post.ron").unwrap_or(file).to_owned()
}

/// Loads a `*.post.ron` and its shader.
pub fn load_post_effect(asset_root: &Path, path: &str) -> Result<(PostEffectDesc, String), String> {
    let text = ackee_vfs::read_to_string(asset_root.join(path))
        .map_err(|e| format!("cannot read `{path}`: {e}"))?;
    let desc = PostEffectDesc::parse(&text).map_err(|e| format!("`{path}`: {e}"))?;
    let shader = ackee_vfs::read_to_string(asset_root.join(&desc.shader))
        .map_err(|e| format!("`{path}`: cannot read `{}`: {e}", desc.shader))?;
    ackee_render::post_effects::validate_post_effect(&shader)
        .map_err(|e| format!("`{}`: {e}", desc.shader))?;
    Ok((desc, shader))
}

/// One of the scene's post effects as the game holds it: its parameters by name, their
/// values, and whether it runs. The game's copy is what gameplay reads, so a headless run
/// answers as a windowed one does; the renderer is given every change.
#[derive(Debug, Clone, PartialEq)]
pub struct PostEffectState {
    pub parameters: Vec<String>,
    pub values: Vec<[f32; 4]>,
    pub enabled: bool,
}

/// The scene's post effects, by name.
#[derive(Debug, Default, Clone)]
pub struct PostEffects {
    pub effects: BTreeMap<String, PostEffectState>,
}

/// Puts a scene's post effects in place of the last scene's: in the game's copy, and in the
/// renderer where there is one.
pub fn apply_post_effects(world: &mut World, asset_root: &Path, paths: &[String]) {
    let mut state = PostEffects::default();
    let mut effects = Vec::new();
    for path in paths {
        match load_post_effect(asset_root, path) {
            Ok((desc, shader)) => {
                let name = post_effect_name(path);
                let values: Vec<[f32; 4]> =
                    desc.parameters.iter().map(|(_, v)| v.as_vec4()).collect();
                state.effects.insert(
                    name.clone(),
                    PostEffectState {
                        parameters: desc.parameters.iter().map(|(n, _)| n.clone()).collect(),
                        values: values.clone(),
                        enabled: desc.enabled,
                    },
                );
                effects.push((
                    name,
                    PostEffect {
                        stage: desc.stage,
                        order: desc.order,
                        source: shader.into(),
                        parameters: values,
                        enabled: desc.enabled,
                    },
                ));
            }
            Err(error) => ackee_core::log::error!(%error, "a post effect is left out"),
        }
    }
    let previous = world.remove_resource::<PostEffects>().unwrap_or_default();
    if let Some(renderer) = world.resource_mut::<Renderer>() {
        for name in previous.effects.keys() {
            renderer.remove_post_effect(name);
        }
        for (name, effect) in effects {
            if let Err(error) = renderer.add_post_effect(&name, effect) {
                ackee_core::log::error!(%error, effect = %name, "a post effect is left out");
            }
        }
    }
    world.insert_resource(state);
}

/// Sets a post effect's parameter by name; `false` where there is no such effect or parameter.
pub fn set_post_parameter(
    world: &mut World,
    effect: &str,
    parameter: &str,
    value: [f32; 4],
) -> bool {
    let Some(index) = world.resource_mut::<PostEffects>().and_then(|effects| {
        let state = effects.effects.get_mut(effect)?;
        let index = state.parameters.iter().position(|p| p == parameter)?;
        state.values[index] = value;
        Some(index)
    }) else {
        return false;
    };
    if let Some(renderer) = world.resource_mut::<Renderer>() {
        renderer.set_post_effect_parameter(effect, index, value);
    }
    true
}

/// A post effect's parameter by name.
pub fn post_parameter(world: &World, effect: &str, parameter: &str) -> Option<[f32; 4]> {
    let state = world.resource::<PostEffects>()?.effects.get(effect)?;
    let index = state.parameters.iter().position(|p| p == parameter)?;
    state.values.get(index).copied()
}

/// Turns a post effect on or off.
pub fn enable_post_effect(world: &mut World, effect: &str, enabled: bool) -> bool {
    let found = world
        .resource_mut::<PostEffects>()
        .and_then(|effects| effects.effects.get_mut(effect))
        .map(|state| state.enabled = enabled)
        .is_some();
    if found && let Some(renderer) = world.resource_mut::<Renderer>() {
        renderer.set_post_effect_enabled(effect, enabled);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn post_effects_are_named_by_their_files() {
        assert_eq!(post_effect_name("effects/vignette.post.ron"), "vignette");
        assert_eq!(post_effect_name("grain.post.ron"), "grain");
    }
}
