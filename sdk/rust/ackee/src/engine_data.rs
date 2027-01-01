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
    /// What is built on an entity (`AckeeAssemblyData`, ABI 1.67), on entities of
    /// [`Context::assembly_fit`] and a scene's `assembly`. The engine's to write.
    Assembly = "engine.Assembly" as AckeeAssemblyData {
        /// Kilograms of its parts, and where they are in its own space, metres.
        mass: f32,
        centre: Vec3,
        /// The parts on it, and those of them that have failed.
        parts: u32,
        failed: u32,
        /// How worn the most worn of them is, 0 to 1.
        wear: f32,
    }
}

engine_data! {
    /// The engine that an entity's parts make (`AckeeEngineModelData`, ABI 1.67). On an entity
    /// without a `vehicle` a system writes `rpm` and `throttle`; the rest is the engine's.
    EngineModel = "engine.EngineModel" as AckeeEngineModelData {
        /// Revolutions a minute, and the throttle from 0 to 1.
        rpm: f32,
        throttle: f32,
        /// Degrees Celsius. A system may write it.
        heat: f32,
        /// Newton-metres and watts at the crank.
        torque: f32,
        power: f32,
        /// Bar over the air about it.
        boost: f32,
        /// Air to fuel against what burns all of both: below 1 is rich.
        mixture: f32,
        /// Octane the fuel is short of; below 0 there is some to spare.
        knock: f32,
        /// Kilograms of fuel a second.
        fuel: f32,
    }
}

engine_data! {
    /// How a vehicle with `dynamics` is set up, in real units (`AckeeVehicleSetupData`, ABI 1.67).
    /// A system may write all of it. Of a vehicle built from parts, only what they let be tuned
    /// takes, within their bounds.
    VehicleSetup = "engine.VehicleSetup" as AckeeVehicleSetupData {
        /// Kilopascals when cold, at the first axle and at those behind it; 0 is the tyre's own.
        front_pressure: f32,
        rear_pressure: f32,
        /// Degrees the wheels lean, tops inwards below 0.
        front_camber: f32,
        rear_camber: f32,
        /// Degrees each wheel points inwards.
        front_toe: f32,
        rear_toe: f32,
        /// Newtons a metre at each wheel.
        front_spring: f32,
        rear_spring: f32,
        /// Newton-seconds a metre, pressed together and drawn apart.
        front_bump: f32,
        rear_bump: f32,
        front_rebound: f32,
        rear_rebound: f32,
        /// The anti-roll bars, newtons a metre.
        front_bar: f32,
        rear_bar: f32,
        /// Metres the springs stand higher.
        front_ride_height: f32,
        rear_ride_height: f32,
        /// Newton-metres a limited differential holds at rest.
        front_preload: f32,
        rear_preload: f32,
        /// The ratio after the gearbox, and those of its gears; 0 for one it has not.
        final_drive: f32,
        gear1: f32,
        gear2: f32,
        gear3: f32,
        gear4: f32,
        gear5: f32,
        gear6: f32,
        gear7: f32,
        gear8: f32,
        /// Newton-metres of all the brakes together, and the share of them at the front.
        brake_torque: f32,
        brake_bias: f32,
        /// How many times further the steering wheel turns than the road wheels.
        steer_ratio: f32,
        /// Degrees of its first wing or flap and of its second.
        wing1: f32,
        wing2: f32,
    }
}

engine_data! {
    /// A vehicle's drive (`AckeeDrivetrainData`, ABI 1.66), on vehicles whose scene gives them
    /// `dynamics`. A system may write its gearbox.
    Drivetrain = "engine.Drivetrain" as AckeeDrivetrainData {
        /// `ACKEE_GEARBOX_*`.
        gearbox: u32,
        /// -1 is reverse, 0 neutral.
        gear: i32,
        /// The gear it is going into, and the seconds until it is there.
        next_gear: i32,
        shifting: f32,
        /// Revolutions a minute.
        rpm: f32,
        /// What the engine has of the throttle, and how much of it the clutch holds, 0 to 1.
        throttle: f32,
        clutch: f32,
        /// Newton-metres through the clutch.
        torque: f32,
    }
}

engine_data! {
    /// What helps whoever drives (`AckeeVehicleAidsData`, ABI 1.66), on vehicles with `dynamics`. A
    /// system may write all of it.
    VehicleAids = "engine.VehicleAids" as AckeeVehicleAidsData {
        /// Shares, 0 without it.
        traction: f32,
        antilock: f32,
        stability: f32,
        /// How much faster or slower than the ground a wheel may turn, as a share.
        traction_slip: f32,
        brake_slip: f32,
    }
}

engine_data! {
    /// How badly a vehicle is harmed, each 0 to 1 (`AckeeVehicleDamageData`, ABI 1.66), on vehicles
    /// with `dynamics`. A system may write it: 0 is a repair.
    VehicleDamage = "engine.VehicleDamage" as AckeeVehicleDamageData {
        /// The worst of its wheels; written, all of them are as bad.
        suspension: f32,
        aero: f32,
        engine: f32,
        gearbox: f32,
    }
}

