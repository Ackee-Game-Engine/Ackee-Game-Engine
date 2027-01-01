//! Things built from parts, and liveries (ABI 1.67, ADR 0168).
//!
//! An assembly is parts on the places of other parts, each from a `*.part.ron`. What they come to is
//! numbers and curves by name: an engine's and a vehicle's, which the engine reads, and a game's
//! own. The query terms [`Assembly`](crate::Assembly), [`EngineModel`](crate::EngineModel) and
//! [`VehicleSetup`](crate::VehicleSetup) show it, and `parts.Failed` is raised as a part fails. A
//! livery is paint and decals on a mesh.
//!
//! On an older host every call does nothing and answers `false`, `None`, 0 or nothing.

use ackee_script_api::*;

use crate::content::{checked, text};
use crate::context::raw_vec3;
use crate::{Color, Context, Entity, Quat, Vec2, Vec3};

/// What came of [`Context::assembly_fit`] (ABI 1.67).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum Fitted {
    Ok = ACKEE_FIT_OK,
    /// There is no such place, or no more room.
    NoPlace = ACKEE_FIT_NO_PLACE,
    /// Another kind of part goes there.
    WrongKind = ACKEE_FIT_WRONG_KIND,
    /// The part's file cannot be used; the log says why.
    NoPart = ACKEE_FIT_NO_PART,
    /// There is no such entity, or the host is older than ABI 1.67.
    NoEntity = ACKEE_FIT_NO_ENTITY,
}

/// What a place of an assembly is asked for ([`Context::assembly_place_text`], ABI 1.67).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum PlaceText {
    /// The file of the part there, its name, and its kind.
    Part = ACKEE_PLACE_PART,
    Name = ACKEE_PLACE_NAME,
    Kind = ACKEE_PLACE_KIND,
    /// What the place takes, one to a line.
    Takes = ACKEE_PLACE_TAKES,
}

/// How a [`LiveryLayer`] is put on (ABI 1.67).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum LayerWay {
    /// Onto what is in its box and faces it.
    Projected = ACKEE_LAYER_PROJECTED,
    /// The same, and on the far side, where it is turned to be read from there.
    Through = ACKEE_LAYER_THROUGH,
    /// By the mesh's texture coordinates.
    Flat = ACKEE_LAYER_FLAT,
}

/// A place on an assembly, and what is on it (ABI 1.67, [`Context::assembly_place`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AssemblyPlace {
    /// The entity its part is drawn with; none without one.
    pub model: Entity,
    /// Where it is in the assembly's space: metres and a rotation.
    pub position: Vec3,
    pub rotation: Quat,
    /// The assembly is not whole without a part here.
    pub needed: bool,
    /// There is one, and whether it has failed.
    pub taken: bool,
    pub failed: bool,
    /// From 0, new, to 1, and its kilograms.
    pub wear: f32,
    pub mass: f32,
}

impl Default for AssemblyPlace {
    fn default() -> Self {
        Self {
            model: Entity::default(),
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            needed: false,
            taken: false,
            failed: false,
            wear: 0.0,
            mass: 0.0,
        }
    }
}

/// One of an assembly's numbers (ABI 1.67, [`Context::assembly_value`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AssemblyValue {
    pub value: f32,
    /// Between what it may be tuned, where it may.
    pub least: f32,
    pub most: f32,
    /// A part lets it be tuned, and it is.
    pub tunable: bool,
    pub tuned: bool,
}

impl Default for AssemblyValue {
    fn default() -> Self {
        Self {
            value: 0.0,
            least: 0.0,
            most: 0.0,
            tunable: false,
            tuned: false,
        }
    }
}

/// Under what an assembly is asked what it would do (ABI 1.67, [`Context::assembly_sample`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AssemblyInput {
    /// The first and the last x of the curve.
    pub from: f32,
    pub to: f32,
    /// 0 to 1.
    pub throttle: f32,
    /// Degrees Celsius of its engine, and of the air.
    pub heat: f32,
    pub air: f32,
    /// For what a vehicle does: which gear it is in, and the best one at 0.
    pub gear: u32,
}

