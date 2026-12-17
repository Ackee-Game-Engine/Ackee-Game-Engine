//! The reflected engine components gameplay code can reach by name: the scene crate's
//! (`Transform`, `Name`) plus rendering and physics components.
//!
//! Each component is mirrored by a small reflected struct of the fields that make sense to
//! read and write at runtime. Physics bodies and colliders are read-only here: rapier owns
//! their state once they exist.

use ackee_ecs::{Component, Entity, World};
use ackee_net::Replicated;
use ackee_physics::{CharacterController, Collider, RigidBody};
use ackee_reflect::{PropertyValue, Reflect};
use ackee_render::animation::Animator;
use ackee_render::{
    Appearance, Camera, Camera2d, DirectionalLight, Heat, Highlight, HighlightMode,
    MaterialParameter, ParticleEmitter, PlanarReflection, PointLight, Portal, SpotLight, Sprite,
    Visibility,
};
use ackee_scene::format::{CharacterControllerDesc, ParticlesDesc, ReplicatedDesc, RigidBodyDesc};
use ackee_scene::{EngineComponent, EngineComponents};
use ackee_terrain::{StreamingSource, Terrain};

use crate::cine_cameras::CineCamera;

/// The registry with every reflected engine component.
pub fn engine_components() -> EngineComponents {
    let mut registry = EngineComponents::with_scene_components();
    registry.register(mirrored::<Camera, CameraFields>("Camera"));
    registry.register(mirrored::<Camera2d, Camera2dFields>("Camera2d"));
    registry.register(mirrored::<DirectionalLight, LightFields>(
        "DirectionalLight",
    ));
    registry.register(mirrored::<PointLight, PointLightFields>("PointLight"));
    registry.register(mirrored::<SpotLight, SpotLightFields>("SpotLight"));
    registry.register(mirrored::<Sprite, SpriteFields>("Sprite"));
    registry.register(mirrored::<MaterialParameter, MaterialParameterFields>(
        "MaterialParameter",
    ));
    registry.register(mirrored::<ParticleEmitter, EmitterFields>(
        "ParticleEmitter",
    ));
    registry.register(mirrored::<Animator, AnimatorFields>("Animator"));
    registry.register(mirrored::<Replicated, ReplicatedDesc>("Replicated"));
    registry.register(read_only::<RigidBody, RigidBodyDesc>("RigidBody"));
    registry.register(read_only::<Collider, ColliderFields>("Collider"));
    registry.register(read_only::<CharacterController, ControllerFields>(
        "CharacterController",
    ));
    registry.register(read_only::<Terrain, TerrainFields>("Terrain"));
    registry.register(mirrored::<StreamingSource, StreamingSourceFields>(
        "StreamingSource",
    ));
    registry.register(visibility());
    registry.register(appearance());
    registry.register(heat());
    registry.register(highlight());
    registry.register(mirrored::<Portal, PortalFields>("Portal"));
    registry.register(mirrored::<PlanarReflection, PlanarReflectionFields>(
        "PlanarReflection",
    ));
    registry.register(mirrored::<CineCamera, CineCameraFields>("CineCamera"));
    registry
}

/// A cinematic camera's keyable numbers (Phase 81b): what a sequence's tracks move a dolly,
/// a crane, a focus pull and a handheld shake by.
#[derive(Debug, Clone, Default, PartialEq, Reflect)]
struct CineCameraFields {
    /// Where along its rail, 0 to 1.
    #[reflect(label = "Rail position", range(0.0, 1.0))]
    rail_position: f32,
    /// Degrees the crane's arm is turned.
    #[reflect(label = "Crane yaw")]
    crane_yaw: f32,
    /// Degrees the crane's arm is raised.
    #[reflect(label = "Crane lift", range(-90.0, 90.0))]
    crane_lift: f32,
    /// The crane's arm, metres.
    #[reflect(label = "Crane arm", step = 0.1)]
    crane_arm: f32,
    /// Metres added to the focus target's distance.
    #[reflect(label = "Focus offset", step = 0.05)]
    focus_offset: f32,
    /// How much of the handheld shake shows.
    #[reflect(label = "Shake", range(0.0, 4.0))]
    shake_scale: f32,
}

impl Mirror<CineCamera> for CineCameraFields {
    fn read(c: &CineCamera) -> Self {
        let k = c.controls;
        Self {
            rail_position: k.rail_position,
            crane_yaw: k.crane_yaw,
            crane_lift: k.crane_lift,
            crane_arm: k.crane_arm,
            focus_offset: k.focus_offset,
            shake_scale: k.shake_scale,
        }
    }
}

impl WritableMirror<CineCamera> for CineCameraFields {
    fn write(self, c: &mut CineCamera) {
        let k = &mut c.controls;
        k.rail_position = self.rail_position.clamp(0.0, 1.0);
        k.crane_yaw = self.crane_yaw;
        k.crane_lift = self.crane_lift;
        k.crane_arm = self.crane_arm.max(0.0);
        k.focus_offset = self.focus_offset;
        k.shake_scale = self.shake_scale.max(0.0);
    }
}

/// A portal between rooms (ADR 0064): gameplay opens and shuts a door or a window with `open`,
/// and the room beyond is drawn, or culled, from the next frame read.
#[derive(Debug, Clone, Default, PartialEq, Reflect)]
struct PortalFields {
    open: bool,
    size: [f32; 2],
}

impl Mirror<Portal> for PortalFields {
    fn read(p: &Portal) -> Self {
        Self {
            open: p.open,
            size: p.size,
        }
    }
}

impl WritableMirror<Portal> for PortalFields {
    fn write(self, p: &mut Portal) {
        p.open = self.open;
        p.size = [self.size[0].abs(), self.size[1].abs()];
    }
}

