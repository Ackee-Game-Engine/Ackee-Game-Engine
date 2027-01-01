//! Engine components as query data (ABI 1.57, ADR 0157).
//!
//! Name these in a system's query beside your own data and `Transform`:
//!
//! ```ignore
//! #[system(stage = update, parallel)]
//! fn street_lights(ctx: &SystemCtx, mut lamps: Query<&mut PointLight>) {
//!     for lamp in lamps.iter() {
//!         lamp.intensity = 800.0;
//!     }
//! }
//! ```
//!
//! Each is the engine's copy of a component's runtime values, kept in step by the engine's
//! `engine data.*` rules: lights and cameras are read at the start of a frame and written back at
//! its end; a body's velocity is written into the physics before each step and read back after
//! it. A system's write reaches the engine, checked first (negative ranges become zero and so
//! on). The engine adds and removes them with their source components; commands cannot insert
//! them.
//!
//! Each names its term `engine.<Name>`, so a module's own data component of the same name is
//! never confused with it.

use ackee_script_api::*;

use crate::{Context, Entity, Term, Vec3};

macro_rules! engine_data {
    ($(#[$meta:meta])* $name:ident = $term:literal as $c:ident { $($(#[$fmeta:meta])* $field:ident: $ty:ty),* $(,)? }) => {
        $(#[$meta])*
        #[repr(C)]
        #[derive(Debug, Clone, Copy, PartialEq, Default)]
        pub struct $name {
            $($(#[$fmeta])* pub $field: $ty),*
        }

        // SAFETY: laid out as its C struct (asserted below).
        unsafe impl Term for $name {
            const TERM: &'static str = $term;
            const WRITABLE: bool = true;
        }

        const _: () = {
            assert!(size_of::<$name>() == size_of::<$c>());
            $(assert!(std::mem::offset_of!($name, $field) == std::mem::offset_of!($c, $field));)*
        };
    };
}

engine_data! {
    /// A rigid body's velocity (`AckeeVelocityData`). Write it to set the body moving.
    Velocity = "engine.Velocity" as AckeeVelocityData {
        /// Metres per second.
        linear: Vec3,
        /// Radians per second about each world axis.
        angular: Vec3,
    }
}

engine_data! {
    /// A point light's runtime values (`AckeePointLightData`).
    PointLight = "engine.PointLight" as AckeePointLightData {
        /// Linear RGB.
        color: Vec3,
        /// Lumens.
        intensity: f32,
        range: f32,
        /// Kelvin; 6500 is white.
        temperature: f32,
        radius: f32,
        /// 0 or 1.
        shadows: u32,
    }
}

engine_data! {
    /// A spot light's runtime values (`AckeeSpotLightData`).
    SpotLight = "engine.SpotLight" as AckeeSpotLightData {
        color: Vec3,
        /// Candela along the axis.
        intensity: f32,
        range: f32,
        /// Half-angles in radians.
        inner_angle: f32,
        outer_angle: f32,
        temperature: f32,
        radius: f32,
        volumetric: f32,
        shadows: u32,
    }
}

engine_data! {
    /// A directional light's runtime values (`AckeeDirectionalLightData`).
    DirectionalLight = "engine.DirectionalLight" as AckeeDirectionalLightData {
        color: Vec3,
        /// Kilolux.
        intensity: f32,
        ambient: Vec3,
        temperature: f32,
        angular_diameter: f32,
        shadows: u32,
    }
}

engine_data! {
    /// A camera's runtime values (`AckeeCameraData`).
    Camera = "engine.Camera" as AckeeCameraData {
        fov_y_radians: f32,
        near: f32,
        far: f32,
        /// 0 or 1: the first active camera draws the frame.
        active: u32,
    }
}

engine_data! {
    /// A road (`AckeeRoadData`, ABI 1.62), on the entity [`Context::road_build`] answers. The
    /// engine's to write.
    Road = "engine.Road" as AckeeRoadData {
        length: f32,
        width: f32,
        /// Metres of it that are decks.
        raised: f32,
        /// The steepest it climbs, as a rise over a run.
        grade: f32,
    }
}

engine_data! {
    /// A junction (`AckeeRoadJunctionData`, ABI 1.62), on the entity
    /// [`Context::road_junction_build`] answers. The engine's to write.
    RoadJunction = "engine.RoadJunction" as AckeeRoadJunctionData {
        /// Metres from its middle to the furthest of it.
        reach: f32,
        /// How many roads meet in it.
        roads: u32,
    }
}

engine_data! {
    /// A tunnel (`AckeeTunnelData`, ABI 1.60), on the entity [`Context::terrain_tunnel_create`]
    /// answers. Write `radius` to build it again at that radius.
    Tunnel = "engine.Tunnel" as AckeeTunnelData {
        /// Half its width, in metres.
        radius: f32,
        /// Its height in the middle, in metres.
        height: f32,
        /// Metres of tube, along its floor.
        length: f32,
        /// Where it meets open air.
        openings: u32,
    }
}

engine_data! {
    /// A body of water (`AckeeWaterBodyData`, ABI 1.61), a scene's or one
    /// [`Context::water_fill`] poured. Write `target` and `rate` to send it to another level,
    /// `level` to put it there, `color` and `clarity` to change what it looks like.
    WaterBody = "engine.WaterBody" as AckeeWaterBodyData {
        /// Where its surface is now, without waves, as a world height.
        level: f32,
        /// The level it is on its way to.
        target: f32,
        /// Metres a second; at once when 0.
        rate: f32,
        /// Square metres under it, of poured water; the engine's to write.
        area: f32,
        /// Each channel 0 to 1.
        color: Vec3,
        /// The metres of it through which almost nothing is seen.
        clarity: f32,
    }
}

/// What an entity with a collider wears while it is in water (`AckeeInWaterData`, ABI 1.61). The
/// engine adds and removes it, so a system can trigger on either; it is not for writing.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct InWater {
    /// The body of water.
    pub body: Entity,
    /// Metres from the surface down to the lowest of its collider.
    pub depth: f32,
    /// How much of its collider's height is under, 0 to 1.
    pub submerged: f32,
}

// SAFETY: laid out as `AckeeInWaterData` (asserted below), which is plain data.
unsafe impl Term for InWater {
    const TERM: &'static str = "engine.InWater";
    const WRITABLE: bool = false;
}

const _: () = {
    assert!(size_of::<InWater>() == size_of::<AckeeInWaterData>());
    assert!(
        std::mem::offset_of!(InWater, submerged)
            == std::mem::offset_of!(AckeeInWaterData, submerged)
    );
};

/// One field of an engine component's schema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentField {
    pub name: String,
    /// An `ACKEE_PROPERTY_*` constant.
    pub type_: u32,
    pub offset: u32,
}

/// An engine component's schema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentSchema {
    pub name: String,
    pub size: u32,
    pub version: u32,
    pub writable: bool,
    pub fields: Vec<ComponentField>,
}

impl Context<'_> {
    /// Whether the host has the ABI 1.57 engine components and their schemas.
    pub fn has_engine_data(&self) -> bool {
        self.api().abi_minor >= ACKEE_ENGINE_DATA_MINOR
    }

    /// The names of every engine component a query can name.
    pub fn engine_components(&self) -> Vec<String> {
        if !self.has_engine_data() {
            return Vec::new();
        }
        let count = host_call!(self, engine_component_count);
        (0..count)
            .filter_map(|index| {
                let length =
                    host_call!(self, engine_component_name, index, std::ptr::null_mut(), 0);
                let mut buffer = vec![0u8; length];
                host_call!(
                    self,
                    engine_component_name,
                    index,
                    buffer.as_mut_ptr().cast(),
                    length
                );
                String::from_utf8(buffer).ok()
            })
            .collect()
    }

    /// The schema of the engine component `name`.
    pub fn component_schema(&self, name: &str) -> Option<ComponentSchema> {
        if !self.has_engine_data() {
            return None;
        }
        let mut schema = AckeeComponentSchema::default();
        let found = host_call!(
            self,
            component_schema,
            name.as_ptr().cast(),
            name.len(),
            &mut schema
        );
        if !found {
            return None;
        }
        let fields = (0..schema.field_count)
            .filter_map(|index| {
                let mut field = AckeeComponentField::default();
                let length = host_call!(
                    self,
                    component_field,
                    name.as_ptr().cast(),
                    name.len(),
                    index,
                    &mut field,
                    std::ptr::null_mut(),
                    0
                );
                if length == 0 {
                    return None;
                }
                let mut buffer = vec![0u8; length];
                host_call!(
                    self,
                    component_field,
                    name.as_ptr().cast(),
                    name.len(),
                    index,
                    std::ptr::null_mut(),
                    buffer.as_mut_ptr().cast(),
                    length
                );
                Some(ComponentField {
                    name: String::from_utf8(buffer).ok()?,
                    type_: field.type_,
                    offset: field.offset,
                })
            })
            .collect();
        Some(ComponentSchema {
            name: name.to_owned(),
            size: schema.size,
            version: schema.version,
            writable: schema.flags & ACKEE_COMPONENT_WRITABLE != 0,
            fields,
        })
    }
}