impl Default for AssemblyInput {
    fn default() -> Self {
        Self {
            from: 0.0,
            to: 1.0,
            throttle: 1.0,
            heat: 90.0,
            air: 20.0,
            gear: 0,
        }
    }
}

/// What a livery paints a mesh with before its layers (ABI 1.67, [`Context::livery_set_paint`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Paint {
    /// Linear red, green and blue.
    pub color: Vec3,
    /// 0 to 1, as a material has them.
    pub metallic: f32,
    pub roughness: f32,
    /// A layer of lacquer over it, 0 to 1.
    pub clearcoat: f32,
}

impl Default for Paint {
    fn default() -> Self {
        Self {
            color: Vec3::new(0.6, 0.6, 0.6),
            metallic: 0.0,
            roughness: 0.4,
            clearcoat: 0.0,
        }
    }
}

/// One decal of a livery (ABI 1.67, [`Context::livery_layer_set`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LiveryLayer {
    /// The middle of it: metres in the mesh's space, or texture coordinates for a flat one.
    pub at: Vec3,
    /// Euler degrees, as a scene has them; a flat one turns by the last. It is put onto what faces
    /// its +Z.
    pub rotation: Vec3,
    /// Its width, its height and how deep it reaches.
    pub size: Vec3,
    /// Linear, over its picture's own, and how much it covers.
    pub color: Color,
    /// How it is put on.
    pub way: LayerWay,
    /// Round, where it has no picture.
    pub disc: bool,
}

impl Default for LiveryLayer {
    fn default() -> Self {
        Self {
            at: Vec3::ZERO,
            rotation: Vec3::ZERO,
            size: Vec3::new(0.5, 0.5, 1.0),
            color: Color::WHITE,
            way: LayerWay::Projected,
            disc: false,
        }
    }
}

fn vec3(v: AckeeVec3) -> Vec3 {
    Vec3::new(v.x, v.y, v.z)
}

fn way(way: u32) -> LayerWay {
    match way {
        ACKEE_LAYER_THROUGH => LayerWay::Through,
        ACKEE_LAYER_FLAT => LayerWay::Flat,
        _ => LayerWay::Projected,
    }
}