/// A mirror's settings (ADR 0153), for one that fogs over or a lake that freezes: how much of
/// the reflection its surfaces take, and from how far and how rough.
#[derive(Debug, Clone, Default, PartialEq, Reflect)]
struct PlanarReflectionFields {
    /// Half the mirror's width and depth, in metres before the entity's scale.
    half_size: [f32; 2],
    /// The reflection's size as a share of the frame's, 0.1 to 1.
    #[reflect(range(0.1, 1.0))]
    resolution: f32,
    /// How far from the plane a surface still takes the reflection, in metres.
    distance: f32,
    /// How much of the reflection a surface takes, 0 to 1.
    #[reflect(range(0.0, 1.0))]
    strength: f32,
    /// The roughness past which a surface does not take it.
    #[reflect(label = "Max roughness", range(0.0, 1.0))]
    max_roughness: f32,
}

impl Mirror<PlanarReflection> for PlanarReflectionFields {
    fn read(m: &PlanarReflection) -> Self {
        Self {
            half_size: m.half_size,
            resolution: m.resolution,
            distance: m.distance,
            strength: m.strength,
            max_roughness: m.max_roughness,
        }
    }
}

impl WritableMirror<PlanarReflection> for PlanarReflectionFields {
    /// Every value is put in its range, so a slip of a number cannot ask for a reflection
    /// bigger than the frame.
    fn write(self, m: &mut PlanarReflection) {
        *m = PlanarReflection {
            half_size: self.half_size,
            resolution: self.resolution,
            distance: self.distance,
            strength: self.strength,
            max_roughness: self.max_roughness,
        }
        .sanitized();
    }
}

/// The visibility switch (ADR 0062). Every entity has it, whether or not the component is
/// there: one without reads `visible` true, and writing it adds the component, so a game can
/// switch off a group the scene wrote as a plain entity.
#[derive(Debug, Clone, Default, PartialEq, Reflect)]
struct VisibilityFields {
    visible: bool,
}

fn visibility() -> EngineComponent {
    fn get(world: &World, entity: Entity) -> Option<PropertyValue> {
        world.is_alive(entity).then(|| {
            VisibilityFields {
                visible: world.get::<Visibility>(entity).is_none_or(|v| v.visible),
            }
            .to_value()
        })
    }
    fn set(world: &mut World, entity: Entity, value: &PropertyValue) -> Result<(), String> {
        if !world.is_alive(entity) {
            return Err("no such entity".into());
        }
        let mut fields = VisibilityFields {
            visible: world.get::<Visibility>(entity).is_none_or(|v| v.visible),
        };
        fields.apply(value).map_err(|e| e.to_string())?;
        match world.get_mut::<Visibility>(entity) {
            Some(visibility) => visibility.visible = fields.visible,
            None => {
                let _ = world.insert(
                    entity,
                    Visibility {
                        visible: fields.visible,
                    },
                );
            }
        }
        Ok(())
    }
    EngineComponent {
        name: "Visibility",
        ty: VisibilityFields::type_desc(),
        get,
        set: Some(set),
    }
}

/// The appearance override (ADR 0070): a tint and a dithered opacity on an entity and its
/// subtree. Every entity has it, as `Visibility` does: one without reads the plain appearance
/// (a white tint at no share, opacity 1, dither 0), and writing any field adds the component.
#[derive(Debug, Clone, Default, PartialEq, Reflect)]
struct AppearanceFields {
    /// rgb multiplies the base colour; the fourth component is how much of it the tint
    /// colour then replaces.
    #[reflect(color)]
    tint: [f32; 4],
    /// The share of the surface drawn, by an ordered dither: 1 whole, 0 nothing.
    opacity: f32,
    /// Which cells of the dither a fraction keeps first, 0 to 15.
    dither: u32,
}

impl AppearanceFields {
    fn of(appearance: &Appearance) -> Self {
        Self {
            tint: appearance.tint,
            opacity: appearance.opacity,
            dither: appearance.dither,
        }
    }
}

fn appearance() -> EngineComponent {
    fn get(world: &World, entity: Entity) -> Option<PropertyValue> {
        world.is_alive(entity).then(|| {
            let appearance = world.get::<Appearance>(entity).copied().unwrap_or_default();
            AppearanceFields::of(&appearance).to_value()
        })
    }
    fn set(world: &mut World, entity: Entity, value: &PropertyValue) -> Result<(), String> {
        if !world.is_alive(entity) {
            return Err("no such entity".into());
        }
        let current = world.get::<Appearance>(entity).copied().unwrap_or_default();
        let mut fields = AppearanceFields::of(&current);
        fields.apply(value).map_err(|e| e.to_string())?;
        let written = Appearance {
            tint: fields.tint,
            opacity: fields.opacity,
            dither: fields.dither % 16,
        };
        // Written only when it differs (reading first: `get_mut` marks the value changed), so a
        // game that sets the same value every frame does not have the renderer resolve the
        // overrides again every frame.
        if world.get::<Appearance>(entity) == Some(&written) {
            return Ok(());
        }
        match world.get_mut::<Appearance>(entity) {
            Some(appearance) => *appearance = written,
            None => {
                let _ = world.insert(entity, written);
            }
        }
        Ok(())
    }
    EngineComponent {
        name: "Appearance",
        ty: AppearanceFields::type_desc(),
        get,
        set: Some(set),
    }
}

/// What an entity and everything under it gives off to a thermal imager ([`Heat`], ADR 0159). A field
/// of every entity: one without reads 0, and writing it adds the component.
#[derive(Debug, Clone, Default, PartialEq, Reflect)]
struct HeatFields {
    /// Kelvin hotter than its surroundings; below zero, colder.
    kelvin: f32,
}

