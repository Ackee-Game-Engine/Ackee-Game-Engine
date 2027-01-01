//! Rust SDK for Ackee gameplay modules.
//!
//! A module is a `cdylib` crate (edition 2024 or newer) that defines components and
//! exports them with [`module!`]:
//!
//! ```ignore
//! use ackee::prelude::*;
//!
//! #[derive(Component)]
//! pub struct Spinner {
//!     #[property]
//!     degrees_per_second: f32,
//! }
//!
//! impl Default for Spinner {
//!     fn default() -> Self {
//!         Self { degrees_per_second: 90.0 }
//!     }
//! }
//!
//! impl Behaviour for Spinner {
//!     fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
//!         ctx.transform_mut().rotate_y(self.degrees_per_second.to_radians() * dt);
//!     }
//! }
//!
//! ackee::module!("my_game", [Spinner]);
//! ```
//!
//! Properties can be strings, arrays, enums and structs too, with metadata for the editor
//! and replication (see [`Component`](macro@Component)); methods marked with
//! [`functions`] can be called by name from the engine and from other modules in either
//! language.
//!
//! Panics inside callbacks are caught at the module boundary and reported to the
//! engine log; they never unwind into the engine.
#![expect(
    unsafe_code,
    reason = "the Rust side of the C ABI a module exports and calls"
)]

/// Calls the host's [`AckeeApi`](ackee_script_api::AckeeApi) entry `$call` with the
/// context's host pointer before `$arg`s: how every ABI 1.51 method reaches the engine, so the
/// SDK's 1.51 calls add no `unsafe` block of their own (ADR 0125).
///
/// The caller has checked the host's `abi_minor`, so the entry is there. Every argument is a
/// plain value, null, or a pointer made from a live reference or slice beside the length passed
/// with it (`text.as_ptr().cast(), text.len()`): the host then reads and writes only memory the
/// module holds for the call, as the ABI's contract for each entry says.
macro_rules! host_call {
    ($ctx:expr, $call:ident $(, $arg:expr)* $(,)?) => {{
        let (call, host) = {
            let ctx: &$crate::Context<'_> = &$ctx;
            (ctx.api().$call, ctx.raw.host)
        };
        // SAFETY: the host's entry, called with the host pointer the engine passed to this
        // callback and arguments that are plain values or the module's own live memory (above).
        unsafe { call(host $(, $arg)*) }
    }};
}

mod action;
mod agents;
mod animators;
mod assembly;
mod audio;
mod building;
pub use assembly::{
    AssemblyInput, AssemblyPlace, AssemblyValue, Fitted, LayerWay, LiveryLayer, Paint, PlaceText,
};
mod vehicle_dynamics;
pub use vehicle_dynamics::{
    DeformPart, DeformableProfile, DriverStyle, LinePace, LinePlace, RoutePoint, TyreCondition,
    VehicleControls, VehicleTyre,
};
mod road_networks;
pub use road_networks::{NetworkNode, NetworkRoad};
mod characters;
mod cinematics;
mod clock;
mod connection;
mod content;
mod context;
mod crowd_agents;
mod data;
mod debug;
mod destruction;
mod display;
pub mod ease;
mod engine_data;
mod entity_materials;
mod far_field;
mod full_body;
mod functions;
mod fx_channels;
mod game_rules;
mod gameplay;
mod hierarchy;
mod instruments;
mod key;
mod latency;
pub mod layout;
pub mod mathf;
mod media;
mod meshes;
mod mix_desk;
mod music;
mod nav;
mod net;
mod online;
mod pad;
mod physics;
mod players;
mod privacy;
mod procedural;
mod ragdoll;
mod reactivity;
mod reflect;
mod render_extras;
mod rules;
mod servers;
mod sky;
mod sound;
mod spawn_with;
mod splines;
mod storefront;
mod streaming;
pub mod strings;
mod synth;
mod terraform;
mod terrain;
mod terrain_gen;
mod text;
mod text_extras;
mod time;
mod traffic;
mod transform;
mod triggers;
mod tunnels;
mod two_d;
mod ui;
mod ui_designer;
mod vehicles;
mod water;
mod water_bodies;
mod weather;
mod weather_map;
pub mod widgets;
mod world_building;
mod world_origin;

use std::ffi::CStr;