impl Context<'_> {
    /// Whether the host has the ABI 1.67 calls.
    pub fn has_assemblies(&self) -> bool {
        self.api().abi_minor >= ACKEE_ASSEMBLY_MINOR
    }

    /// Puts a new part from a `*.part.ron` at a place of an entity's assembly, in place of the one
    /// there. The first part's place is the empty name, and a part there makes an assembly of an
    /// entity that is none. What was on the old part stays where the new one has such a place for
    /// it.
    pub fn assembly_fit(&mut self, entity: Entity, place: &str, part: &str) -> Fitted {
        if !self.has_assemblies() {
            return Fitted::NoEntity;
        }
        match host_call!(
            self,
            assembly_fit,
            entity.0,
            place.as_ptr().cast(),
            place.len(),
            part.as_ptr().cast(),
            part.len()
        ) {
            ACKEE_FIT_OK => Fitted::Ok,
            ACKEE_FIT_NO_PLACE => Fitted::NoPlace,
            ACKEE_FIT_WRONG_KIND => Fitted::WrongKind,
            ACKEE_FIT_NO_PART => Fitted::NoPart,
            _ => Fitted::NoEntity,
        }
    }

    /// Takes a part off, with what is on it; all of them for the empty name. Whether there was one.
    pub fn assembly_take(&mut self, entity: Entity, place: &str) -> bool {
        self.has_assemblies()
            && host_call!(
                self,
                assembly_take,
                entity.0,
                place.as_ptr().cast(),
                place.len()
            )
    }

    /// How many places an entity's assembly has, taken and free.
    pub fn assembly_place_count(&self, entity: Entity) -> u32 {
        if !self.has_assemblies() {
            return 0;
        }
        host_call!(self, assembly_place_count, entity.0)
    }

    /// The name of a place, in the order of their names: those of the places it is under with `/`
    /// between, as in `engine/turbo`.
    pub fn assembly_place_name(&self, entity: Entity, index: u32) -> String {
        if !self.has_assemblies() {
            return String::new();
        }
        text(|out, capacity| host_call!(self, assembly_place_name, entity.0, index, out, capacity))
    }

    /// The names of all the places of an assembly.
    pub fn assembly_places(&self, entity: Entity) -> Vec<String> {
        (0..self.assembly_place_count(entity))
            .map(|i| self.assembly_place_name(entity, i))
            .collect()
    }

    /// A place of an assembly and what is on it. `None` where there is no such place.
    pub fn assembly_place(&self, entity: Entity, place: &str) -> Option<AssemblyPlace> {
        if !self.has_assemblies() {
            return None;
        }
        let mut out = AckeeAssemblyPlace::default();
        host_call!(
            self,
            assembly_place,
            entity.0,
            place.as_ptr().cast(),
            place.len(),
            &mut out
        )
        .then(|| AssemblyPlace {
            model: Entity(out.model),
            position: vec3(out.position),
            rotation: Quat::from_xyzw(
                out.rotation.x,
                out.rotation.y,
                out.rotation.z,
                out.rotation.w,
            ),
            needed: out.needed != 0,
            taken: out.taken != 0,
            failed: out.failed != 0,
            wear: out.wear,
            mass: out.mass,
        })
    }

    /// The file, name or kind of the part at a place, or what the place takes, empty where there is
    /// none.
    pub fn assembly_place_text(&self, entity: Entity, place: &str, field: PlaceText) -> String {
        if !self.has_assemblies() {
            return String::new();
        }
        text(|out, capacity| {
            host_call!(
                self,
                assembly_place_text,
                entity.0,
                place.as_ptr().cast(),
                place.len(),
                field as u32,
                out,
                capacity
            )
        })
    }

    /// Sets how worn a part is, 0 to 1, and whether it has failed. Whether there is one.
    pub fn assembly_set_wear(
        &mut self,
        entity: Entity,
        place: &str,
        wear: f32,
        failed: bool,
    ) -> bool {
        self.has_assemblies()
            && host_call!(
                self,
                assembly_set_wear,
                entity.0,
                place.as_ptr().cast(),
                place.len(),
                wear,
                failed
            )
    }

    /// One of the numbers an assembly comes to, by its name. `None` where it has none of it.
    pub fn assembly_value(&self, entity: Entity, name: &str) -> Option<AssemblyValue> {
        if !self.has_assemblies() {
            return None;
        }
        let mut out = AckeeAssemblyValue::default();
        host_call!(
            self,
            assembly_value,
            entity.0,
            name.as_ptr().cast(),
            name.len(),
            &mut out
        )
        .then(|| AssemblyValue {
            value: out.value,
            least: out.least,
            most: out.most,
            tunable: out.tunable != 0,
            tuned: out.tuned != 0,
        })
    }

    /// How many numbers an assembly comes to.
    pub fn assembly_value_count(&self, entity: Entity) -> u32 {
        if !self.has_assemblies() {
            return 0;
        }
        host_call!(self, assembly_value_count, entity.0)
    }

    /// The name of one of an assembly's numbers, in the order of their names.
    pub fn assembly_value_name(&self, entity: Entity, index: u32) -> String {
        if !self.has_assemblies() {
            return String::new();
        }
        text(|out, capacity| host_call!(self, assembly_value_name, entity.0, index, out, capacity))
    }

    /// The names of all the numbers an assembly comes to.
    pub fn assembly_values(&self, entity: Entity) -> Vec<String> {
        (0..self.assembly_value_count(entity))
            .map(|i| self.assembly_value_name(entity, i))
            .collect()
    }

    /// Tunes one of an assembly's numbers, within what its parts let it be. False where none of
    /// them does.
    pub fn assembly_tune(&mut self, entity: Entity, name: &str, value: f32) -> bool {
        self.has_assemblies()
            && host_call!(
                self,
                assembly_tune,
                entity.0,
                name.as_ptr().cast(),
                name.len(),
                value
            )
    }

    /// Tunes one of an assembly's curves to points with rising x, within what its parts let it be.
    /// False where none of them does.
    pub fn assembly_tune_curve(&mut self, entity: Entity, name: &str, points: &[Vec2]) -> bool {
        let points: Vec<_> = points
            .iter()
            .map(|p| AckeeVec2 { x: p.x, y: p.y })
            .collect();
        self.has_assemblies()
            && host_call!(
                self,
                assembly_tune_curve,
                entity.0,
                name.as_ptr().cast(),
                name.len(),
                points.as_ptr(),
                points.len() as u32
            )
    }

    /// Gives a number or a curve back to the parts, or all of them for an empty name. Whether any
    /// was tuned.
    pub fn assembly_untune(&mut self, entity: Entity, name: &str) -> bool {
        self.has_assemblies()
            && host_call!(
                self,
                assembly_untune,
                entity.0,
                name.as_ptr().cast(),
                name.len()
            )
    }

    /// Holds an assembly against the limits in a `*.limits.ron` of the game's, or only against what
    /// it must be anyway for an empty path. What is wrong with it, each after its place; an error
    /// for no assembly and for limits that cannot be read.
    pub fn assembly_validate(&self, entity: Entity, limits: &str) -> Result<Vec<String>, String> {
        if !self.has_assemblies() {
            return Err("this engine has no assemblies".into());
        }
        checked(|out, capacity| {
            host_call!(
                self,
                assembly_validate,
                entity.0,
                limits.as_ptr().cast(),
                limits.len(),
                out,
                capacity
            )
        })
    }

    /// What an assembly would do, without a world: `count` points of a curve, 4096 at most, evenly
    /// from `from` to `to`. `what` is `engine.torque`, `engine.power`, `engine.boost`,
    /// `engine.knock` or `engine.fuel` by revolutions a minute; `vehicle.force`, `vehicle.drag`,
    /// `vehicle.down_front` or `vehicle.down_rear`, newtons by metres a second; or one of its own
    /// curves. None where it has none such.
    pub fn assembly_sample(
        &self,
        entity: Entity,
        what: &str,
        input: AssemblyInput,
        count: u32,
    ) -> Vec<Vec2> {
        if !self.has_assemblies() {
            return Vec::new();
        }
        let raw = AckeeAssemblyInput {
            from: input.from,
            to: input.to,
            throttle: input.throttle,
            heat: input.heat,
            air: input.air,
            gear: input.gear,
        };
        let mut points = vec![AckeeVec2::default(); count.min(ACKEE_ASSEMBLY_SAMPLES) as usize];
        let found = host_call!(
            self,
            assembly_sample,
            entity.0,
            what.as_ptr().cast(),
            what.len(),
            &raw,
            points.as_mut_ptr(),
            points.len() as u32
        );
        (points.iter().take(found as usize))
            .map(|p| Vec2::new(p.x, p.y))
            .collect()
    }

    /// An assembly as the text of a `*.assembly.ron`, or only what was tuned of it. Empty for none.
    pub fn assembly_export(&self, entity: Entity, tuning_only: bool) -> String {
        if !self.has_assemblies() {
            return String::new();
        }
        let what = if tuning_only {
            ACKEE_ASSEMBLY_TUNING
        } else {
            ACKEE_ASSEMBLY_WHOLE
        };
        text(|out, capacity| host_call!(self, assembly_export, entity.0, what, out, capacity))
    }

    /// Builds on an entity what a text of [`Context::assembly_export`] says. Tuning alone is given
    /// to what is on it. It is not held against any limits: [`Context::assembly_validate`] is for
    /// that.
    pub fn assembly_import(&mut self, entity: Entity, text: &str) -> bool {
        self.has_assemblies()
            && host_call!(
                self,
                assembly_import,
                entity.0,
                text.as_ptr().cast(),
                text.len()
            )
    }

    /// Builds on an entity what a `*.assembly.ron` of the game's says. False, with the reason in
    /// the log, where the file cannot be used.
    pub fn assembly_load(&mut self, entity: Entity, file: &str) -> bool {
        self.has_assemblies()
            && host_call!(
                self,
                assembly_load,
                entity.0,
                file.as_ptr().cast(),
                file.len()
            )
    }

    /// Names what an assembly is: the same parts tuned the same give the same number, however worn
    /// they are. 0 for none.
    pub fn assembly_hash(&self, entity: Entity) -> u64 {
        if !self.has_assemblies() {
            return 0;
        }
        host_call!(self, assembly_hash, entity.0)
    }

    /// Paints an entity's mesh as a `*.livery.ron` of the game's says. False, with the reason in
    /// the log, where the file cannot be used.
    pub fn livery_load(&mut self, entity: Entity, file: &str) -> bool {
        self.has_assemblies()
            && host_call!(
                self,
                livery_load,
                entity.0,
                file.as_ptr().cast(),
                file.len()
            )
    }

    /// Sets what an entity's mesh is painted with under its layers.
    pub fn livery_set_paint(&mut self, entity: Entity, paint: Paint) -> bool {
        let raw = AckeePaint {
            color: raw_vec3(paint.color),
            metallic: paint.metallic,
            roughness: paint.roughness,
            clearcoat: paint.clearcoat,
        };
        self.has_assemblies() && host_call!(self, livery_set_paint, entity.0, &raw)
    }

    /// Changes a layer of an entity's livery, or puts one over the others at the number after the
    /// last. `image` is a picture of the game's; a plain shape for an empty name.
    pub fn livery_layer_set(
        &mut self,
        entity: Entity,
        index: u32,
        layer: LiveryLayer,
        image: &str,
    ) -> bool {
        let raw = AckeeLiveryLayer {
            at: raw_vec3(layer.at),
            rotation: raw_vec3(layer.rotation),
            size: raw_vec3(layer.size),
            color: layer.color.raw(),
            way: layer.way as u32,
            disc: u32::from(layer.disc),
        };
        self.has_assemblies()
            && host_call!(
                self,
                livery_layer_set,
                entity.0,
                index,
                &raw,
                image.as_ptr().cast(),
                image.len()
            )
    }

    /// A layer of an entity's livery. `None` where there is none.
    pub fn livery_layer(&self, entity: Entity, index: u32) -> Option<LiveryLayer> {
        if !self.has_assemblies() {
            return None;
        }
        let mut out = AckeeLiveryLayer::default();
        host_call!(self, livery_layer, entity.0, index, &mut out).then(|| LiveryLayer {
            at: vec3(out.at),
            rotation: vec3(out.rotation),
            size: vec3(out.size),
            color: Color::rgba(out.color.r, out.color.g, out.color.b, out.color.a),
            way: way(out.way),
            disc: out.disc != 0,
        })
    }

    /// The picture of a layer.
    pub fn livery_layer_image(&self, entity: Entity, index: u32) -> String {
        if !self.has_assemblies() {
            return String::new();
        }
        text(|out, capacity| host_call!(self, livery_layer_image, entity.0, index, out, capacity))
    }

    /// Takes a layer off. Whether there was one.
    pub fn livery_layer_remove(&mut self, entity: Entity, index: u32) -> bool {
        self.has_assemblies() && host_call!(self, livery_layer_remove, entity.0, index)
    }

    /// How many layers an entity's livery has.
    pub fn livery_layer_count(&self, entity: Entity) -> u32 {
        if !self.has_assemblies() {
            return 0;
        }
        host_call!(self, livery_layer_count, entity.0)
    }

    /// An entity's livery as the text of a `*.livery.ron`.
    pub fn livery_export(&self, entity: Entity) -> String {
        if !self.has_assemblies() {
            return String::new();
        }
        text(|out, capacity| host_call!(self, livery_export, entity.0, out, capacity))
    }

    /// Paints an entity's mesh as a text of [`Context::livery_export`] says.
    pub fn livery_import(&mut self, entity: Entity, text: &str) -> bool {
        self.has_assemblies()
            && host_call!(
                self,
                livery_import,
                entity.0,
                text.as_ptr().cast(),
                text.len()
            )
    }

    /// Gives an entity's mesh its own materials back. Whether it had a livery.
    pub fn livery_remove(&mut self, entity: Entity) -> bool {
        self.has_assemblies() && host_call!(self, livery_remove, entity.0)
    }
}