fn heat() -> EngineComponent {
    fn get(world: &World, entity: Entity) -> Option<PropertyValue> {
        world.is_alive(entity).then(|| {
            let heat = world.get::<Heat>(entity).copied().unwrap_or_default();
            HeatFields {
                kelvin: heat.kelvin,
            }
            .to_value()
        })
    }
    fn set(world: &mut World, entity: Entity, value: &PropertyValue) -> Result<(), String> {
        if !world.is_alive(entity) {
            return Err("no such entity".into());
        }
        let current = world.get::<Heat>(entity).copied().unwrap_or_default();
        let mut fields = HeatFields {
            kelvin: current.kelvin,
        };
        fields.apply(value).map_err(|e| e.to_string())?;
        let written = Heat {
            kelvin: fields.kelvin,
        };
        match world.get_mut::<Heat>(entity) {
            Some(heat) => *heat = written,
            None => {
                let _ = world.insert(entity, written);
            }
        }
        Ok(())
    }
    EngineComponent {
        name: "Heat",
        ty: HeatFields::type_desc(),
        get,
        set: Some(set),
    }
}

/// The highlight ([`Highlight`], ADR 0153), as gameplay sets it: an outline round the entity
/// and everything under it, which can show through whatever is in front of it. A field of
/// every entity: one that has never had one reads as none (a white line at no alpha), and
/// writing any field adds the component.
#[derive(Debug, Clone, Default, PartialEq, Reflect)]
struct HighlightFields {
    /// The line's colour as the screen shows it; an alpha of 0 is no highlight.
    #[reflect(color)]
    color: [f32; 4],
    /// The line's width in pixels at 1080 lines, 0 to 8.
    width: f32,
    /// Where it shows: 0 where the entity is seen and where it is hidden, 1 only where it is
    /// seen, 2 only where something is in front of it.
    mode: u32,
    /// How much of the colour fills the silhouette where it is hidden, 0 to 1.
    fill: f32,
}

impl HighlightFields {
    fn of(highlight: &Highlight) -> Self {
        Self {
            color: highlight.color,
            width: highlight.width,
            mode: highlight.mode as u32,
            fill: highlight.fill,
        }
    }
}

fn highlight() -> EngineComponent {
    fn get(world: &World, entity: Entity) -> Option<PropertyValue> {
        world.is_alive(entity).then(|| {
            let highlight = world.get::<Highlight>(entity).copied().unwrap_or_default();
            HighlightFields::of(&highlight).to_value()
        })
    }
    fn set(world: &mut World, entity: Entity, value: &PropertyValue) -> Result<(), String> {
        if !world.is_alive(entity) {
            return Err("no such entity".into());
        }
        let current = world.get::<Highlight>(entity).copied().unwrap_or_default();
        let mut fields = HighlightFields::of(&current);
        fields.apply(value).map_err(|e| e.to_string())?;
        let written = Highlight {
            color: fields.color,
            width: fields.width,
            mode: HighlightMode::from_raw(fields.mode),
            fill: fields.fill,
        }
        .sanitized();
        // Written only when it differs, as an appearance override is: a game that sets the
        // same highlight every frame does not have the renderer resolve them every frame.
        if world.get::<Highlight>(entity) == Some(&written) {
            return Ok(());
        }
        match world.get_mut::<Highlight>(entity) {
            Some(highlight) => *highlight = written,
            None => {
                let _ = world.insert(entity, written);
            }
        }
        Ok(())
    }
    EngineComponent {
        name: "Highlight",
        ty: HighlightFields::type_desc(),
        get,
        set: Some(set),
    }
}

impl Mirror<Replicated> for ReplicatedDesc {
    fn read(c: &Replicated) -> Self {
        c.to_desc()
    }
}

impl WritableMirror<Replicated> for ReplicatedDesc {
    /// The owner is not a field: gameplay changes it through the network API.
    fn write(self, c: &mut Replicated) {
        c.apply_desc(&self);
    }
}

/// One global material parameter, driven from gameplay.
#[derive(Debug, Clone, Default, PartialEq, Reflect)]
struct MaterialParameterFields {
    name: String,
    value: [f32; 4],
}

impl Mirror<MaterialParameter> for MaterialParameterFields {
    fn read(p: &MaterialParameter) -> Self {
        Self {
            name: p.name.clone(),
            value: p.value,
        }
    }
}

impl WritableMirror<MaterialParameter> for MaterialParameterFields {
    fn write(self, p: &mut MaterialParameter) {
        p.name = self.name;
        p.value = self.value;
    }
}

/// A reflected struct read from a component.
trait Mirror<C>: Reflect + Sized {
    fn read(component: &C) -> Self;
}

/// A mirror whose fields can be written back into the component.
trait WritableMirror<C>: Mirror<C> + Clone {
    fn write(self, component: &mut C);
}

fn get<C: Component, M: Mirror<C>>(world: &World, entity: Entity) -> Option<PropertyValue> {
    world.get::<C>(entity).map(|c| M::read(c).to_value())
}

fn mirrored<C: Component, M: WritableMirror<C>>(name: &'static str) -> EngineComponent {
    fn set<C: Component, M: WritableMirror<C>>(
        world: &mut World,
        entity: Entity,
        value: &PropertyValue,
    ) -> Result<(), String> {
        let component = world
            .get_mut::<C>(entity)
            .ok_or("the entity doesn't have the component")?;
        let mut fields = M::read(component);
        fields.apply(value).map_err(|e| e.to_string())?;
        fields.write(component);
        Ok(())
    }
    EngineComponent {
        name,
        ty: M::type_desc(),
        get: get::<C, M>,
        set: Some(set::<C, M>),
    }
}

fn read_only<C: Component, M: Mirror<C>>(name: &'static str) -> EngineComponent {
    EngineComponent {
        name,
        ty: M::type_desc(),
        get: get::<C, M>,
        set: None,
    }
}