pub use ackee_macros::{
    Component, Data, Enum, Resource, Struct, functions, rule_function, system, test,
};
pub use action::{MontageId, MontageState, SequenceHandle};
pub use agents::{QueryItem, Sense};
pub use animators::MatchState;
pub use audio::{Bus, Reverb};
pub use building::{GateProfile, GateProgress, PlaceRules, Placement, SnapPoint, volume_between};
pub use characters::{
    AnimationEvent, AnimationParameter, FootFeatures, FootState, IntoAnimationParameter,
};
pub use cinematics::CineControl;
pub use clock::{Clock, DateTime};
pub use connection::{ConnectionEvent, TalkMode};
pub use content::{ContentInfo, Publishing, Visibility, WorkshopItem};
pub use context::{CharacterMove, Context, Entity, LogLevel, RayHit, TransformMut, log};
pub use crowd_agents::CrowdAgent;
pub use data::{
    Added, Bundle, Changed, Commands, CrowdAgentData, Data, GlobalTransform, Marked, Mut, Parent,
    Query, QueryData, QueryFilter, QueryIter, Res, ResMut, Resource, RunOf, Runs, Spawnable,
    System, SystemCtx, Term, With, Without,
};
pub use destruction::DestructibleState;
pub use display::{DisplayMode, Monitor, WindowMode, WindowState};
pub use ease::Ease;
pub use engine_data::{Assembly, EngineModel, VehicleSetup};
pub use engine_data::{
    Camera, ComponentField, ComponentSchema, DirectionalLight, Gate, InWater, PointLight, Road,
    RoadJunction, RoadNetwork, ScheduledRoute, SpotLight, TrafficDriver, Tunnel, Velocity,
    WaterBody,
};
pub use engine_data::{
    DeformableMesh, DriverAgent, Drivetrain, DrivingLine, VehicleAids, VehicleDamage,
};
pub use far_field::GridCell;
pub use functions::{OwnedValue, RuleFunction};
pub use fx_channels::ChannelStats;
pub use game_rules::{
    AbilityBlocked, AbilityCue, CameraBlend, CameraModifier, CameraShake, MatchPhase, MatchPlayer,
    PersistValue, Record, RecordValue,
};
pub use gameplay::{InputBinding, SmartSlot, TableCell, Wheel};
pub use glam::{Mat4, Quat, Vec2, Vec3, Vec4};
pub use instruments::{CvarDef, CvarKind};
pub use key::Key;
pub use latency::{DriverLatency, LatencyReport, LatencyTechnology, LowLatencyMode};
pub use media::{Align, Color, MouseButton, ProfileScope, Rect, text_width};
pub use meshes::{MaterialRef, MeshData, MeshFlags, MeshHandle, RuntimeMaterial, Submesh};
pub use mix_desk::SoundShape;
pub use music::{BusId, EqBand, Quantize};
pub use nav::{NavAgent, NavHit, NavLinkInfo, NavLinkKind, NavPath, NavPoint};
pub use net::{NetMode, NetOwner};
pub use online::{
    LeaderboardEntry, LobbyComparison, LobbyDistance, LobbyFilter, LobbyListing, LobbyQuery,
    LobbyValue, ScoreRange,
};
pub use pad::{InputDevice, Pad, PadAxis, PadButton, PadFamily, PadStick};
pub use physics::{JointAxis, LayerMask, Shape, ShapeHit};
pub use players::{PadCapabilities, PadMotion, PlayerEvent, PlayerInfo, TriggerEffect};
pub use privacy::{Consent, Sharing};
pub use procedural::ProceduralCell;
pub use ragdoll::{BoneHit, RagdollMode, RagdollModeKind, RagdollState};
pub use reactivity::Observe;
pub use reflect::{
    AArray, AString, ArgValue, ArrayElement, AssetPath, FunctionArg, FunctionReturn, Property,
    Value,
};
pub use render_extras::{CrowdBands, CrowdMember, Impostor};
pub use rules::RuleState;
pub use servers::ReplayState;
pub use sound::{Rolloff, Spatial};
pub use splines::SplineFrame;
pub use streaming::{AddedScene, SceneHandle};
pub use synth::SynthHandle;
pub use terraform::{Sculpt, SculptTool, TerrainClear};
pub use terrain::TerrainLayer;
pub use terrain_gen::{Biome, ScatterPoint};
pub use text::Font;
pub use text_extras::TextStyle;
pub use time::AssetState;
pub use traffic::{
    DriverProfile, LaneId, LanePlace, LaneProfile, LaneState, RoadLanes, Route, Timetable,
};
pub use transform::Transform;
pub use triggers::{
    ContactForceEvent, DeformDent, DeformPartOff, EventData, Events, GatePass, NetEvent,
    PartFailed, PhysicsEvent, SystemEvent, VehicleDamaged, WaterEvent,
};
pub use two_d::{Move2d, Skeleton2dEvent, Skeleton2dEventKind};
pub use ui::AccessRole;
pub use ui_designer::LayoutHandle;
pub use vehicles::{VehicleInput, VehicleState, VehicleWheel};
pub use weather::{Precipitation, Sound, Weather, WeatherEvent};
pub use weather_map::{PrecipitationKind, Season, SeasonInfo, Storm, StormCell, WeatherSample};
pub use world_building::{
    GroundArea, GroundReport, HeightmapPlacement, OverlayGrid, RoadPoint, RoadProfile,
};
pub use world_origin::WorldOrigin;