engine_data! {
    /// A driving line (`AckeeDrivingLineData`, ABI 1.66), on entities of
    /// [`Context::driving_line_set`] and a scene's `driving_line`. The engine's to write.
    DrivingLine = "engine.DrivingLine" as AckeeDrivingLineData {
        /// Metres, and the seconds it takes at the line's speeds.
        length: f32,
        seconds: f32,
        /// Metres a second in its slowest place.
        slowest: f32,
        places: u32,
        /// 1 where its end is its beginning.
        closed: u32,
    }
}

engine_data! {
    /// Somebody driving (`AckeeDriverAgentData`, ABI 1.66), on vehicles of
    /// [`Context::driver_agent_set`] and a scene's `driver_agent`. A system may write how they
    /// drive, and along what.
    DriverAgent = "engine.DriverAgent" as AckeeDriverAgentData {
        /// The entity with the line.
        line: Entity,
        /// As [`DriverStyle`](crate::DriverStyle) has them.
        skill: f32,
        aggression: f32,
        mistakes: f32,
        pace: f32,
        seed: u32,
        /// Metres along the line and to its right, and the rounds made of a closed one.
        distance: f32,
        offset: f32,
        rounds: u32,
    }
}

engine_data! {
    /// An entity that dents (`AckeeDeformableData`, ABI 1.66), of [`Context::deformable_set`] and a
    /// scene's `deformable`. A system may write how it does; the rest is the engine's.
    DeformableMesh = "engine.DeformableMesh" as AckeeDeformableData {
        /// As [`DeformableProfile`](crate::DeformableProfile) has them.
        harmless: f32,
        give: f32,
        radius: f32,
        deepest: f32,
        /// The depth of its deepest dent as a share of `deepest`.
        damage: f32,
        dents: u32,
        /// The parts that came off or broke.
        parts_off: u32,
    }
}

engine_data! {
    /// A network of roads (`AckeeRoadNetworkData`, ABI 1.65), on entities of
    /// [`Context::road_network_load`] and a scene's `road_network`. A system may write its reach.
    RoadNetwork = "engine.RoadNetwork" as AckeeRoadNetworkData {
        /// Metres from a streaming source within which its roads are built; everywhere at 0.
        reach: f32,
        /// Metres of all its roads together.
        length: f32,
        roads: u32,
        junctions: u32,
        lanes: u32,
        /// The roads and junctions that are built now.
        built: u32,
    }
}

engine_data! {
    /// A gate (`AckeeGateData`, ABI 1.64), on entities of [`Context::gate_set`] and a scene's
    /// `gate`. A system may write all but what it counts.
    Gate = "engine.Gate" as AckeeGateData {
        /// Half the size of its box about the entity's origin; its forward is the entity's, -Z.
        half_extents: Vec3,
        /// The gates that belong together, and its place among them.
        group: u32,
        order: u32,
        /// `ACKEE_GATE_ONE_WAY`.
        flags: u32,
        /// The collision layers of the bodies it notes; all at 0.
        layers: u32,
        /// How often it was passed, and the last to pass.
        passes: u32,
        last: Entity,
    }
}

engine_data! {
    /// A driver (`AckeeTrafficDriverData`, ABI 1.63), on entities of
    /// [`Context::traffic_driver_add`]. A system may write where it goes, how it drives and where
    /// it is.
    TrafficDriver = "engine.TrafficDriver" as AckeeTrafficDriverData {
        /// The lane it is on and metres from its start.
        lane: u32,
        distance: f32,
        speed: f32,
        /// Metres to the right of the lane's middle, while it changes lanes.
        side: f32,
        /// Where it goes; lane 0 for nowhere in particular.
        goal_lane: u32,
        goal_distance: f32,
        /// `ACKEE_TRAFFIC_*`; see the methods. The engine's to write.
        state: u32,
        kinds: u32,
        length: f32,
        /// A share of each lane's speed it drives at.
        pace: f32,
        acceleration: f32,
        braking: f32,
        /// Seconds it keeps behind the one in front, and metres between them when they stand.
        headway: f32,
        gap: f32,
    }
}

impl TrafficDriver {
    /// It stands where it was sent.
    pub fn arrived(&self) -> bool {
        self.state & ACKEE_TRAFFIC_ARRIVED != 0
    }

    /// It waits for its turn, a closed lane or room to go on to.
    pub fn waiting(&self) -> bool {
        self.state & ACKEE_TRAFFIC_WAITING != 0
    }

    /// No way leads to where it was sent, or its lane has gone.
    pub fn lost(&self) -> bool {
        self.state & ACKEE_TRAFFIC_LOST != 0
    }

    /// The physics moves it, as a vehicle near a camera.
    pub fn physical(&self) -> bool {
        self.state & ACKEE_TRAFFIC_PHYSICAL != 0
    }
}

engine_data! {
    /// A driver's timetable (`AckeeScheduledRouteData`, ABI 1.63). A system may write both to send
    /// it elsewhere.
    ScheduledRoute = "engine.ScheduledRoute" as AckeeScheduledRouteData {
        timetable: u32,
        /// The stop it goes to or stands at, from 0.
        stop: u32,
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