/// The terrain's placement. Read-only: its tiles, colliders and streaming follow the values it
/// was spawned with.
#[derive(Debug, Clone, Default, PartialEq, Reflect)]
struct TerrainFields {
    world_size: f32,
    height_scale: f32,
}

impl Mirror<Terrain> for TerrainFields {
    fn read(t: &Terrain) -> Self {
        Self {
            world_size: t.world_size,
            height_scale: t.height_scale,
        }
    }
}

/// How far around the entity terrain gets colliders; changes apply from the next fixed step.
#[derive(Debug, Clone, Default, PartialEq, Reflect)]
struct StreamingSourceFields {
    #[reflect(range(0.0, 10000.0))]
    collider_radius: f32,
}

impl Mirror<StreamingSource> for StreamingSourceFields {
    fn read(s: &StreamingSource) -> Self {
        Self {
            collider_radius: s.collider_radius,
        }
    }
}

impl WritableMirror<StreamingSource> for StreamingSourceFields {
    fn write(self, s: &mut StreamingSource) {
        s.collider_radius = self.collider_radius.max(0.0);
    }
}

#[derive(Debug, Clone, Default, PartialEq, Reflect)]
struct CameraFields {
    #[reflect(label = "Field of view", range(10.0, 120.0))]
    fov_degrees: f32,
    near: f32,
    far: f32,
    #[reflect(color)]
    clear_color: [f64; 4],
    active: bool,
    /// The photographic settings, where the camera has them. Writing one of these to a camera
    /// that has none gives it the defaults with that field changed -- which is what a script
    /// pulling focus is doing, and it should not have to build a whole lens to do it.
    #[reflect(label = "Focus distance", step = 0.1)]
    focus_distance: f32,
    #[reflect(step = 0.1, range(0.7, 32.0))]
    aperture: f32,
    #[reflect(label = "Focal length", step = 1.0, range(4.0, 800.0))]
    focal_length: f32,
    #[reflect(label = "Exposure compensation", step = 0.1, range(-8.0, 8.0))]
    exposure_compensation: f32,
}

impl Mirror<Camera> for CameraFields {
    fn read(c: &Camera) -> Self {
        let physical = c.physical.unwrap_or_default();
        Self {
            fov_degrees: c.fov_y().to_degrees(),
            near: c.near,
            far: c.far,
            clear_color: c.clear_color,
            active: c.active,
            focus_distance: physical.focus_distance,
            aperture: physical.aperture,
            focal_length: physical.focal_length,
            exposure_compensation: physical.exposure_compensation,
        }
    }
}