/// Raw C ABI types, for advanced use.
pub mod ffi {
    pub use ackee_script_api::*;
}

/// The types most modules need.
pub mod prelude {
    pub use crate::RuleState;
    pub use crate::{
        AArray, AString, Align, AnimationParameter, AssetPath, AssetState, Behaviour, Bus,
        CharacterMove, Color, Component, Consent, Context, DisplayMode, Ease, Entity, Font,
        FootFeatures, FootState, InputDevice, IntoAnimationParameter, JointAxis, Key, LayerMask,
        LogLevel, Mat4, Monitor, MouseButton, NavAgent, NavHit, NavLinkInfo, NavLinkKind, NavPath,
        NavPoint, NetMode, NetOwner, Observe, Pad, PadAxis, PadButton, PadFamily, PadStick,
        Precipitation, Quat, RagdollMode, RayHit, Rect, Reverb, Rolloff, Shape, ShapeHit, Sharing,
        Sound, Spatial, SynthHandle, TerrainLayer, Transform, Value, Vec2, Vec3, Vec4,
        VehicleInput, VehicleState, VehicleWheel, Weather, WeatherEvent, WeatherSample, WindowMode,
        WindowState,
    };
    pub use crate::{
        Added, Changed, Commands, CrowdAgentData, Data, GlobalTransform, Marked, Mut, Parent,
        Query, Res, ResMut, Resource, SystemCtx, With, Without, rule_function, system,
    };
    pub use crate::{Assembly, EngineModel, PartFailed, VehicleSetup};
    pub use crate::{
        AssemblyInput, AssemblyPlace, AssemblyValue, Fitted, LayerWay, LiveryLayer, Paint,
        PlaceText,
    };
    pub use crate::{
        Camera, DirectionalLight, Gate, InWater, PointLight, Road, RoadJunction, RoadNetwork,
        ScheduledRoute, SpotLight, TrafficDriver, Tunnel, Velocity, WaterBody,
    };
    pub use crate::{
        ContactForceEvent, EventData, Events, GatePass, NetEvent, PhysicsEvent, SystemEvent,
        WaterEvent,
    };
    pub use crate::{ContentInfo, Publishing, Visibility};
    pub use crate::{
        DeformDent, DeformPartOff, DeformableMesh, DriverAgent, Drivetrain, DrivingLine,
        VehicleAids, VehicleDamage, VehicleDamaged,
    };
    pub use crate::{
        DeformPart, DeformableProfile, DriverStyle, LinePace, LinePlace, RoutePoint, TyreCondition,
        VehicleControls, VehicleTyre,
    };
    pub use crate::{
        DriverProfile, LaneId, LanePlace, LaneProfile, LaneState, RoadLanes, Route, Timetable,
    };
    pub use crate::{GateProfile, GateProgress, PlaceRules, Placement, SnapPoint, volume_between};
    pub use crate::{
        GroundArea, GroundReport, HeightmapPlacement, OverlayGrid, RoadPoint, RoadProfile,
    };
    pub use crate::{MaterialRef, MeshData, MeshFlags, MeshHandle, RuntimeMaterial, Submesh};
    pub use crate::{NetworkNode, NetworkRoad};
    pub use crate::{Sculpt, SculptTool, TerrainClear};
}

/// A component type that can be attached to entities. Derive it with `#[derive(Component)]`.
pub trait Component: Default + 'static {
    /// Type name as seen by the engine (`module.Name`).
    const NAME: &'static CStr;
    /// Reflected properties (fields marked `#[property]`).
    const FIELDS: &'static [__private::FieldInfo];
    /// Property metadata, parallel to `FIELDS`.
    const FIELD_EXTS: &'static [__private::FieldExt] = &[];
    /// Events the component can emit (`#[event(...)]`).
    const EVENTS: &'static [__private::EventEntry] = &[];
    /// `#[component(parallel)]`: the engine may run this type's `on_tick` and `on_fixed_tick`
    /// for several entities at once, on different threads.
    ///
    /// Opting in is a promise about the callbacks: they may read and write **their own**
    /// entity and fields and queue engine requests (despawning, sounds, events, logging), and
    /// nothing else. Any other call returns its default and is logged once for the type. A
    /// callback that touches a `static`, a global, or another entity's component must not be
    /// flagged — nothing can check that for you.
    const PARALLEL: bool = false;
    /// `#[require(Other, "Transform")]` (ABI 1.49): the components this one requires, added
    /// with their defaults whenever it is added to an entity without them. Named as
    /// [`Context::require_component`] names them -- this module's own types by their names
    /// first -- and declared in the module, so they hold from the moment it loads until it
    /// unloads. An older engine ignores them.
    const REQUIRES: &'static [&'static str] = &[];
    /// Adds the enums and structs the component's properties and events use.
    fn register_types(_types: &mut __private::TypeRegistry) {}
}