impl WritableMirror<Camera> for CameraFields {
    fn write(self, c: &mut Camera) {
        c.near = self.near;
        c.far = self.far;
        c.clear_color = self.clear_color;
        c.active = self.active;
        let before = c.physical.unwrap_or_default();
        let physical = ackee_render::PhysicalCamera {
            focus_distance: self.focus_distance,
            aperture: self.aperture,
            focal_length: self.focal_length,
            exposure_compensation: self.exposure_compensation,
            ..before
        };
        // A camera with no lens keeps its field of view; one with a lens takes it from the
        // focal length, so writing `fov_degrees` to it would be writing to a derived value.
        match c.physical {
            Some(_) => c.physical = Some(physical),
            None if physical != ackee_render::PhysicalCamera::default() => {
                c.physical = Some(ackee_render::PhysicalCamera {
                    // The lens it is given frames what the camera already framed.
                    focal_length: physical.focal_length,
                    ..physical
                });
            }
            None => c.fov_y_radians = self.fov_degrees.to_radians(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Reflect)]
struct Camera2dFields {
    height: f32,
    #[reflect(color)]
    clear_color: [f64; 4],
    active: bool,
}

impl Mirror<Camera2d> for Camera2dFields {
    fn read(c: &Camera2d) -> Self {
        Self {
            height: c.height,
            clear_color: c.clear_color,
            active: c.active,
        }
    }
}

impl WritableMirror<Camera2d> for Camera2dFields {
    fn write(self, c: &mut Camera2d) {
        c.height = self.height;
        c.clear_color = self.clear_color;
        c.active = self.active;
    }
}

#[derive(Debug, Clone, Default, PartialEq, Reflect)]
struct LightFields {
    #[reflect(color)]
    color: [f32; 3],
    intensity: f32,
    #[reflect(color)]
    ambient: [f32; 3],
    shadows: bool,
    /// This light is the sun, which the weather turns from the time of day. Reflected so that
    /// a script or a graph can ask which light it is holding, and so that a game with two
    /// suns in two scenes can move the flag rather than the light.
    ///
    /// Writing it is enough on its own: nothing caches which light is the sun, so the next
    /// frame's `update_sun_and_moon` turns whichever one now says it is.
    sun: bool,
    /// This light is the moon, on the same terms.
    moon: bool,
}

impl Mirror<DirectionalLight> for LightFields {
    fn read(l: &DirectionalLight) -> Self {
        Self {
            color: l.color,
            intensity: l.intensity,
            ambient: l.ambient,
            shadows: l.shadows,
            sun: l.sun,
            moon: l.moon,
        }
    }
}

impl WritableMirror<DirectionalLight> for LightFields {
    fn write(self, l: &mut DirectionalLight) {
        l.color = self.color;
        l.intensity = self.intensity;
        l.ambient = self.ambient;
        l.shadows = self.shadows;
        l.sun = self.sun;
        l.moon = self.moon;
    }
}

#[derive(Debug, Clone, Default, PartialEq, Reflect)]
struct PointLightFields {
    #[reflect(color)]
    color: [f32; 3],
    intensity: f32,
    range: f32,
    shadows: bool,
}

impl Mirror<PointLight> for PointLightFields {
    fn read(l: &PointLight) -> Self {
        Self {
            color: l.color,
            intensity: l.intensity,
            range: l.range,
            shadows: l.shadows,
        }
    }
}

impl WritableMirror<PointLight> for PointLightFields {
    fn write(self, l: &mut PointLight) {
        l.color = self.color;
        l.intensity = self.intensity;
        l.range = self.range;
        l.shadows = self.shadows;
    }
}

/// Spot light cone angles in degrees, like the scene format.
#[derive(Debug, Clone, Default, PartialEq, Reflect)]
struct SpotLightFields {
    #[reflect(color)]
    color: [f32; 3],
    intensity: f32,
    range: f32,
    inner_degrees: f32,
    outer_degrees: f32,
    shadows: bool,
    /// The multiplier on its shaft through the fog.
    volumetric: f32,
}

impl Mirror<SpotLight> for SpotLightFields {
    fn read(l: &SpotLight) -> Self {
        Self {
            color: l.color,
            intensity: l.intensity,
            range: l.range,
            inner_degrees: l.inner_angle.to_degrees(),
            outer_degrees: l.outer_angle.to_degrees(),
            shadows: l.shadows,
            volumetric: l.volumetric,
        }
    }
}

impl WritableMirror<SpotLight> for SpotLightFields {
    fn write(self, l: &mut SpotLight) {
        l.color = self.color;
        l.intensity = self.intensity;
        l.range = self.range;
        l.inner_angle = self.inner_degrees.to_radians();
        l.outer_angle = self.outer_degrees.to_radians();
        l.shadows = self.shadows;
        l.volumetric = self.volumetric.max(0.0);
    }
}

#[derive(Debug, Clone, Default, PartialEq, Reflect)]
struct SpriteFields {
    #[reflect(color)]
    color: [f32; 4],
    size: [f32; 2],
    anchor: [f32; 2],
    layer: i32,
    flip_x: bool,
    flip_y: bool,
}

impl Mirror<Sprite> for SpriteFields {
    fn read(s: &Sprite) -> Self {
        Self {
            color: s.color,
            size: s.size,
            anchor: s.anchor,
            layer: s.layer,
            flip_x: s.flip_x,
            flip_y: s.flip_y,
        }
    }
}

impl WritableMirror<Sprite> for SpriteFields {
    fn write(self, s: &mut Sprite) {
        s.color = self.color;
        s.size = self.size;
        s.anchor = self.anchor;
        s.layer = self.layer;
        s.flip_x = self.flip_x;
        s.flip_y = self.flip_y;
    }
}

#[derive(Debug, Clone, Default, PartialEq, Reflect)]
struct EmitterFields {
    emitting: bool,
    rate: f32,
    lifetime: [f32; 2],
    speed: [f32; 2],
    direction: [f32; 3],
    spread_degrees: f32,
    gravity: [f32; 3],
    drag: f32,
    size: [f32; 2],
    #[reflect(color)]
    color_start: [f32; 4],
    #[reflect(color)]
    color_end: [f32; 4],
    /// The most particles alive at once. Lowering it under what is alive stops new ones until
    /// enough have died; none is taken away.
    max_particles: u32,
    /// Half extents of the local box particles are born in.
    area: [f32; 3],
}

/// The most `max_particles` can be set to through the mirror: an emitter's particles are a
/// growing list, so a slip of a number must not be able to ask for all of memory.
const MAX_EMITTER_PARTICLES: u32 = 1 << 20;

impl Mirror<ParticleEmitter> for EmitterFields {
    fn read(e: &ParticleEmitter) -> Self {
        let d = &e.desc;
        Self {
            emitting: e.emitting,
            rate: d.rate,
            lifetime: d.lifetime,
            speed: d.speed,
            direction: d.direction,
            spread_degrees: d.spread_degrees,
            gravity: d.gravity,
            drag: d.drag,
            size: d.size,
            color_start: d.color_start,
            color_end: d.color_end,
            max_particles: d.max_particles,
            area: d.area,
        }
    }
}

impl WritableMirror<ParticleEmitter> for EmitterFields {
    fn write(self, e: &mut ParticleEmitter) {
        e.emitting = self.emitting;
        e.desc = ParticlesDesc {
            rate: self.rate,
            lifetime: self.lifetime,
            speed: self.speed,
            direction: self.direction,
            spread_degrees: self.spread_degrees,
            gravity: self.gravity,
            drag: self.drag,
            size: self.size,
            color_start: self.color_start,
            color_end: self.color_end,
            max_particles: self.max_particles.min(MAX_EMITTER_PARTICLES),
            // A half extent has no sign, and one that is not a number is no box at all.
            area: self.area.map(|half| match half.is_finite() {
                true => half.abs(),
                false => 0.0,
            }),
            ..e.desc.clone()
        };
    }
}

/// The animator's playback. `time` is seconds into the base layer's clip: a game that owns a
/// clip's timing (a reload that lasts as long as the gameplay says) writes it every frame.
/// `follow` is [`Animator::follow`].
#[derive(Debug, Clone, Default, PartialEq, Reflect)]
struct AnimatorFields {
    speed: f32,
    playing: bool,
    time: f32,
    follow: bool,
}

impl Mirror<Animator> for AnimatorFields {
    fn read(a: &Animator) -> Self {
        Self {
            speed: a.speed,
            playing: a.playing,
            time: a.time(),
            follow: a.follow,
        }
    }
}

impl WritableMirror<Animator> for AnimatorFields {
    fn write(self, a: &mut Animator) {
        a.speed = self.speed;
        a.playing = self.playing;
        a.follow = self.follow;
        // Writing another field writes back the time that was read, which changes nothing.
        if self.time != a.time() {
            a.set_time(self.time);
        }
    }
}

/// A collider without its shape, which isn't a reflected type.
#[derive(Debug, Clone, Default, PartialEq, Reflect)]
struct ColliderFields {
    friction: f32,
    restitution: f32,
    density: f32,
    sensor: bool,
}

impl Mirror<Collider> for ColliderFields {
    fn read(c: &Collider) -> Self {
        Self {
            friction: c.0.friction,
            restitution: c.0.restitution,
            density: c.0.density,
            sensor: c.0.sensor,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Reflect)]
struct ControllerFields {
    desc: CharacterControllerDesc,
    grounded: bool,
}

impl Mirror<CharacterController> for ControllerFields {
    fn read(c: &CharacterController) -> Self {
        Self {
            desc: c.desc,
            grounded: c.grounded,
        }
    }
}

impl Mirror<RigidBody> for RigidBodyDesc {
    fn read(b: &RigidBody) -> Self {
        b.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_scene::Transform;

    /// A game's graphics presets scale an emitter by its cap and its box as well as its rate
    /// (what Fogbound's motes wanted): both are fields, kept in range, and the emitter obeys
    /// them from the next update.
    #[test]
    fn an_emitters_cap_and_spawn_box_are_fields() {
        let registry = engine_components();
        let mut world = World::new();
        let desc = ParticlesDesc {
            rate: 6_000.0,
            burst: 0,
            max_particles: 64,
            lifetime: [10.0, 10.0],
            speed: [0.0, 0.0],
            ..Default::default()
        };
        let entity =
            world.spawn_bundle((Transform::default(), ParticleEmitter::new(desc, None, 7)));
        assert_eq!(
            registry.get_field(&world, entity, "ParticleEmitter", "max_particles"),
            Some(PropertyValue::U32(64))
        );
        assert_eq!(
            registry.get_field(&world, entity, "ParticleEmitter", "area"),
            Some(PropertyValue::Vec3([0.0; 3]))
        );
        let step = |world: &mut World| {
            world
                .get_mut::<ParticleEmitter>(entity)
                .unwrap()
                .update(1.0 / 60.0, &Transform::default());
            world
                .get::<ParticleEmitter>(entity)
                .unwrap()
                .particles
                .len()
        };
        assert_eq!(step(&mut world), 64, "the authored cap");
        for (field, value) in [
            ("max_particles", PropertyValue::U32(16)),
            ("area", PropertyValue::Vec3([-2.0, f32::NAN, 0.5])),
        ] {
            registry
                .set_field(&mut world, entity, "ParticleEmitter", field, value)
                .unwrap();
        }
        assert_eq!(
            registry.get_field(&world, entity, "ParticleEmitter", "area"),
            Some(PropertyValue::Vec3([2.0, 0.0, 0.5])),
            "half extents are sizes"
        );
        assert_eq!(step(&mut world), 64, "a lower cap takes none away");
        // A higher cap lets the emitter fill it, each new particle born inside the new box.
        registry
            .set_field(
                &mut world,
                entity,
                "ParticleEmitter",
                "max_particles",
                PropertyValue::U32(u32::MAX),
            )
            .unwrap();
        assert_eq!(
            registry.get_field(&world, entity, "ParticleEmitter", "max_particles"),
            Some(PropertyValue::U32(MAX_EMITTER_PARTICLES))
        );
        assert_eq!(step(&mut world), 164, "a hundred more at 6000 a second");
        let emitter = world.get::<ParticleEmitter>(entity).unwrap();
        let born_in_the_box = emitter.particles[64..]
            .iter()
            .all(|p| p.position.x.abs() <= 2.0 && p.position.y == 0.0 && p.position.z.abs() <= 0.5);
        assert!(born_in_the_box);
        assert!(
            emitter.particles[64..]
                .iter()
                .any(|p| p.position.x.abs() > 0.5)
        );
    }

    /// A mirror's strength can be turned down from gameplay, and a number out of range is put
    /// back in it.
    #[test]
    fn a_planar_reflection_is_set_by_name() {
        let registry = engine_components();
        let mut world = World::new();
        let mirror = world.spawn_bundle((Transform::default(), PlanarReflection::default()));
        registry
            .set_field(
                &mut world,
                mirror,
                "PlanarReflection",
                "strength",
                PropertyValue::F32(0.25),
            )
            .unwrap();
        registry
            .set_field(
                &mut world,
                mirror,
                "PlanarReflection",
                "resolution",
                PropertyValue::F32(40.0),
            )
            .unwrap();
        let written = world.get::<PlanarReflection>(mirror).copied().unwrap();
        assert_eq!(written.strength, 0.25);
        assert_eq!(written.resolution, 1.0);
        assert_eq!(
            registry.get_field(&world, mirror, "PlanarReflection", "distance"),
            Some(PropertyValue::F32(0.25))
        );
    }

    #[test]
    fn rendering_components_are_writable_and_physics_read_only() {
        let registry = engine_components();
        let mut world = World::new();
        let entity = world.spawn_bundle((
            Transform::default(),
            Camera::default(),
            RigidBody(RigidBodyDesc::default()),
        ));
        registry
            .set_field(
                &mut world,
                entity,
                "Camera",
                "fov_degrees",
                PropertyValue::F32(90.0),
            )
            .unwrap();
        assert!(
            (world.get::<Camera>(entity).unwrap().fov_y_radians - 90f32.to_radians()).abs() < 1e-6
        );
        assert_eq!(
            registry.get_field(&world, entity, "Camera", "clear_color"),
            Some(PropertyValue::Color([0.02, 0.025, 0.04, 1.0]))
        );
        assert_eq!(
            registry.get_field(&world, entity, "RigidBody", "linear_damping"),
            Some(PropertyValue::F32(0.0))
        );
        assert!(
            registry
                .set_field(
                    &mut world,
                    entity,
                    "RigidBody",
                    "linear_damping",
                    PropertyValue::F32(1.0)
                )
                .is_err()
        );
        let names: Vec<&str> = registry.iter().map(|c| c.name).collect();
        for expected in [
            "Transform",
            "Name",
            "Camera",
            "PointLight",
            "SpotLight",
            "Sprite",
            "RigidBody",
            "CharacterController",
        ] {
            assert!(names.contains(&expected), "{names:?}");
        }
    }

    /// A game that owns a clip's timing writes the animator's `time`; writing another field
    /// leaves the time where it was.
    #[test]
    fn an_animator_s_time_and_follow_are_fields() {
        use ackee_asset::animation::{AnimationClip, Joint, JointPose, Skeleton};
        use std::sync::Arc;
        let skeleton = Skeleton {
            joints: vec![Joint {
                name: "root".into(),
                parent: None,
                rest: JointPose::default(),
            }],
            inverse_bind: vec![ackee_core::math::Mat4::IDENTITY],
            root: ackee_core::math::Mat4::IDENTITY,
        };
        let clip = AnimationClip {
            name: "Reload".into(),
            duration: 2.0,
            channels: Vec::new(),
            morph_channels: Vec::new(),
        };
        let mut animator = Animator::new(Arc::new(skeleton), Arc::new(vec![clip]));
        animator.play("Reload", 0.0, false);
        let registry = engine_components();
        let mut world = World::new();
        let entity = world.spawn_bundle((animator,));
        registry
            .set_field(
                &mut world,
                entity,
                "Animator",
                "time",
                PropertyValue::F32(1.25),
            )
            .unwrap();
        assert_eq!(world.get::<Animator>(entity).unwrap().time(), 1.25);
        registry
            .set_field(
                &mut world,
                entity,
                "Animator",
                "speed",
                PropertyValue::F32(0.5),
            )
            .unwrap();
        let animator = world.get::<Animator>(entity).unwrap();
        assert_eq!((animator.time(), animator.speed), (1.25, 0.5));
        assert_eq!(
            registry.get_field(&world, entity, "Animator", "time"),
            Some(PropertyValue::F32(1.25))
        );
        registry
            .set_field(
                &mut world,
                entity,
                "Animator",
                "follow",
                PropertyValue::Bool(true),
            )
            .unwrap();
        assert!(world.get::<Animator>(entity).unwrap().follow);
    }

    #[test]
    fn scene_lights_spawn_and_are_reflected() {
        use ackee_scene::format::SceneFile;
        let scene = SceneFile::parse(
            "(entities: [
                (point_light: Some((intensity: 1200.0, range: 6.0))),
                (spot_light: Some((intensity: 500.0, inner_degrees: 15.0, outer_degrees: 25.0))),
            ])",
            std::path::Path::new("lights.ron"),
        )
        .unwrap();
        let mut world = World::new();
        crate::game::spawn_scene(&mut world, &scene, std::path::Path::new(".")).unwrap();
        let (point, light) = world
            .query_ref::<(Entity, &PointLight)>()
            .map(|(e, l)| (e, *l))
            .next()
            .unwrap();
        assert_eq!((light.intensity, light.range), (1200.0, 6.0));
        let (spot, light) = world
            .query_ref::<(Entity, &SpotLight)>()
            .map(|(e, l)| (e, *l))
            .next()
            .unwrap();
        assert!((light.outer_angle - 25f32.to_radians()).abs() < 1e-6);

        let registry = engine_components();
        registry
            .set_field(
                &mut world,
                point,
                "PointLight",
                "range",
                PropertyValue::F32(9.0),
            )
            .unwrap();
        assert_eq!(world.get::<PointLight>(point).unwrap().range, 9.0);
        registry
            .set_field(
                &mut world,
                spot,
                "SpotLight",
                "inner_degrees",
                PropertyValue::F32(5.0),
            )
            .unwrap();
        let inner = registry.get_field(&world, spot, "SpotLight", "inner_degrees");
        let Some(PropertyValue::F32(inner)) = inner else {
            panic!("{inner:?}");
        };
        assert!((inner - 5.0).abs() < 1e-4);
    }

    /// Any live entity reads the plain appearance, and writing a field adds the component with
    /// the others as they were; the override reaches the entity's subtree.
    #[test]
    fn highlight_is_a_field_of_every_entity() {
        let registry = engine_components();
        let mut world = World::new();
        let group = world.spawn_bundle((Transform::default(),));
        let piece = world.spawn_bundle((Transform::default(),));
        ackee_scene::hierarchy::set_parent(&mut world, piece, Some(group), false).unwrap();
        let field =
            |world: &World, entity, name| registry.get_field(world, entity, "Highlight", name);
        // Never set, it reads as none, and nothing is highlighted.
        assert_eq!(
            field(&world, group, "color"),
            Some(PropertyValue::Color([1.0, 1.0, 1.0, 0.0]))
        );
        assert_eq!(field(&world, group, "width"), Some(PropertyValue::F32(2.0)));
        assert_eq!(field(&world, group, "mode"), Some(PropertyValue::U32(0)));
        assert_eq!(field(&world, group, "fill"), Some(PropertyValue::F32(0.0)));
        assert!(
            world.get::<Highlight>(group).is_none(),
            "reading adds nothing"
        );
        assert!(ackee_render::highlight::resolved(&world).is_empty());
        for (name, value) in [
            ("color", PropertyValue::Color([1.0, 0.2, 0.1, 1.0])),
            ("width", PropertyValue::F32(40.0)),
            ("mode", PropertyValue::U32(2)),
            ("fill", PropertyValue::F32(-3.0)),
        ] {
            registry
                .set_field(&mut world, group, "Highlight", name, value)
                .unwrap();
        }
        let written = world.get::<Highlight>(group).copied().unwrap();
        assert_eq!(written.color, [1.0, 0.2, 0.1, 1.0]);
        assert_eq!(
            written.width,
            ackee_render::highlight::MAX_HIGHLIGHT_WIDTH,
            "held to the widest line"
        );
        assert_eq!(written.mode, HighlightMode::Hidden);
        assert_eq!(written.fill, 0.0, "a fill is a share");
        // It reaches what is under the entity, and a mode that is not one is the first.
        let resolved = ackee_render::highlight::resolved(&world);
        assert_eq!(resolved.get(&piece), Some(&written));
        registry
            .set_field(
                &mut world,
                group,
                "Highlight",
                "mode",
                PropertyValue::U32(77),
            )
            .unwrap();
        assert_eq!(
            world.get::<Highlight>(group).unwrap().mode,
            HighlightMode::Always
        );
        // The same value written again changes nothing, so the renderer has nothing to redo.
        let tick = world.change_tick();
        registry
            .set_field(
                &mut world,
                group,
                "Highlight",
                "width",
                PropertyValue::F32(40.0),
            )
            .unwrap();
        let changed = world
            .query_ref_filtered_since::<Entity, ackee_ecs::Changed<Highlight>>(tick)
            .count();
        assert_eq!(changed, 0, "an unchanged write is no change");
        assert!(
            registry
                .set_field(
                    &mut world,
                    Entity::from_bits(u64::MAX),
                    "Highlight",
                    "fill",
                    PropertyValue::F32(1.0)
                )
                .is_err(),
            "an entity that is not there"
        );
    }

    #[test]
    fn appearance_is_a_field_of_every_entity() {
        let registry = engine_components();
        let mut world = World::new();
        let group = world.spawn_bundle((Transform::default(),));
        let piece = world.spawn_bundle((Transform::default(),));
        ackee_scene::hierarchy::set_parent(&mut world, piece, Some(group), false).unwrap();
        let field =
            |world: &World, entity, name| registry.get_field(world, entity, "Appearance", name);
        assert_eq!(
            field(&world, group, "opacity"),
            Some(PropertyValue::F32(1.0))
        );
        assert_eq!(
            field(&world, group, "tint"),
            Some(PropertyValue::Color([1.0, 1.0, 1.0, 0.0]))
        );
        assert_eq!(field(&world, group, "dither"), Some(PropertyValue::U32(0)));
        assert!(ackee_render::appearance::resolved(&world).is_empty());
        registry
            .set_field(
                &mut world,
                group,
                "Appearance",
                "opacity",
                PropertyValue::F32(0.65),
            )
            .unwrap();
        registry
            .set_field(
                &mut world,
                group,
                "Appearance",
                "tint",
                PropertyValue::Color([0.8, 0.9, 1.0, 0.35]),
            )
            .unwrap();
        registry
            .set_field(
                &mut world,
                group,
                "Appearance",
                "dither",
                PropertyValue::U32(19),
            )
            .unwrap();
        let written = world.get::<Appearance>(group).copied().unwrap();
        assert_eq!(written.opacity, 0.65);
        assert_eq!(written.tint, [0.8, 0.9, 1.0, 0.35]);
        assert_eq!(
            written.dither, 3,
            "the offset wraps at the pattern's sixteen cells"
        );
        let resolved = ackee_render::appearance::resolved(&world);
        assert_eq!(resolved.get(&piece), Some(&written));
        // Writing the value it already has leaves the component unchanged.
        world.increment_change_tick();
        let tick = world.change_tick();
        registry
            .set_field(
                &mut world,
                group,
                "Appearance",
                "opacity",
                PropertyValue::F32(0.65),
            )
            .unwrap();
        assert!(
            world
                .query_ref_filtered_since::<Entity, ackee_ecs::Changed<Appearance>>(tick)
                .next()
                .is_none(),
            "an unchanged write marks nothing changed"
        );
        world.despawn(piece);
        assert_eq!(field(&world, piece, "opacity"), None);
    }

    /// Any live entity reads `visible`, and writing it switches the entity (and so everything
    /// under it) off and on again, adding the component the first time.
    #[test]
    fn visibility_is_a_field_of_every_entity() {
        let registry = engine_components();
        let mut world = World::new();
        let group = world.spawn_bundle((Transform::default(),));
        let piece = world.spawn_bundle((Transform::default(),));
        ackee_scene::hierarchy::set_parent(&mut world, piece, Some(group), false).unwrap();
        let visible =
            |world: &World, entity| registry.get_field(world, entity, "Visibility", "visible");
        assert_eq!(visible(&world, group), Some(PropertyValue::Bool(true)));
        assert!(ackee_render::visibility::switched_off(&world).is_empty());
        registry
            .set_field(
                &mut world,
                group,
                "Visibility",
                "visible",
                PropertyValue::Bool(false),
            )
            .unwrap();
        assert_eq!(visible(&world, group), Some(PropertyValue::Bool(false)));
        // The piece keeps its own switch (it has none) and is hidden with its group.
        assert_eq!(visible(&world, piece), Some(PropertyValue::Bool(true)));
        let off = ackee_render::visibility::switched_off(&world);
        assert!(off.contains(&group) && off.contains(&piece) && off.len() == 2);
        registry
            .set_field(
                &mut world,
                group,
                "Visibility",
                "visible",
                PropertyValue::Bool(true),
            )
            .unwrap();
        assert!(ackee_render::visibility::switched_off(&world).is_empty());
        world.despawn(piece);
        assert_eq!(visible(&world, piece), None);
        assert!(
            registry
                .set_field(
                    &mut world,
                    piece,
                    "Visibility",
                    "visible",
                    PropertyValue::Bool(false)
                )
                .is_err()
        );
    }
}