/// Lifecycle callbacks, in the spirit of Unity's `Start`/`Update` and Unreal's `BeginPlay`/`Tick`.
pub trait Behaviour: Component {
    /// Called once, on the first update after the component is added.
    fn on_begin_play(&mut self, _ctx: &mut Context<'_>) {}
    /// Called every frame with the frame time in seconds.
    fn on_tick(&mut self, _ctx: &mut Context<'_>, _delta_seconds: f32) {}
    /// Called once per fixed simulation step (60 per second by default), before physics,
    /// with the step length in seconds. Starts after `on_begin_play`.
    fn on_fixed_tick(&mut self, _ctx: &mut Context<'_>, _step_seconds: f32) {}
    /// Called when the entity is despawned (if play had begun).
    fn on_end_play(&mut self, _ctx: &mut Context<'_>) {}
    /// On a client, after the server changed a property marked `notify` (and after that
    /// property's own notify function), with the property's name.
    fn on_rep_notify(&mut self, _ctx: &mut Context<'_>, _field: &str) {}
    /// On a server, when a client has joined.
    fn on_client_connected(&mut self, _ctx: &mut Context<'_>, _client: u32) {}
    /// On a server, when a client has left.
    fn on_client_disconnected(&mut self, _ctx: &mut Context<'_>, _client: u32) {}
}

/// Exports the module entry point. Use exactly once per module crate, at its root.
///
/// ```ignore
/// ackee::module!("my_game", [Spinner, Health]);
/// ```
///
/// The entry point is `ackee_module_init`: an exported symbol when the module is a library the
/// engine loads, and a plain public function (`my_game::ackee_module_init`) with the SDK's
/// `static-link` feature, for linking the module into a player executable.
#[macro_export]
macro_rules! module {
    (
        $name:literal, [$($component:ty),* $(,)?]
        $(, data: [$($data:ty),* $(,)?])?
        $(, resources: [$($resource:ty),* $(,)?])?
        $(, systems: [$($system:ident),* $(,)?])?
        $(, functions: [$($function:ident),* $(,)?])?
        $(,)?
    ) => {
        $crate::__entry_point! {
        /// Entry point called by the Ackee engine after loading this module.
        ///
        /// # Safety
        /// Must only be called by the engine, with a valid API table.
        pub unsafe extern "C" fn ackee_module_init(
            api: *const $crate::ffi::AckeeApi,
        ) -> *const $crate::ffi::AckeeModuleDesc {
            static DESC: ::std::sync::OnceLock<$crate::__private::ModuleDesc> = ::std::sync::OnceLock::new();
            $crate::__private::init_module(api, || {
                DESC.get_or_init(|| {
                    #[allow(unused_imports)]
                    use $crate::__private::NoFunctions as _;
                    #[allow(unused_imports)]
                    use $crate::__private::NoTest as _;
                    $crate::__private::ModuleDesc::with_data(
                        ::core::concat!($name, "\0"),
                        $crate::__private::module_edition!(),
                        ::std::vec![$($crate::__private::component_entry::<$component>(
                            <$component>::__ackee_functions(),
                        )),*],
                        ::std::vec![$($($crate::__private::data_entry::<$data>()),*)?],
                        ::std::vec![$($($crate::__private::resource_entry::<$resource>()),*)?],
                        ::std::vec![$($(<$system as $crate::System>::declaration()),*)?],
                        ::std::vec![$($(<$function as $crate::RuleFunction>::entry()),*)?],
                    )
                    .with_tests(::std::vec![$(<$component>::__ackee_test()),*])
                })
            })
        }
        }
    };
}

#[cfg(not(feature = "static-link"))]
#[doc(hidden)]
#[macro_export]
macro_rules! __entry_point {
    ($item:item) => {
        #[unsafe(no_mangle)]
        $item
    };
}

#[cfg(feature = "static-link")]
#[doc(hidden)]
#[macro_export]
macro_rules! __entry_point {
    ($item:item) => {
        $item
    };
}

#[doc(hidden)]
pub mod __private {
    use std::ffi::{CStr, c_void};
    use std::panic::{AssertUnwindSafe, catch_unwind};

    pub use ackee_macros::__module_edition as module_edition;
    use ackee_script_api::*;

    pub use crate::data::{
        DataEntry, DataTables, SystemDecl, data_entry, resource_entry, run_system,
    };
    pub use crate::functions::{
        EventEntry, FunctionEntry, FunctionTable, NoFunctions, NoTest, ParamEntry,
        RuleFunctionEntry, TestDecl, invoke, invoke_rule,
    };
    use crate::{Behaviour, Component, Context, LogLevel, Property};

    /// An [`AckeeFieldInfo`] that can live in a `const`.
    #[repr(transparent)]
    #[derive(Debug, Clone, Copy)]
    pub struct FieldInfo(AckeeFieldInfo);

    impl FieldInfo {
        pub const fn new(name: &'static CStr, type_: u32, offset: usize) -> Self {
            assert!(offset <= u32::MAX as usize, "property offset too large");
            Self(AckeeFieldInfo {
                name: name.as_ptr(),
                type_,
                offset: offset as u32,
            })
        }
    }

    const fn c_ptr(text: Option<&'static CStr>) -> *const std::ffi::c_char {
        match text {
            Some(text) => text.as_ptr(),
            None => std::ptr::null(),
        }
    }

    /// An [`AckeeFieldExt`] that can live in a `const`, built with `#[property(...)]`
    /// options.
    #[repr(transparent)]
    #[derive(Debug, Clone, Copy)]
    pub struct FieldExt(AckeeFieldExt);

    impl FieldExt {
        pub const fn of<T: Property>() -> Self {
            Self(AckeeFieldExt {
                flags: 0,
                element_type: T::ELEMENT_TYPE,
                type_name: c_ptr(T::TYPE_NAME),
                array_length: T::ARRAY_LENGTH,
                quantize_bits: 0,
                quantize_min: 0.0,
                quantize_max: 0.0,
                range_min: 0.0,
                range_max: 0.0,
                step: 0.0,
                tooltip: std::ptr::null(),
                category: std::ptr::null(),
                notify: std::ptr::null(),
            })
        }

        pub const fn with_flags(mut self, flags: u32) -> Self {
            self.0.flags |= flags;
            self
        }

        pub const fn with_range(mut self, min: f64, max: f64) -> Self {
            self.0.flags |= ACKEE_FIELD_HAS_RANGE;
            self.0.range_min = min;
            self.0.range_max = max;
            self
        }

        pub const fn with_step(mut self, step: f64) -> Self {
            self.0.flags |= ACKEE_FIELD_HAS_STEP;
            self.0.step = step;
            self
        }

        pub const fn with_quantization(mut self, min: f64, max: f64, bits: u32) -> Self {
            self.0.quantize_min = min;
            self.0.quantize_max = max;
            self.0.quantize_bits = bits;
            self
        }

        pub const fn with_tooltip(mut self, text: &'static CStr) -> Self {
            self.0.tooltip = text.as_ptr();
            self
        }

        pub const fn with_category(mut self, text: &'static CStr) -> Self {
            self.0.category = text.as_ptr();
            self
        }

        pub const fn with_notify(mut self, function: &'static CStr) -> Self {
            self.0.notify = function.as_ptr();
            self
        }
    }

    // SAFETY: the pointers inside refer to 'static C strings.
    unsafe impl Sync for FieldExt {}

    /// A named value of an enum, for `#[derive(Enum)]`.
    #[repr(transparent)]
    #[derive(Debug, Clone, Copy)]
    pub struct EnumValue(AckeeEnumValue);

    impl EnumValue {
        pub const fn new(name: &'static CStr, value: i32) -> Self {
            Self(AckeeEnumValue {
                name: name.as_ptr(),
                value,
                _reserved: 0,
            })
        }
    }

    /// The enums and structs a module uses, collected while its description is built.
    #[derive(Debug, Default)]
    pub struct TypeRegistry {
        enums: Vec<AckeeEnumInfo>,
        structs: Vec<AckeeStructInfo>,
    }

    /// Whether a registered name (a 'static C string) equals `name`.
    fn same_name(registered: *const std::ffi::c_char, name: &CStr) -> bool {
        // SAFETY: registered names come from `&'static CStr`s.
        unsafe { CStr::from_ptr(registered) == name }
    }

    impl TypeRegistry {
        pub fn add_enum(&mut self, name: &'static CStr, values: &'static [EnumValue]) {
            if self.enums.iter().any(|e| same_name(e.name, name)) {
                return;
            }
            self.enums.push(AckeeEnumInfo {
                name: name.as_ptr(),
                values: values.as_ptr().cast(),
                value_count: values.len() as u32,
                _reserved: 0,
            });
        }

        /// Adds a struct; returns `false` if it was already registered (so the caller
        /// doesn't register its field types again).
        pub fn add_struct(
            &mut self,
            name: &'static CStr,
            size: usize,
            align: usize,
            fields: &'static [FieldInfo],
            field_exts: &'static [FieldExt],
        ) -> bool {
            if self.structs.iter().any(|s| same_name(s.name, name)) {
                return false;
            }
            self.structs.push(AckeeStructInfo {
                name: name.as_ptr(),
                size: size as u64,
                align: align as u64,
                fields: fields.as_ptr().cast(),
                field_count: fields.len() as u32,
                field_ext_size: size_of::<AckeeFieldExt>() as u32,
                field_ext: field_exts.as_ptr().cast(),
            });
            true
        }
    }

    /// Owns the module description handed to the engine.
    #[derive(Debug)]
    pub struct ModuleDesc {
        desc: AckeeModuleDesc,
        _components: Vec<AckeeComponentInfo>,
        _component_exts: Vec<AckeeComponentExt>,
        _requirements: Vec<Vec<AckeeRequirementInfo>>,
        _types: TypeRegistry,
        _ext: Box<AckeeModuleExt>,
        _tests: Vec<AckeeTestInfo>,
        _data: DataTables,
        _functions: Vec<FunctionEntry>,
    }

    // SAFETY: the description only points at `'static` data and this struct's own
    // heap buffers, and is never mutated after construction.
    unsafe impl Send for ModuleDesc {}
    // SAFETY: as above.
    unsafe impl Sync for ModuleDesc {}

    /// One component's entries in the module description.
    #[derive(Debug, Clone)]
    pub struct ComponentEntry {
        pub info: AckeeComponentInfo,
        pub ext: AckeeComponentExt,
        /// What `ext.requirements` points into (ABI 1.49).
        pub requirements: Vec<AckeeRequirementInfo>,
        pub register_types: fn(&mut TypeRegistry),
        pub register_function_types: fn(&mut TypeRegistry),
    }

    impl ModuleDesc {
        pub fn new(
            name_with_nul: &'static str,
            edition: u32,
            entries: Vec<ComponentEntry>,
        ) -> Self {
            Self::with_data(
                name_with_nul,
                edition,
                entries,
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
            )
        }

        /// [`ModuleDesc::new`] with data components, resources and systems (ABI 1.52), and rule
        /// functions (ABI 1.59).
        pub fn with_data(
            name_with_nul: &'static str,
            edition: u32,
            entries: Vec<ComponentEntry>,
            data: Vec<DataEntry>,
            resources: Vec<DataEntry>,
            systems: Vec<SystemDecl>,
            functions: Vec<RuleFunctionEntry>,
        ) -> Self {
            let toolchain = concat!(env!("ACKEE_RUSTC_VERSION"), "\0");
            let components: Vec<AckeeComponentInfo> = entries.iter().map(|e| e.info).collect();
            let component_exts: Vec<AckeeComponentExt> = entries.iter().map(|e| e.ext).collect();
            // The requirement tables the extension entries point into; moving the vectors
            // keeps their buffers where they are.
            let requirements: Vec<Vec<AckeeRequirementInfo>> =
                entries.iter().map(|e| e.requirements.clone()).collect();
            let component_exts: Vec<AckeeComponentExt> = component_exts
                .into_iter()
                .zip(&requirements)
                .map(|(mut ext, table)| {
                    ext.requirements = match table.is_empty() {
                        true => std::ptr::null(),
                        false => table.as_ptr(),
                    };
                    ext
                })
                .collect();
            let mut types = TypeRegistry::default();
            for entry in &entries {
                (entry.register_types)(&mut types);
                (entry.register_function_types)(&mut types);
            }
            for function in &functions {
                (function.register)(&mut types);
            }
            let functions: Vec<FunctionEntry> = functions.iter().map(|f| f.entry).collect();
            // Before the extension points at the type tables: data fields add to them.
            let tables = DataTables::new(data, resources, systems, &mut types);
            let ext = Box::new(AckeeModuleExt {
                struct_size: size_of::<AckeeModuleExt>() as u32,
                component_ext_size: size_of::<AckeeComponentExt>() as u32,
                component_ext: component_exts.as_ptr(),
                enum_count: types.enums.len() as u32,
                enum_info_size: size_of::<AckeeEnumInfo>() as u32,
                enums: types.enums.as_ptr(),
                struct_count: types.structs.len() as u32,
                struct_info_size: size_of::<AckeeStructInfo>() as u32,
                structs: types.structs.as_ptr(),
                test_count: 0,
                test_info_size: size_of::<AckeeTestInfo>() as u32,
                tests: std::ptr::null(),
                data_count: tables.data.len() as u32,
                data_info_size: size_of::<AckeeDataInfo>() as u32,
                data: tables.data.as_ptr(),
                system_count: tables.systems.len() as u32,
                system_info_size: size_of::<AckeeSystemInfo>() as u32,
                systems: tables.systems.as_ptr(),
                resource_count: tables.resources.len() as u32,
                resource_info_size: size_of::<AckeeDataInfo>() as u32,
                resources: tables.resources.as_ptr(),
                function_count: functions.len() as u32,
                function_size: size_of::<AckeeFunctionInfo>() as u32,
                functions: functions.as_ptr().cast(),
            });
            let desc = AckeeModuleDesc {
                abi_major: ACKEE_API_VERSION_MAJOR,
                abi_minor: ACKEE_API_VERSION_MINOR,
                name: name_with_nul.as_ptr().cast(),
                language: ACKEE_LANGUAGE_RUST,
                language_version: edition,
                toolchain: toolchain.as_ptr().cast(),
                components: components.as_ptr(),
                component_count: u32::try_from(components.len()).expect("too many components"),
                ext: &*ext,
            };
            Self {
                desc,
                _components: components,
                _component_exts: component_exts,
                _requirements: requirements,
                _types: types,
                _ext: ext,
                _tests: Vec::new(),
                _data: tables,
                _functions: functions,
            }
        }

        /// The module's tests (ABI 1.30), one an entry for the components that declare one.
        pub fn with_tests(mut self, tests: Vec<Option<crate::functions::TestDecl>>) -> Self {
            self._tests = tests
                .into_iter()
                .flatten()
                .map(|test| AckeeTestInfo {
                    name: test.name.as_ptr().cast(),
                    component: test.component.as_ptr().cast(),
                    scene: test.scene.as_ptr().cast(),
                    replay: test
                        .replay
                        .map_or(std::ptr::null(), |replay| replay.as_ptr().cast()),
                    frames: test.frames,
                })
                .collect();
            self._ext.test_count = self._tests.len() as u32;
            self._ext.tests = match self._tests.is_empty() {
                true => std::ptr::null(),
                false => self._tests.as_ptr(),
            };
            self
        }
    }

    pub fn init_module(
        api: *const AckeeApi,
        desc: impl FnOnce() -> &'static ModuleDesc,
    ) -> *const AckeeModuleDesc {
        crate::context::set_api(api);
        catch_unwind(AssertUnwindSafe(|| &desc().desc as *const AckeeModuleDesc))
            .unwrap_or(std::ptr::null())
    }

    pub const fn component_info<T: Behaviour>() -> AckeeComponentInfo {
        AckeeComponentInfo {
            name: T::NAME.as_ptr(),
            size: size_of::<T>() as u64,
            align: align_of::<T>() as u64,
            fields: T::FIELDS.as_ptr().cast(),
            field_count: T::FIELDS.len() as u32,
            construct: Some(construct::<T>),
            destruct: Some(destruct::<T>),
            on_begin_play: Some(on_begin_play::<T>),
            on_tick: Some(on_tick::<T>),
            on_end_play: Some(on_end_play::<T>),
        }
    }

    pub fn component_entry<T: Behaviour>(functions: FunctionTable) -> ComponentEntry {
        assert_eq!(
            T::FIELD_EXTS.len(),
            T::FIELDS.len(),
            "property metadata must parallel the properties"
        );
        ComponentEntry {
            info: component_info::<T>(),
            ext: AckeeComponentExt {
                on_fixed_tick: Some(on_fixed_tick::<T>),
                field_ext_size: size_of::<AckeeFieldExt>() as u32,
                function_count: functions.entries.len() as u32,
                field_ext: T::FIELD_EXTS.as_ptr().cast(),
                function_size: size_of::<AckeeFunctionInfo>() as u32,
                event_count: T::EVENTS.len() as u32,
                functions: functions.entries.as_ptr().cast(),
                event_size: size_of::<AckeeEventInfo>() as u32,
                _reserved: 0,
                events: T::EVENTS.as_ptr().cast(),
                on_rep_notify: Some(on_rep_notify::<T>),
                on_client_connected: Some(on_client_connected::<T>),
                on_client_disconnected: Some(on_client_disconnected::<T>),
                flags: if T::PARALLEL {
                    ACKEE_COMPONENT_PARALLEL
                } else {
                    0
                },
                requirement_count: T::REQUIRES.len() as u32,
                requirement_size: size_of::<AckeeRequirementInfo>() as u32,
                // Set by `ModuleDesc::new`, once the table has its place.
                requirements: std::ptr::null(),
            },
            requirements: T::REQUIRES
                .iter()
                .map(|name| AckeeRequirementInfo {
                    required: AckeeStr {
                        data: name.as_ptr().cast(),
                        length: name.len(),
                    },
                })
                .collect(),
            register_types: register_component_types::<T>,
            register_function_types: functions.register,
        }
    }

    fn register_component_types<T: Component>(types: &mut TypeRegistry) {
        T::register_types(types);
    }

    fn guard<T: Component>(callback: &str, f: impl FnOnce()) -> AckeeStatus {
        match catch_unwind(AssertUnwindSafe(f)) {
            Ok(()) => ACKEE_OK,
            Err(payload) => {
                report_panic::<T>(callback, &*payload);
                ACKEE_ERROR
            }
        }
    }

    /// What a panic said.
    pub(crate) fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
        payload
            .downcast_ref::<&str>()
            .map(|s| (*s).to_owned())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "non-string panic payload".into())
    }

    pub(crate) fn report_panic<T: Component>(callback: &str, payload: &(dyn std::any::Any + Send)) {
        let message = panic_text(payload);
        let type_name = T::NAME.to_str().unwrap_or("?");
        crate::log(
            LogLevel::Error,
            &format!("{type_name}::{callback} panicked: {message}"),
        );
    }

    unsafe extern "C" fn construct<T: Behaviour>(object: *mut c_void) -> AckeeStatus {
        // SAFETY: the engine passes a fresh allocation sized and aligned for `T`.
        guard::<T>("construct", || unsafe {
            object.cast::<T>().write(T::default())
        })
    }

    unsafe extern "C" fn destruct<T: Behaviour>(object: *mut c_void) {
        // SAFETY: the engine passes a live `T` exactly once.
        let _ = guard::<T>("drop", || unsafe { object.cast::<T>().drop_in_place() });
    }

    /// # Safety
    /// `object` must be a live `T` and `ctx` a valid context, both for the duration of the call.
    pub(crate) unsafe fn with_object<T: Component>(
        object: *mut c_void,
        ctx: *const AckeeContext,
        callback: &str,
        f: impl FnOnce(&mut T, &mut Context<'_>),
    ) -> AckeeStatus {
        guard::<T>(callback, || {
            // SAFETY: caller contract; the engine never calls into the same object re-entrantly.
            let (this, raw) = unsafe { (&mut *object.cast::<T>(), &*ctx) };
            // SAFETY: `raw` comes from the engine.
            let mut context = unsafe { Context::from_raw(raw) };
            f(this, &mut context);
        })
    }

    unsafe extern "C" fn on_begin_play<T: Behaviour>(
        object: *mut c_void,
        ctx: *const AckeeContext,
    ) -> AckeeStatus {
        // SAFETY: forwarded engine contract.
        unsafe {
            with_object::<T>(object, ctx, "on_begin_play", |this, ctx| {
                this.on_begin_play(ctx)
            })
        }
    }

    unsafe extern "C" fn on_tick<T: Behaviour>(
        object: *mut c_void,
        ctx: *const AckeeContext,
        dt: f32,
    ) -> AckeeStatus {
        // SAFETY: forwarded engine contract.
        unsafe { with_object::<T>(object, ctx, "on_tick", |this, ctx| this.on_tick(ctx, dt)) }
    }

    unsafe extern "C" fn on_fixed_tick<T: Behaviour>(
        object: *mut c_void,
        ctx: *const AckeeContext,
        step: f32,
    ) -> AckeeStatus {
        // SAFETY: forwarded engine contract.
        unsafe {
            with_object::<T>(object, ctx, "on_fixed_tick", |this, ctx| {
                this.on_fixed_tick(ctx, step)
            })
        }
    }

    unsafe extern "C" fn on_rep_notify<T: Behaviour>(
        object: *mut c_void,
        ctx: *const AckeeContext,
        field: AckeeStr,
    ) -> AckeeStatus {
        let name = if field.data.is_null() {
            ""
        } else {
            // SAFETY: the engine passes a valid UTF-8 name for the call.
            let bytes =
                unsafe { std::slice::from_raw_parts(field.data.cast::<u8>(), field.length) };
            std::str::from_utf8(bytes).unwrap_or("")
        };
        // SAFETY: forwarded engine contract.
        unsafe {
            with_object::<T>(object, ctx, "on_rep_notify", |this, ctx| {
                this.on_rep_notify(ctx, name)
            })
        }
    }

    unsafe extern "C" fn on_client_connected<T: Behaviour>(
        object: *mut c_void,
        ctx: *const AckeeContext,
        client: u32,
    ) -> AckeeStatus {
        // SAFETY: forwarded engine contract.
        unsafe {
            with_object::<T>(object, ctx, "on_client_connected", |this, ctx| {
                this.on_client_connected(ctx, client)
            })
        }
    }

    unsafe extern "C" fn on_client_disconnected<T: Behaviour>(
        object: *mut c_void,
        ctx: *const AckeeContext,
        client: u32,
    ) -> AckeeStatus {
        // SAFETY: forwarded engine contract.
        unsafe {
            with_object::<T>(object, ctx, "on_client_disconnected", |this, ctx| {
                this.on_client_disconnected(ctx, client)
            })
        }
    }

    unsafe extern "C" fn on_end_play<T: Behaviour>(
        object: *mut c_void,
        ctx: *const AckeeContext,
    ) -> AckeeStatus {
        // SAFETY: forwarded engine contract.
        unsafe {
            with_object::<T>(object, ctx, "on_end_play", |this, ctx| {
                this.on_end_play(ctx)
            })
        }
    }
}
