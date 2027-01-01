// Ackee C++ SDK — data components, module resources and systems (ABI 1.52, Phase 26).
//
// A data component is plain data the engine stores in its own columns; a system is a free
// function whose parameters say what it reads and writes, run by the engine beside its own
// systems a run of rows at a time.
//
//     struct Velocity { ackee::Vec3 value{}; };
//     ACKEE_DATA(Velocity, value);
//
//     void integrate(ackee::SystemCtx& ctx,
//                    ackee::Query<ackee::Write<ackee::TransformData>, ackee::Read<Velocity>> movers) {
//         for (auto [transform, velocity] : movers) {
//             transform.translation += velocity.value * ctx.delta_seconds();
//         }
//     }
//     ACKEE_SYSTEM(integrate, ackee::fixed_update);
//
// What a system declares is generated from its signature, so the two cannot drift apart. A
// `Read<T>` yields a `const T&`; casting the `const` away defeats the declaration, and nothing
// at run time can see it.
//
// `ACKEE_DATA` and `ACKEE_RESOURCE` go at global namespace scope (as `ACKEE_ENUM` does), right
// after their struct and before any system or component that names it: a term's type is
// checked where it is used.
#pragma once

#include "core.hpp"

#include <cstddef>
#include <cstring>
#include <optional>
#include <string>
#include <string_view>
#include <tuple>
#include <type_traits>
#include <utility>
#include <vector>

namespace ackee {

// ----- Engine components a query can name ---------------------------------------------------

/// The engine's `Transform` as a query's column holds it: 48 bytes, the rotation at 16
/// (`AckeeTransformData`). Write through `Write<TransformData>`.
struct TransformData {
    Vec3 translation{};
    float pad0_ = 0.0f;
    Quat rotation{};
    Vec3 scale{1.0f, 1.0f, 1.0f};
    float pad1_ = 0.0f;

    [[nodiscard]] Transform transform() const noexcept { return Transform{translation, rotation, scale}; }
    void set(const Transform& t) noexcept {
        translation = t.translation;
        rotation = t.rotation;
        scale = t.scale;
    }
};
static_assert(sizeof(TransformData) == sizeof(AckeeTransformData));
static_assert(offsetof(TransformData, rotation) == offsetof(AckeeTransformData, rotation));
static_assert(offsetof(TransformData, scale) == offsetof(AckeeTransformData, scale));

/// The engine's world-space transform as of the last propagation (read only in a query).
struct GlobalTransformData {
    TransformData value{};
};

/// The entity an entity's transform is relative to (read only in a query).
struct ParentData {
    Entity parent{};
};
static_assert(sizeof(ParentData) == sizeof(AckeeEntity));

template <>
struct TermTraits<TransformData> {
    static constexpr std::string_view name = "Transform";
    static constexpr bool writable = true;
};
template <>
struct TermTraits<GlobalTransformData> {
    static constexpr std::string_view name = "GlobalTransform";
    static constexpr bool writable = false;
};
template <>
struct TermTraits<ParentData> {
    static constexpr std::string_view name = "Parent";
    static constexpr bool writable = false;
};

/// One agent of a crowd that walks, as the engine keeps it (Phase 67a): `AckeeCrowdAgentData`.
/// Places are on the crowd entity's ground plane, x and z relative to it. Write `goal` (or
/// `position`) and the crowd's next step takes it; the engine owns `crowd` and `slot` and
/// rewrites `velocity`, `band` and `arrived`. Agents are made and removed with the crowd calls,
/// never with `Commands`.
struct CrowdAgentData {
    Entity crowd{};
    Vec2 position{};
    Vec2 velocity{};
    Vec2 goal{};
    float radius = 0.0f;
    std::uint32_t slot = 0;
    /// 0 near, 1 mid, 2 far.
    std::uint32_t band = 0;
    /// 1 when within arrival distance of its goal.
    std::uint32_t arrived = 0;
};
static_assert(sizeof(CrowdAgentData) == sizeof(AckeeCrowdAgentData));
static_assert(offsetof(CrowdAgentData, position) == offsetof(AckeeCrowdAgentData, position));
static_assert(offsetof(CrowdAgentData, goal) == offsetof(AckeeCrowdAgentData, goal));
static_assert(offsetof(CrowdAgentData, arrived) == offsetof(AckeeCrowdAgentData, arrived));

template <>
struct TermTraits<CrowdAgentData> {
    static constexpr std::string_view name = "CrowdAgent";
    static constexpr bool writable = true;
    /// The crowd calls make agents; a command cannot.
    static constexpr bool insertable = false;
};

// Engine components as query data (ABI 1.57, ADR 0157). The engine keeps each in step with its
// source: lights and cameras are read at the start of a frame and written back at its end; a
// body's velocity goes into the physics before each step and comes out after it. Writes are
// checked before they reach the engine. Each term is `engine.<Name>`, so a module's own data
// component of the same name is never confused with it; commands cannot insert them.

/// A rigid body's velocity (`AckeeVelocityData`).
struct Velocity {
    /// Metres per second.
    Vec3 linear{};
    /// Radians per second about each world axis.
    Vec3 angular{};
};
static_assert(sizeof(Velocity) == sizeof(AckeeVelocityData));
static_assert(offsetof(Velocity, angular) == offsetof(AckeeVelocityData, angular));

/// A point light's runtime values (`AckeePointLightData`).
struct PointLight {
    Vec3 color{};
    /// Lumens.
    float intensity = 0.0f;
    float range = 0.0f;
    /// Kelvin; 6500 is white.
    float temperature = 0.0f;
    float radius = 0.0f;
    /// 0 or 1.
    std::uint32_t shadows = 0;
};
static_assert(sizeof(PointLight) == sizeof(AckeePointLightData));
static_assert(offsetof(PointLight, shadows) == offsetof(AckeePointLightData, shadows));

/// A spot light's runtime values (`AckeeSpotLightData`).
struct SpotLight {
    Vec3 color{};
    /// Candela along the axis.
    float intensity = 0.0f;
    float range = 0.0f;
    /// Half-angles in radians.
    float inner_angle = 0.0f;
    float outer_angle = 0.0f;
    float temperature = 0.0f;
    float radius = 0.0f;
    float volumetric = 0.0f;
    std::uint32_t shadows = 0;
};
static_assert(sizeof(SpotLight) == sizeof(AckeeSpotLightData));
static_assert(offsetof(SpotLight, shadows) == offsetof(AckeeSpotLightData, shadows));

/// A directional light's runtime values (`AckeeDirectionalLightData`).
struct DirectionalLight {
    Vec3 color{};
    /// Kilolux.
    float intensity = 0.0f;
    Vec3 ambient{};
    float temperature = 0.0f;
    float angular_diameter = 0.0f;
    std::uint32_t shadows = 0;
};
static_assert(sizeof(DirectionalLight) == sizeof(AckeeDirectionalLightData));
static_assert(offsetof(DirectionalLight, shadows) == offsetof(AckeeDirectionalLightData, shadows));

/// A camera's runtime values (`AckeeCameraData`).
struct Camera {
    float fov_y_radians = 0.0f;
    float near_plane = 0.0f;
    float far_plane = 0.0f;
    /// 0 or 1: the first active camera draws the frame.
    std::uint32_t active = 0;
};
static_assert(sizeof(Camera) == sizeof(AckeeCameraData));
static_assert(offsetof(Camera, active) == offsetof(AckeeCameraData, active));

/// A road (`AckeeRoadData`, ABI 1.62), on the entity `road_build` answers. The engine's to write.
struct Road {
    float length = 0.0f;
    float width = 0.0f;
    /// Metres of it that are decks.
    float raised = 0.0f;
    /// The steepest it climbs, as a rise over a run.
    float grade = 0.0f;
};
static_assert(sizeof(Road) == sizeof(AckeeRoadData));
static_assert(offsetof(Road, grade) == offsetof(AckeeRoadData, grade));

/// What is built on an entity (`AckeeAssemblyData`, ABI 1.67), on entities of `assembly_fit` and a
/// scene's `assembly`. The engine's to write.
struct Assembly {
    /// Kilograms of its parts, and where they are in its own space, metres.
    float mass = 0.0f;
    Vec3 centre{};
    /// The parts on it, and those of them that have failed.
    std::uint32_t parts = 0;
    std::uint32_t failed = 0;
    /// How worn the most worn of them is, 0 to 1.
    float wear = 0.0f;
};
static_assert(sizeof(Assembly) == sizeof(AckeeAssemblyData));
static_assert(offsetof(Assembly, wear) == offsetof(AckeeAssemblyData, wear));

/// The engine that an entity's parts make (`AckeeEngineModelData`, ABI 1.67). On an entity without
/// a `vehicle` a system writes `rpm` and `throttle`; the rest is the engine's.
struct EngineModel {
    /// Revolutions a minute, and the throttle from 0 to 1.
    float rpm = 0.0f;
    float throttle = 0.0f;
    /// Degrees Celsius. A system may write it.
    float heat = 0.0f;
    /// Newton-metres and watts at the crank.
    float torque = 0.0f;
    float power = 0.0f;
    /// Bar over the air about it.
    float boost = 0.0f;
    /// Air to fuel against what burns all of both: below 1 is rich.
    float mixture = 0.0f;
    /// Octane the fuel is short of; below 0 there is some to spare.
    float knock = 0.0f;
    /// Kilograms of fuel a second.
    float fuel = 0.0f;
};
static_assert(sizeof(EngineModel) == sizeof(AckeeEngineModelData));
static_assert(offsetof(EngineModel, fuel) == offsetof(AckeeEngineModelData, fuel));

/// How a vehicle with `dynamics` is set up, in real units (`AckeeVehicleSetupData`, ABI 1.67). A
/// system may write all of it. Of a vehicle built from parts, only what they let be tuned takes,
/// within their bounds.
struct VehicleSetup {
    /// Kilopascals when cold, at the first axle and at those behind it; 0 is the tyre's own.
    float front_pressure = 0.0f;
    float rear_pressure = 0.0f;
    /// Degrees the wheels lean, tops inwards below 0.
    float front_camber = 0.0f;
    float rear_camber = 0.0f;
    /// Degrees each wheel points inwards.
    float front_toe = 0.0f;
    float rear_toe = 0.0f;
    /// Newtons a metre at each wheel.
    float front_spring = 0.0f;
    float rear_spring = 0.0f;
    /// Newton-seconds a metre, pressed together and drawn apart.
    float front_bump = 0.0f;
    float rear_bump = 0.0f;
    float front_rebound = 0.0f;
    float rear_rebound = 0.0f;
    /// The anti-roll bars, newtons a metre.
    float front_bar = 0.0f;
    float rear_bar = 0.0f;
    /// Metres the springs stand higher.
    float front_ride_height = 0.0f;
    float rear_ride_height = 0.0f;
    /// Newton-metres a limited differential holds at rest.
    float front_preload = 0.0f;
    float rear_preload = 0.0f;
    /// The ratio after the gearbox, and those of its gears; 0 for one it has not.
    float final_drive = 0.0f;
    float gear1 = 0.0f;
    float gear2 = 0.0f;
    float gear3 = 0.0f;
    float gear4 = 0.0f;
    float gear5 = 0.0f;
    float gear6 = 0.0f;
    float gear7 = 0.0f;
    float gear8 = 0.0f;
    /// Newton-metres of all the brakes together, and the share of them at the front.
    float brake_torque = 0.0f;
    float brake_bias = 0.0f;
    /// How many times further the steering wheel turns than the road wheels.
    float steer_ratio = 0.0f;
    /// Degrees of its first wing or flap and of its second.
    float wing1 = 0.0f;
    float wing2 = 0.0f;
};
static_assert(sizeof(VehicleSetup) == sizeof(AckeeVehicleSetupData));
static_assert(offsetof(VehicleSetup, wing2) == offsetof(AckeeVehicleSetupData, wing2));

/// A vehicle's drive (`AckeeDrivetrainData`, ABI 1.66), on vehicles whose scene gives them
/// `dynamics`. A system may write its gearbox.
struct Drivetrain {
    /// `ACKEE_GEARBOX_*`.
    std::uint32_t gearbox = 0;
    /// -1 is reverse, 0 neutral.
    std::int32_t gear = 0;
    /// The gear it is going into, and the seconds until it is there.
    std::int32_t next_gear = 0;
    float shifting = 0.0f;
    /// Revolutions a minute.
    float rpm = 0.0f;
    /// What the engine has of the throttle, and how much of it the clutch holds, 0 to 1.
    float throttle = 0.0f;
    float clutch = 0.0f;
    /// Newton-metres through the clutch.
    float torque = 0.0f;
};
static_assert(sizeof(Drivetrain) == sizeof(AckeeDrivetrainData));
static_assert(offsetof(Drivetrain, torque) == offsetof(AckeeDrivetrainData, torque));

/// What helps whoever drives (`AckeeVehicleAidsData`, ABI 1.66), on vehicles with `dynamics`. A
/// system may write all of it.
struct VehicleAids {
    /// Shares, 0 without it.
    float traction = 0.0f;
    float antilock = 0.0f;
    float stability = 0.0f;
    /// How much faster or slower than the ground a wheel may turn, as a share.
    float traction_slip = 0.0f;
    float brake_slip = 0.0f;
};
static_assert(sizeof(VehicleAids) == sizeof(AckeeVehicleAidsData));
static_assert(offsetof(VehicleAids, brake_slip) == offsetof(AckeeVehicleAidsData, brake_slip));

/// How badly a vehicle is harmed, each 0 to 1 (`AckeeVehicleDamageData`, ABI 1.66), on vehicles
/// with `dynamics`. A system may write it: 0 is a repair.
struct VehicleDamage {
    /// The worst of its wheels; written, all of them are as bad.
    float suspension = 0.0f;
    float aero = 0.0f;
    float engine = 0.0f;
    float gearbox = 0.0f;
};
static_assert(sizeof(VehicleDamage) == sizeof(AckeeVehicleDamageData));
static_assert(offsetof(VehicleDamage, gearbox) == offsetof(AckeeVehicleDamageData, gearbox));

/// A driving line (`AckeeDrivingLineData`, ABI 1.66), on entities of `driving_line_set` and a
/// scene's `driving_line`. The engine's to write.
struct DrivingLine {
    /// Metres, and the seconds it takes at the line's speeds.
    float length = 0.0f;
    float seconds = 0.0f;
    /// Metres a second in its slowest place.
    float slowest = 0.0f;
    std::uint32_t places = 0;
    /// 1 where its end is its beginning.
    std::uint32_t closed = 0;
};
static_assert(sizeof(DrivingLine) == sizeof(AckeeDrivingLineData));
static_assert(offsetof(DrivingLine, closed) == offsetof(AckeeDrivingLineData, closed));

/// Somebody driving (`AckeeDriverAgentData`, ABI 1.66), on vehicles of `driver_agent_set` and a
/// scene's `driver_agent`. A system may write how they drive, and along what.
struct DriverAgent {
    /// The entity with the line.
    Entity line{};
    /// As `DriverStyle` has them.
    float skill = 0.0f;
    float aggression = 0.0f;
    float mistakes = 0.0f;
    float pace = 0.0f;
    std::uint32_t seed = 0;
    /// Metres along the line and to its right, and the rounds made of a closed one.
    float distance = 0.0f;
    float offset = 0.0f;
    std::uint32_t rounds = 0;
};
static_assert(sizeof(DriverAgent) == sizeof(AckeeDriverAgentData));
static_assert(offsetof(DriverAgent, rounds) == offsetof(AckeeDriverAgentData, rounds));

/// An entity that dents (`AckeeDeformableData`, ABI 1.66), of `deformable_set` and a scene's
/// `deformable`. A system may write how it does; the rest is the engine's.
struct DeformableMesh {
    /// As `DeformableProfile` has them.
    float harmless = 0.0f;
    float give = 0.0f;
    float radius = 0.0f;
    float deepest = 0.0f;
    /// The depth of its deepest dent as a share of `deepest`.
    float damage = 0.0f;
    std::uint32_t dents = 0;
    /// The parts that came off or broke.
    std::uint32_t parts_off = 0;
};
static_assert(sizeof(DeformableMesh) == sizeof(AckeeDeformableData));
static_assert(offsetof(DeformableMesh, parts_off) == offsetof(AckeeDeformableData, parts_off));

/// A network of roads (`AckeeRoadNetworkData`, ABI 1.65), on entities of `road_network_load` and a
/// scene's `road_network`. A system may write its reach.
struct RoadNetwork {
    /// Metres from a streaming source within which its roads are built; everywhere at 0.
    float reach = 0.0f;
    /// Metres of all its roads together.
    float length = 0.0f;
    std::uint32_t roads = 0;
    std::uint32_t junctions = 0;
    std::uint32_t lanes = 0;
    /// The roads and junctions that are built now.
    std::uint32_t built = 0;
};
static_assert(sizeof(RoadNetwork) == sizeof(AckeeRoadNetworkData));
static_assert(offsetof(RoadNetwork, built) == offsetof(AckeeRoadNetworkData, built));

/// A gate (`AckeeGateData`, ABI 1.64), on entities of `gate_set` and a scene's `gate`. A system may
/// write all but what it counts.
struct Gate {
    /// Half the size of its box about the entity's origin; its forward is the entity's, -Z.
    Vec3 half_extents{};
    /// The gates that belong together, and its place among them.
    std::uint32_t group = 0;
    std::uint32_t order = 0;
    /// `ACKEE_GATE_ONE_WAY`.
    std::uint32_t flags = 0;
    /// The collision layers of the bodies it notes; all at 0.
    std::uint32_t layers = 0;
    /// How often it was passed, and the last to pass.
    std::uint32_t passes = 0;
    Entity last{};
};
static_assert(sizeof(Gate) == sizeof(AckeeGateData));
static_assert(offsetof(Gate, passes) == offsetof(AckeeGateData, passes));
static_assert(offsetof(Gate, last) == offsetof(AckeeGateData, last));

/// A driver (`AckeeTrafficDriverData`, ABI 1.63), on entities of `traffic_driver_add`. A system may
/// write where it goes, how it drives and where it is.
struct TrafficDriver {
    /// The lane it is on and metres from its start.
    std::uint32_t lane = 0;
    float distance = 0.0f;
    float speed = 0.0f;
    /// Metres to the right of the lane's middle, while it changes lanes.
    float side = 0.0f;
    /// Where it goes; lane 0 for nowhere in particular.
    std::uint32_t goal_lane = 0;
    float goal_distance = 0.0f;
    /// `ACKEE_TRAFFIC_*`; see the methods. The engine's to write.
    std::uint32_t state = 0;
    std::uint32_t kinds = 0;
    float length = 0.0f;
    /// A share of each lane's speed it drives at.
    float pace = 0.0f;
    float acceleration = 0.0f;
    float braking = 0.0f;
    /// Seconds it keeps behind the one in front, and metres between them when they stand.
    float headway = 0.0f;
    float gap = 0.0f;

    /// It stands where it was sent.
    [[nodiscard]] bool arrived() const { return (state & ACKEE_TRAFFIC_ARRIVED) != 0; }
    /// It waits for its turn, a closed lane or room to go on to.
    [[nodiscard]] bool waiting() const { return (state & ACKEE_TRAFFIC_WAITING) != 0; }
    /// No way leads to where it was sent, or its lane has gone.
    [[nodiscard]] bool lost() const { return (state & ACKEE_TRAFFIC_LOST) != 0; }
    /// The physics moves it, as a vehicle near a camera.
    [[nodiscard]] bool physical() const { return (state & ACKEE_TRAFFIC_PHYSICAL) != 0; }
};
static_assert(sizeof(TrafficDriver) == sizeof(AckeeTrafficDriverData));
static_assert(offsetof(TrafficDriver, state) == offsetof(AckeeTrafficDriverData, state));
static_assert(offsetof(TrafficDriver, gap) == offsetof(AckeeTrafficDriverData, gap));

/// A driver's timetable (`AckeeScheduledRouteData`, ABI 1.63). A system may write both to send it
/// elsewhere.
struct ScheduledRoute {
    std::uint32_t timetable = 0;
    /// The stop it goes to or stands at, from 0.
    std::uint32_t stop = 0;
};
static_assert(sizeof(ScheduledRoute) == sizeof(AckeeScheduledRouteData));
static_assert(offsetof(ScheduledRoute, stop) == offsetof(AckeeScheduledRouteData, stop));

/// A junction (`AckeeRoadJunctionData`, ABI 1.62), on the entity `road_junction_build` answers. The
/// engine's to write.
struct RoadJunction {
    /// Metres from its middle to the furthest of it.
    float reach = 0.0f;
    /// How many roads meet in it.
    std::uint32_t roads = 0;
};
static_assert(sizeof(RoadJunction) == sizeof(AckeeRoadJunctionData));
static_assert(offsetof(RoadJunction, roads) == offsetof(AckeeRoadJunctionData, roads));

/// A tunnel (`AckeeTunnelData`, ABI 1.60), on the entity `terrain_tunnel_create` answers. Write
/// `radius` to build it again at that radius.
struct Tunnel {
    /// Half its width, in metres.
    float radius = 0.0f;
    /// Its height in the middle, in metres.
    float height = 0.0f;
    /// Metres of tube, along its floor.
    float length = 0.0f;
    /// Where it meets open air.
    std::uint32_t openings = 0;
};
static_assert(sizeof(Tunnel) == sizeof(AckeeTunnelData));
static_assert(offsetof(Tunnel, openings) == offsetof(AckeeTunnelData, openings));

/// A body of water (`AckeeWaterBodyData`, ABI 1.61), a scene's or one `water_fill` poured. Write
/// `target` and `rate` to send it to another level, `level` to put it there, `color` and
/// `clarity` to change what it looks like.
struct WaterBody {
    /// Where its surface is now, without waves, as a world height.
    float level = 0.0f;
    /// The level it is on its way to.
    float target = 0.0f;
    /// Metres a second; at once when 0.
    float rate = 0.0f;
    /// Square metres under it, of poured water; the engine's to write.
    float area = 0.0f;
    /// Each channel 0 to 1.
    Vec3 color;
    /// The metres of it through which almost nothing is seen.
    float clarity = 0.0f;
};
static_assert(sizeof(WaterBody) == sizeof(AckeeWaterBodyData));
static_assert(offsetof(WaterBody, clarity) == offsetof(AckeeWaterBodyData, clarity));

/// What an entity with a collider wears while it is in water (`AckeeInWaterData`, ABI 1.61). The
/// engine adds and removes it, so a system can trigger on either; it is not for writing.
struct InWater {
    /// The body of water.
    Entity body;
    /// Metres from the surface down to the lowest of its collider.
    float depth = 0.0f;
    /// How much of its collider's height is under, 0 to 1.
    float submerged = 0.0f;
};
static_assert(sizeof(InWater) == sizeof(AckeeInWaterData));
static_assert(offsetof(InWater, submerged) == offsetof(AckeeInWaterData, submerged));
template <>
struct TermTraits<InWater> {
    static constexpr std::string_view name = "engine.InWater";
    static constexpr bool writable = false;
    static constexpr bool insertable = false;
};

#define ACKEE_DETAIL_ENGINE_TERM(Type, Name)                                                       \
    template <>                                                                                    \
    struct TermTraits<Type> {                                                                      \
        static constexpr std::string_view name = Name;                                             \
        static constexpr bool writable = true;                                                     \
        static constexpr bool insertable = false;                                                  \
    };
ACKEE_DETAIL_ENGINE_TERM(Velocity, "engine.Velocity")
ACKEE_DETAIL_ENGINE_TERM(PointLight, "engine.PointLight")
ACKEE_DETAIL_ENGINE_TERM(SpotLight, "engine.SpotLight")
ACKEE_DETAIL_ENGINE_TERM(DirectionalLight, "engine.DirectionalLight")
ACKEE_DETAIL_ENGINE_TERM(Camera, "engine.Camera")
ACKEE_DETAIL_ENGINE_TERM(Road, "engine.Road")
ACKEE_DETAIL_ENGINE_TERM(RoadJunction, "engine.RoadJunction")
ACKEE_DETAIL_ENGINE_TERM(Gate, "engine.Gate")
ACKEE_DETAIL_ENGINE_TERM(Assembly, "engine.Assembly")
ACKEE_DETAIL_ENGINE_TERM(EngineModel, "engine.EngineModel")
ACKEE_DETAIL_ENGINE_TERM(VehicleSetup, "engine.VehicleSetup")
ACKEE_DETAIL_ENGINE_TERM(Drivetrain, "engine.Drivetrain")
ACKEE_DETAIL_ENGINE_TERM(VehicleAids, "engine.VehicleAids")
ACKEE_DETAIL_ENGINE_TERM(VehicleDamage, "engine.VehicleDamage")
ACKEE_DETAIL_ENGINE_TERM(DrivingLine, "engine.DrivingLine")
ACKEE_DETAIL_ENGINE_TERM(DriverAgent, "engine.DriverAgent")
ACKEE_DETAIL_ENGINE_TERM(DeformableMesh, "engine.DeformableMesh")
ACKEE_DETAIL_ENGINE_TERM(RoadNetwork, "engine.RoadNetwork")
ACKEE_DETAIL_ENGINE_TERM(TrafficDriver, "engine.TrafficDriver")
ACKEE_DETAIL_ENGINE_TERM(ScheduledRoute, "engine.ScheduledRoute")
ACKEE_DETAIL_ENGINE_TERM(Tunnel, "engine.Tunnel")
ACKEE_DETAIL_ENGINE_TERM(WaterBody, "engine.WaterBody")
#undef ACKEE_DETAIL_ENGINE_TERM

namespace detail {
/// Whether a command may add a `T`: every writable term but the engine's that say otherwise.
template <class T>
consteval bool insertable_term() {
    if constexpr (requires { TermTraits<T>::insertable; }) {
        return TermTraits<T>::insertable;
    } else {
        return true;
    }
}
} // namespace detail

/// A type a query term can name: a data component (`ACKEE_DATA`) or one of the engine's.
template <class T>
concept Term = requires {
    { TermTraits<T>::name } -> std::convertible_to<std::string_view>;
    { TermTraits<T>::writable } -> std::convertible_to<bool>;
} && std::is_trivially_copyable_v<T>;

/// A module resource (`ACKEE_RESOURCE`).
template <class R>
concept Resource = requires {
    { ResourceTraits<R>::name } -> std::convertible_to<std::string_view>;
} && std::is_trivially_copyable_v<R>;

// ----- Query terms -----------------------------------------------------------------------------

/// The column of `T`, read: yields `const T&`.
template <Term T>
struct Read {
    using type = T;
};
/// The column of `T`, written: yields `T&`, and every row is stamped changed.
template <Term T>
    requires(TermTraits<T>::writable)
struct Write {
    using type = T;
};
/// The column of `T`, written only where the system says so: yields a `Mut<T>`, whose row is
/// stamped changed the first time it is written through, so `Changed<T>` sees only the rows a
/// system actually changed.
template <Term T>
    requires(TermTraits<T>::writable)
struct Marked {
    using type = T;
};

/// One row of a `Marked<T>` term: reads freely, stamps its row changed on the first `write()`.
template <class T>
class Mut {
public:
    Mut(T* value, void* host, std::uint32_t query, std::uint32_t column, std::uint32_t row) noexcept
        : value_(value), host_(host), query_(query), column_(column), row_(row) {}

    [[nodiscard]] const T& get() const noexcept { return *value_; }
    const T& operator*() const noexcept { return *value_; }
    const T* operator->() const noexcept { return value_; }

    /// The value to write, with its row stamped changed.
    [[nodiscard]] T& write() noexcept {
        if (!marked_) {
            marked_ = true;
            if (const AckeeApi* api = detail::api_storage(); api != nullptr) {
                api->system_mark_changed(host_, query_, column_, row_, 1);
            }
        }
        return *value_;
    }

private:
    T* value_;
    void* host_;
    std::uint32_t query_;
    std::uint32_t column_;
    std::uint32_t row_;
    bool marked_ = false;
};

/// Only entities that have `T`.
template <Term T>
struct With {};
/// Only entities that do not have `T`.
template <Term T>
struct Without {};
/// Only rows whose `T` was added since the system last ran.
template <Term T>
struct Added {};
/// Only rows whose `T` was added or changed since the system last ran.
template <Term T>
struct Changed {};

namespace detail {

template <class T>
struct term_info;
template <class T>
struct term_info<Read<T>> {
    static constexpr bool fetches = true;
    static constexpr bool writes = false;
    static constexpr std::uint32_t access = ACKEE_TERM_READ;
    using component = T;
    using item = const T&;
};
template <class T>
struct term_info<Write<T>> {
    static constexpr bool fetches = true;
    static constexpr bool writes = true;
    static constexpr std::uint32_t access = ACKEE_TERM_WRITE;
    using component = T;
    using item = T&;
};
template <class T>
struct term_info<Marked<T>> {
    static constexpr bool fetches = true;
    static constexpr bool writes = true;
    static constexpr bool marked = true;
    static constexpr std::uint32_t access = ACKEE_TERM_WRITE_MARKED;
    using component = T;
    using item = Mut<T>;
};
template <>
struct term_info<Entity> {
    static constexpr bool fetches = false;
    static constexpr bool writes = false;
    static constexpr bool is_entity = true;
};
#define ACKEE_DETAIL_FILTER_TERM(Filter, Access)                \
    template <class T>                                          \
    struct term_info<Filter<T>> {                               \
        static constexpr bool fetches = false;                  \
        static constexpr bool writes = false;                   \
        static constexpr std::uint32_t access = Access;         \
        using component = T;                                    \
    };
ACKEE_DETAIL_FILTER_TERM(With, ACKEE_TERM_WITH)
ACKEE_DETAIL_FILTER_TERM(Without, ACKEE_TERM_WITHOUT)
ACKEE_DETAIL_FILTER_TERM(Added, ACKEE_TERM_ADDED)
ACKEE_DETAIL_FILTER_TERM(Changed, ACKEE_TERM_CHANGED)
#undef ACKEE_DETAIL_FILTER_TERM

template <class T>
constexpr bool is_entity_term = std::is_same_v<T, Entity>;

template <class T>
constexpr bool is_marked = false;
template <class T>
constexpr bool is_marked<Marked<T>> = true;

/// Whether the term yields something in a row's tuple.
template <class T>
constexpr bool yields = is_entity_term<T> || term_info<T>::fetches;

/// The term's item, as a one-element tuple, or an empty one for a filter.
template <class T, class = void>
struct item_tuple_of {
    using type = std::tuple<>;
};
template <class T>
struct item_tuple_of<T, std::enable_if_t<term_info<T>::fetches>> {
    using type = std::tuple<typename term_info<T>::item>;
};
template <>
struct item_tuple_of<Entity, void> {
    using type = std::tuple<Entity>;
};
template <class T>
using item_tuple = typename item_tuple_of<T>::type;

/// How many terms before `I` fetch a column.
template <std::size_t I, class... Terms>
constexpr std::size_t column_of() {
    constexpr bool fetches[] = {false, (!is_entity_term<Terms> && term_info<Terms>::fetches)...};
    std::size_t n = 0;
    for (std::size_t i = 0; i < I; ++i) {
        n += fetches[i + 1] ? 1 : 0;
    }
    return n;
}

/// The component a term names, for the aliasing check (`void` for `Entity`).
template <class T>
struct component_of {
    using type = typename term_info<T>::component;
};
template <>
struct component_of<Entity> {
    using type = void;
};

/// How many of `Terms` reach `C` with a column, and how many write it.
template <class C, class... Terms>
constexpr std::size_t fetches_of = (std::size_t{0} + ... +
                                    ((!is_entity_term<Terms> && term_info<Terms>::fetches &&
                                      std::is_same_v<typename component_of<Terms>::type, C>)
                                         ? 1
                                         : 0));
template <class C, class... Terms>
constexpr std::size_t writes_of =
    (std::size_t{0} + ... +
     ((!is_entity_term<Terms> && term_info<Terms>::writes && std::is_same_v<typename component_of<Terms>::type, C>)
          ? 1
          : 0));

/// No component is written by one term and reached by another.
template <class... Terms>
constexpr bool no_aliasing() {
    return ((is_entity_term<Terms> || !term_info<Terms>::writes ||
             fetches_of<typename component_of<Terms>::type, Terms...> == 1) &&
            ...);
}

} // namespace detail

/// A run of rows, as the engine handed it over.
struct Run {
    AckeeChunk raw{};
    void* host = nullptr;
    std::uint32_t query = 0;

    [[nodiscard]] std::size_t size() const noexcept { return raw.count; }
    [[nodiscard]] std::span<const Entity> entities() const noexcept {
        static_assert(sizeof(Entity) == sizeof(AckeeEntity));
        return {reinterpret_cast<const Entity*>(raw.entities), raw.count};
    }
    /// Where the run's first row sits in the whole walk: the same at any thread count.
    [[nodiscard]] std::uint64_t offset() const noexcept { return raw.offset; }
    template <class T>
    [[nodiscard]] T* column(std::size_t index) const noexcept {
        return static_cast<T*>(raw.columns[index]);
    }
};

class SystemCtx;

/// A system's query: entities with the fetched terms' components that pass the filters.
/// Iterate it with a range-for and structured bindings:
///
///     for (auto [entity, velocity] : query) { ... }
template <class... Terms>
class Query {
    static_assert(detail::no_aliasing<Terms...>(),
                  "a query may not write a component that another of its terms reaches");

public:
    using Row = decltype(std::tuple_cat(std::declval<detail::item_tuple<Terms>>()...));

    Query(void* host, std::uint32_t index) noexcept : host_(host), index_(index) {}

    class iterator {
    public:
        using value_type = Row;
        using difference_type = std::ptrdiff_t;

        iterator() = default;
        iterator(void* host, std::uint32_t index) noexcept : host_(host), index_(index) { advance(); }

        Row operator*() const { return row(std::index_sequence_for<Terms...>{}); }
        iterator& operator++() {
            ++row_;
            if (row_ >= run_.size()) {
                advance();
            }
            return *this;
        }
        void operator++(int) { ++*this; }
        friend bool operator==(const iterator& a, std::default_sentinel_t) noexcept { return a.done_; }

    private:
        void advance() {
            row_ = 0;
            const AckeeApi* api = detail::api_storage();
            if (api == nullptr || api->abi_minor < ACKEE_DATA_SYSTEMS_MINOR) {
                done_ = true;
                return;
            }
            AckeeChunk chunk{};
            done_ = !api->system_query_next(host_, index_, &chunk) || chunk.count == 0;
            run_ = Run{chunk, host_, index_};
        }

        template <std::size_t... I>
        Row row(std::index_sequence<I...>) const {
            return std::tuple_cat(item<I, Terms>()...);
        }

        template <std::size_t I, class T>
        auto item() const {
            if constexpr (detail::is_entity_term<T>) {
                return std::tuple<Entity>{run_.entities()[row_]};
            } else if constexpr (detail::is_marked<T>) {
                using C = typename detail::term_info<T>::component;
                constexpr std::size_t column = detail::column_of<I, Terms...>();
                return std::tuple<Mut<C>>{Mut<C>{run_.template column<C>(column) + row_, host_, index_,
                                                 static_cast<std::uint32_t>(column),
                                                 static_cast<std::uint32_t>(row_)}};
            } else if constexpr (detail::term_info<T>::fetches) {
                using C = typename detail::term_info<T>::component;
                constexpr std::size_t column = detail::column_of<I, Terms...>();
                return std::tuple<typename detail::term_info<T>::item>{run_.template column<C>(column)[row_]};
            } else {
                return std::tuple<>{};
            }
        }

        void* host_ = nullptr;
        std::uint32_t index_ = 0;
        Run run_{};
        std::size_t row_ = 0;
        bool done_ = true;
    };

    [[nodiscard]] iterator begin() { return iterator{host_, index_}; }
    [[nodiscard]] std::default_sentinel_t end() const noexcept { return {}; }

    /// Each run of rows in turn, for walking a run's columns as arrays.
    template <class F>
    void for_each_run(F&& f) {
        const AckeeApi* api = detail::api_storage();
        if (api == nullptr || api->abi_minor < ACKEE_DATA_SYSTEMS_MINOR) {
            return;
        }
        AckeeChunk chunk{};
        while (api->system_query_next(host_, index_, &chunk)) {
            f(Run{chunk, host_, index_});
        }
    }

    /// The terms as the engine reads them.
    static void terms(std::vector<std::pair<std::string_view, std::uint32_t>>& out) {
        (push_term<Terms>(out), ...);
    }

private:
    template <class T>
    static void push_term(std::vector<std::pair<std::string_view, std::uint32_t>>& out) {
        if constexpr (!detail::is_entity_term<T>) {
            out.emplace_back(TermTraits<typename detail::term_info<T>::component>::name, detail::term_info<T>::access);
        }
    }

    void* host_;
    std::uint32_t index_;
};

/// Read access to a module resource from a system; a resource with no value reads as its
/// defaults.
template <Resource R>
class Res {
public:
    Res(void* host, std::uint32_t index) noexcept {
        if (const AckeeApi* api = detail::api_storage(); api != nullptr && api->abi_minor >= ACKEE_DATA_SYSTEMS_MINOR) {
            value_ = static_cast<const R*>(api->system_resource(host, index));
        }
    }
    [[nodiscard]] const R& operator*() const noexcept { return value_ != nullptr ? *value_ : fallback_; }
    [[nodiscard]] const R* operator->() const noexcept { return &**this; }

private:
    const R* value_ = nullptr;
    R fallback_{};
};

/// Write access to a module resource from a system.
template <Resource R>
class ResMut {
public:
    ResMut(void* host, std::uint32_t index) noexcept {
        if (const AckeeApi* api = detail::api_storage(); api != nullptr && api->abi_minor >= ACKEE_DATA_SYSTEMS_MINOR) {
            value_ = static_cast<R*>(api->system_resource(host, index));
        }
    }
    [[nodiscard]] R& operator*() noexcept { return value_ != nullptr ? *value_ : fallback_; }
    [[nodiscard]] R* operator->() noexcept { return &**this; }

private:
    R* value_ = nullptr;
    R fallback_{};
};

/// A value a command can carry: a data component or `TransformData`.
template <class T>
concept Spawnable = Term<T> && TermTraits<T>::writable && detail::insertable_term<T>();

/// Structural changes queued by a system (or a component's callback), applied once its layer
/// has finished, in the stage's serial order: spawned ids never depend on thread count.
class Commands {
public:
    explicit Commands(void* host) noexcept : host_(host) {}

    /// Queues spawning an entity with `values`. The entity returned is a placeholder until the
    /// queue is applied: this queue's later commands, and entity fields of the values it
    /// queues, may name it.
    template <Spawnable... T>
    Entity spawn(const T&... values) {
        const AckeeApi* api = this->api();
        if (api == nullptr) {
            return Entity{};
        }
        const std::uint32_t handles[] = {handle(TermTraits<T>::name)..., 0};
        const void* pointers[] = {static_cast<const void*>(&values)..., nullptr};
        return Entity{api->command_spawn(host_, handles, pointers, static_cast<std::uint32_t>(sizeof...(T)))};
    }

    template <Spawnable T>
    bool insert(Entity entity, const T& value) {
        const AckeeApi* api = this->api();
        return api != nullptr && api->command_insert(host_, entity.raw(), handle(TermTraits<T>::name), &value);
    }

    template <Term T>
    bool remove(Entity entity) {
        const AckeeApi* api = this->api();
        return api != nullptr && api->command_remove(host_, entity.raw(), handle(TermTraits<T>::name));
    }

    bool despawn(Entity entity) {
        const AckeeApi* api = this->api();
        return api != nullptr && api->command_despawn(host_, entity.raw());
    }

    /// Queues raising the event `event` with `data` (plain data, copied) on `entity`, which may be
    /// one this queue spawned, or on the whole world for the null entity (ABI 1.58).
    template <class T>
    bool send_event(Entity entity, std::string_view event, const T& data) {
        static_assert(std::is_trivially_copyable_v<T>, "an event carries plain data");
        return send(entity, event, reinterpret_cast<const std::uint8_t*>(&data), sizeof(T));
    }
    bool send_event(Entity entity, std::string_view event) { return send(entity, event, nullptr, 0); }

private:
    bool send(Entity entity, std::string_view event, const std::uint8_t* data, std::size_t size) {
        const AckeeApi* api = this->api();
        return api != nullptr && api->abi_minor >= ACKEE_TRIGGERS_MINOR &&
               api->event_send(host_, entity.raw(), event.data(), event.size(), data,
                               static_cast<std::uint32_t>(size));
    }

    [[nodiscard]] static const AckeeApi* api() noexcept {
        const AckeeApi* api = detail::api_storage();
        return api != nullptr && api->abi_minor >= ACKEE_DATA_SYSTEMS_MINOR ? api : nullptr;
    }

    std::uint32_t handle(std::string_view name) {
        for (const auto& [known, h] : handles_) {
            if (known == name) {
                return h;
            }
        }
        const std::uint32_t h = api()->data_handle(host_, AckeeStr{name.data(), name.size()});
        if (h != 0) {
            handles_.emplace_back(name, h);
        }
        return h;
    }

    void* host_;
    std::vector<std::pair<std::string_view, std::uint32_t>> handles_;
};

/// What a system's run is handed.
class SystemCtx {
public:
    explicit SystemCtx(const AckeeSystemContext& raw) noexcept : raw_(raw) {}

    /// The frame's time in seconds, or the fixed step's in a fixed-update system.
    [[nodiscard]] float delta_seconds() const noexcept { return raw_.delta_seconds; }
    /// A parallel system's piece of its first query, and how many pieces there are.
    [[nodiscard]] std::pair<std::uint32_t, std::uint32_t> piece() const noexcept {
        return {raw_.piece, raw_.piece_count};
    }
    /// Writes to the engine log.
    void log(LogLevel level, std::string_view message) const {
        raw_.api->log(raw_.host, static_cast<std::uint32_t>(level), message.data(), message.size());
    }
    /// Draws a line this frame (a main-thread system; any other's is refused), in linear RGBA.
    void debug_line(Vec3 from, Vec3 to, Color color = Color::white(), bool on_top = false) const {
        if (raw_.api->abi_minor < ACKEE_DEBUG_LINE_MINOR) {
            return;
        }
        const AckeeVec3 raw_from{from.x, from.y, from.z};
        const AckeeVec3 raw_to{to.x, to.y, to.z};
        const AckeeColor raw_color = color.to_abi();
        raw_.api->debug_line(raw_.host, &raw_from, &raw_to, &raw_color, on_top);
    }
    [[nodiscard]] void* host() const noexcept { return raw_.host; }

private:
    AckeeSystemContext raw_;
};

// ----- Events ---------------------------------------------------------------------------------

/// What a `physics.` event carries (ABI 1.58): the other entity of the two it was raised on; null
/// for a broken joint to the world.
struct PhysicsEvent {
    Entity other;
};
/// What `physics.ContactForce` carries: the sum of the contact forces' magnitudes in newtons, and
/// the force that pushes this entity.
struct ContactForceEvent {
    Entity other;
    float magnitude = 0.0F;
    Vec3 force;
};
/// What a `net.` event carries: the client, and for `net.ClientRejoined` the id it had before.
struct NetEvent {
    std::uint32_t client = 0;
    std::uint32_t previous = 0;
};
static_assert(sizeof(PhysicsEvent) == sizeof(AckeePhysicsEventData));
static_assert(sizeof(ContactForceEvent) == sizeof(AckeeContactForceEventData));
/// What `water.Enter` and `water.Exit` carry (ABI 1.61): the body of water.
struct WaterEvent {
    Entity body;
};
static_assert(sizeof(WaterEvent) == sizeof(AckeeWaterEventData));
static_assert(sizeof(NetEvent) == sizeof(AckeeNetEventData));
/// What `gate.Pass` carries, raised on the gate (ABI 1.64).
struct GatePass {
    /// What passed it.
    Entity entity;
    /// When, in seconds of fixed steps since the game began, to a part of a step.
    double seconds = 0.0;
    std::uint32_t group = 0;
    std::uint32_t order = 0;
    /// `ACKEE_GATE_*`; see the methods.
    std::uint32_t flags = 0;
    /// The rounds it has made, this one included.
    std::uint32_t rounds = 0;

    /// It was passed against its forward.
    [[nodiscard]] bool backwards() const { return (flags & ACKEE_GATE_BACKWARDS) != 0; }
    /// It was the gate that came next.
    [[nodiscard]] bool in_order() const { return (flags & ACKEE_GATE_IN_ORDER) != 0; }
    /// It ended a round.
    [[nodiscard]] bool round() const { return (flags & ACKEE_GATE_ROUND) != 0; }
};
static_assert(sizeof(GatePass) == sizeof(AckeeGatePass));
static_assert(offsetof(GatePass, flags) == offsetof(AckeeGatePass, flags));

/// What `vehicle.Damaged` carries, raised on the vehicle (ABI 1.66).
struct VehicleDamaged {
    /// Where it was hit, in the world.
    Vec3 point{};
    /// How much that changed its speed by, metres a second, and how bad it was, 0 to 1.
    float change = 0.0f;
    float harm = 0.0f;
};
static_assert(sizeof(VehicleDamaged) == sizeof(AckeeVehicleDamaged));
static_assert(offsetof(VehicleDamaged, harm) == offsetof(AckeeVehicleDamaged, harm));

/// What `deform.Dent` carries, raised on what was dented (ABI 1.66).
struct DeformDent {
    /// Where, in the world.
    Vec3 point{};
    /// How much it changed the speed by, metres a second, and how deep the dent is, metres.
    float change = 0.0f;
    float depth = 0.0f;
    /// What it hit.
    Entity other{};
};
static_assert(sizeof(DeformDent) == sizeof(AckeeDeformDent));
static_assert(offsetof(DeformDent, other) == offsetof(AckeeDeformDent, other));

/// What `deform.PartOff` carries, raised on the entity the part was on (ABI 1.66).
struct DeformPartOff {
    Entity part{};
    /// 1 where it broke, 0 where it came off.
    std::uint32_t broken = 0;
};
static_assert(sizeof(DeformPartOff) == sizeof(AckeeDeformPartOff));
static_assert(offsetof(DeformPartOff, broken) == offsetof(AckeeDeformPartOff, broken));

/// What `parts.Failed` carries, raised on the assembly (ABI 1.67).
struct PartFailed {
    /// Which of its places the part is at, as `assembly_place_name` counts them.
    std::uint32_t place = 0;
};
static_assert(sizeof(PartFailed) == sizeof(AckeePartFailed));
static_assert(offsetof(PartFailed, place) == offsetof(AckeePartFailed, place));

/// One thing that fired a system.
class SystemEvent {
public:
    explicit SystemEvent(const AckeeSystemEvent& raw) noexcept : raw_(raw) {}
    /// The entity it happened to, which may be gone by now; null for an event of the whole world.
    [[nodiscard]] Entity entity() const noexcept { return Entity{raw_.entity}; }
    /// What it was sent with, as the type the sender used; empty if it carries nothing, or a value
    /// of another size.
    template <class T>
    [[nodiscard]] std::optional<T> data() const {
        static_assert(std::is_trivially_copyable_v<T>, "an event carries plain data");
        if (raw_.data == nullptr || raw_.data_size != sizeof(T)) {
            return std::nullopt;
        }
        T value{};
        std::memcpy(&value, raw_.data, sizeof(T));
        return value;
    }

private:
    AckeeSystemEvent raw_;
};

/// What fired the running system, oldest first: a parameter of a system with a trigger
/// (`ackee::on_event`, `on_added`, `on_changed`, `on_removed`).
class Events {
public:
    explicit Events(void* host) : host_(host) {
        const AckeeApi* api = detail::api_storage();
        if (api != nullptr && api->abi_minor >= ACKEE_TRIGGERS_MINOR) {
            count_ = api->system_event_count(host);
        }
    }

    class iterator {
    public:
        using value_type = SystemEvent;
        using difference_type = std::ptrdiff_t;
        iterator() = default;
        iterator(void* host, std::uint32_t index) noexcept : host_(host), index_(index) {}
        SystemEvent operator*() const {
            AckeeSystemEvent raw{};
            detail::api_storage()->system_event(host_, index_, &raw);
            return SystemEvent{raw};
        }
        iterator& operator++() {
            ++index_;
            return *this;
        }
        void operator++(int) { ++index_; }
        bool operator==(const iterator& other) const noexcept { return index_ == other.index_; }

    private:
        void* host_ = nullptr;
        std::uint32_t index_ = 0;
    };

    [[nodiscard]] iterator begin() const noexcept { return {host_, 0}; }
    [[nodiscard]] iterator end() const noexcept { return {host_, count_}; }
    [[nodiscard]] std::size_t size() const noexcept { return count_; }
    [[nodiscard]] bool empty() const noexcept { return count_ == 0; }

private:
    void* host_;
    std::uint32_t count_ = 0;
};

/// What a function made by `ACKEE_RULE_FUNCTION` runs in (ABI 1.59): a component's engine access,
/// with `entity()` the entity the rule is for (null for a rule that is for none).
class RuleFunction : public Component {
protected:
    /// What fired the rule: its one event, or nothing for a rule without a trigger.
    [[nodiscard]] Events events() const { return Events{detail::ComponentAccess::host(*this)}; }
    /// The rule's time step in seconds: the fixed step in the fixed update, and otherwise the
    /// frame's time.
    [[nodiscard]] float delta_seconds() const {
        const AckeeApi* api = detail::api_storage();
        return api->abi_minor >= ACKEE_RULE_FUNCTIONS_MINOR ? api->system_delta(detail::ComponentAccess::host(*this))
                                                            : 0.0F;
    }
};

// ----- Declarations ---------------------------------------------------------------------------

/// `ACKEE_SYSTEM` options.
struct SystemStage {
    std::uint32_t stage;
};
inline constexpr SystemStage pre_update{ACKEE_STAGE_PRE_UPDATE};
inline constexpr SystemStage fixed_update{ACKEE_STAGE_FIXED_UPDATE};
inline constexpr SystemStage update{ACKEE_STAGE_UPDATE};
inline constexpr SystemStage post_update{ACKEE_STAGE_POST_UPDATE};

struct SystemFlag {
    std::uint32_t flag;
};
/// The first query's rows are split into pieces run at once on the engine's workers.
inline constexpr SystemFlag parallel_system{ACKEE_SYSTEM_PARALLEL};
/// The system runs alone on the main thread with the whole engine API.
inline constexpr SystemFlag main_thread{ACKEE_SYSTEM_MAIN_THREAD};
/// A fixed-update system that runs again in a client's re-simulation.
inline constexpr SystemFlag predicted{ACKEE_SYSTEM_PREDICTED};

struct SystemOrder {
    bool before;
    const char* label;
};
[[nodiscard]] constexpr SystemOrder before(const char* label) noexcept { return {true, label}; }
[[nodiscard]] constexpr SystemOrder after(const char* label) noexcept { return {false, label}; }

/// One of the engine's systems (a rule: `"physics"`, `"water"`, ...) the system runs in place of,
/// in the same stage (ABI 1.56).
struct SystemReplaces {
    const char* label;
};
[[nodiscard]] constexpr SystemReplaces replaces(const char* label) noexcept { return {label}; }

/// What makes a system run, in place of every time its stage does (ABI 1.58).
struct SystemTrigger {
    std::uint32_t kind;
    std::string_view subject;
};
/// It runs when the event `name` was raised since it last ran.
[[nodiscard]] constexpr SystemTrigger on_event(std::string_view name) noexcept {
    return {ACKEE_TRIGGER_ON_EVENT, name};
}
/// It runs when the component was added to some entity since it last ran.
template <Term T>
[[nodiscard]] constexpr SystemTrigger on_added() noexcept {
    return {ACKEE_TRIGGER_ON_ADDED, TermTraits<T>::name};
}
/// It runs when the component changed on, or was added to, some entity since it last ran.
template <Term T>
[[nodiscard]] constexpr SystemTrigger on_changed() noexcept {
    return {ACKEE_TRIGGER_ON_CHANGED, TermTraits<T>::name};
}
/// It runs when the component left some entity, or one with it was despawned, since it last ran.
template <Term T>
[[nodiscard]] constexpr SystemTrigger on_removed() noexcept {
    return {ACKEE_TRIGGER_ON_REMOVED, TermTraits<T>::name};
}
/// `on_added` and `on_removed` for a component by name, which may be a behaviour's.
[[nodiscard]] constexpr SystemTrigger on_added(std::string_view component) noexcept {
    return {ACKEE_TRIGGER_ON_ADDED, component};
}
[[nodiscard]] constexpr SystemTrigger on_removed(std::string_view component) noexcept {
    return {ACKEE_TRIGGER_ON_REMOVED, component};
}

namespace detail {

/// The name a type is addressed by: its last `::` segment.
[[nodiscard]] constexpr std::string_view unqualified(std::string_view name) noexcept {
    const std::size_t at = name.rfind("::");
    return at == std::string_view::npos ? name : name.substr(at + 2);
}

struct SystemOptions {
    std::uint32_t stage = ACKEE_STAGE_UPDATE;
    std::uint32_t flags = 0;
    std::vector<std::string> before;
    std::vector<std::string> after;
    std::string replaces;
    SystemTrigger trigger{ACKEE_TRIGGER_EVERY_RUN, {}};
};

inline void apply_system_option(SystemOptions& o, SystemStage s) { o.stage = s.stage; }
inline void apply_system_option(SystemOptions& o, SystemReplaces r) { o.replaces = r.label; }
inline void apply_system_option(SystemOptions& o, SystemTrigger t) { o.trigger = t; }
inline void apply_system_option(SystemOptions& o, SystemFlag f) { o.flags |= f.flag; }
inline void apply_system_option(SystemOptions& o, SystemOrder order) {
    (order.before ? o.before : o.after).emplace_back(order.label);
}

template <class... Options>
SystemOptions system_options(Options... options) {
    SystemOptions o;
    (apply_system_option(o, options), ...);
    return o;
}

/// What a system parameter is.
template <class A>
struct system_param {
    static constexpr bool known = false;
};
template <>
struct system_param<SystemCtx&> {
    static constexpr bool known = true;
    static constexpr int kind = 0;
};
template <>
struct system_param<const SystemCtx&> {
    static constexpr bool known = true;
    static constexpr int kind = 0;
};
template <class... Terms>
struct system_param<Query<Terms...>> {
    static constexpr bool known = true;
    static constexpr int kind = 1;
    using query = Query<Terms...>;
};
template <Resource R>
struct system_param<Res<R>> {
    static constexpr bool known = true;
    static constexpr int kind = 2;
    using resource = R;
    static constexpr bool write = false;
};
template <Resource R>
struct system_param<ResMut<R>> {
    static constexpr bool known = true;
    static constexpr int kind = 2;
    using resource = R;
    static constexpr bool write = true;
};
template <>
struct system_param<Commands&> {
    static constexpr bool known = true;
    static constexpr int kind = 3;
};

template <>
struct system_param<Events> {
    static constexpr bool known = true;
    static constexpr int kind = 4;
};

template <std::size_t I, class... Args>
constexpr std::uint32_t count_kind_before(int kind) {
    constexpr int kinds[] = {-1, system_param<Args>::kind...};
    std::uint32_t n = 0;
    for (std::size_t i = 0; i < I; ++i) {
        n += kinds[i + 1] == kind ? 1 : 0;
    }
    return n;
}

/// Every fetched term of every query a system takes, for the aliasing check across queries.
template <class... Qs>
struct all_terms;
template <>
struct all_terms<> {
    template <class... Seen>
    static constexpr bool ok = no_aliasing<Seen...>();
};
template <class... Terms, class... Rest>
struct all_terms<Query<Terms...>, Rest...> {
    template <class... Seen>
    static constexpr bool ok = all_terms<Rest...>::template ok<Seen..., Terms...>;
};

template <class List, class... Args>
struct collect_queries;
template <class... Kept>
struct collect_queries<std::tuple<Kept...>> {
    static constexpr bool ok = all_terms<Kept...>::template ok<>;
};
template <class... Kept, class A, class... Rest>
struct collect_queries<std::tuple<Kept...>, A, Rest...> {
    static constexpr bool ok =
        std::conditional_t<system_param<A>::kind == 1,
                           collect_queries<std::tuple<Kept..., typename system_param<std::conditional_t<system_param<A>::kind == 1, A, Query<>>>::query>, Rest...>,
                           collect_queries<std::tuple<Kept...>, Rest...>>::ok;
};

template <auto F>
struct SystemRegistrar;

template <class... Args, void (*F)(Args...)>
struct SystemRegistrar<F> {
    static_assert((system_param<Args>::known && ...),
                  "a system's parameters are ackee::SystemCtx&, ackee::Query<...>, ackee::Res<R>, "
                  "ackee::ResMut<R>, ackee::Commands& and, for a system with a trigger, ackee::Events");
    static_assert(collect_queries<std::tuple<>, Args...>::ok,
                  "a system's queries may not write a component that another of its terms reaches");

    SystemRegistrar(const char* name, SystemOptions options) {
        SystemEntry entry;
        entry.name = std::string(unqualified(name));
        entry.stage = options.stage;
        entry.flags = options.flags;
        entry.before = std::move(options.before);
        entry.after = std::move(options.after);
        entry.replaces = std::move(options.replaces);
        entry.trigger = options.trigger.kind;
        entry.trigger_subject = std::string(options.trigger.subject);
        (declare<Args>(entry), ...);
        entry.run = &run;
        system_registry().push_back(std::move(entry));
    }

private:
    template <class A>
    static void declare(SystemEntry& entry) {
        using P = system_param<A>;
        if constexpr (P::kind == 1) {
            std::vector<std::pair<std::string_view, std::uint32_t>> terms;
            P::query::terms(terms);
            auto& out = entry.queries.emplace_back();
            for (const auto& [n, a] : terms) {
                out.emplace_back(std::string(n), a);
            }
        } else if constexpr (P::kind == 2) {
            entry.resources.emplace_back(std::string(ResourceTraits<typename P::resource>::name), P::write);
        } else if constexpr (P::kind == 3) {
            entry.flags |= ACKEE_SYSTEM_COMMANDS;
        }
    }

    template <std::size_t I, class A>
    static decltype(auto) argument(SystemCtx& ctx, Commands& commands) {
        using P = system_param<A>;
        if constexpr (P::kind == 0) {
            return (ctx);
        } else if constexpr (P::kind == 1) {
            return typename P::query{ctx.host(), count_kind_before<I, Args...>(1)};
        } else if constexpr (P::kind == 2) {
            return std::remove_cvref_t<A>{ctx.host(), count_kind_before<I, Args...>(2)};
        } else if constexpr (P::kind == 4) {
            return Events{ctx.host()};
        } else {
            return (commands);
        }
    }

    template <std::size_t... I>
    static void call(SystemCtx& ctx, Commands& commands, std::index_sequence<I...>) {
        F(argument<I, Args>(ctx, commands)...);
    }

    static AckeeStatus run(const AckeeSystemContext* raw) noexcept {
        if (raw == nullptr) {
            return ACKEE_ERROR;
        }
        try {
            SystemCtx ctx{*raw};
            Commands commands{raw->host};
            call(ctx, commands, std::index_sequence_for<Args...>{});
            return ACKEE_OK;
        } catch (...) {
            report_current_exception("system", "run");
            return ACKEE_ERROR;
        }
    }
};

template <class T>
void collect_data_fields(std::vector<AckeeFieldInfo>& fields, std::vector<AckeeFieldExt>& exts, TypeRegistry& types,
                         void (*each)(FieldCollector&, const T&)) {
    alignas(T) unsigned char buffer[sizeof(T)];
    const T* prototype = ::new (buffer) T{};
    FieldCollector collector{&fields, &exts, &types, reinterpret_cast<std::uintptr_t>(buffer), sizeof(T)};
    each(collector, *prototype);
}

template <class T>
std::vector<unsigned char> default_bytes() {
    const T value{};
    std::vector<unsigned char> bytes(sizeof(T));
    std::memcpy(bytes.data(), &value, sizeof(T));
    return bytes;
}

/// Options set on one data field with `ACKEE_DATA_FIELD`.
template <class T>
std::vector<std::pair<std::string_view, FieldMeta>>& data_field_options() {
    static std::vector<std::pair<std::string_view, FieldMeta>> options;
    return options;
}

template <class T>
FieldMeta field_options_of(std::string_view field) {
    for (const auto& [name, meta] : data_field_options<T>()) {
        if (name == field) {
            return meta;
        }
    }
    return FieldMeta{};
}

template <class T>
struct DataRegistrar {
    static_assert(std::is_trivially_copyable_v<T>,
                  "a data component is moved by copying its bytes: it must be trivially copyable "
                  "(no std::string, std::vector or ackee::Property members)");
    static_assert(std::is_standard_layout_v<T>, "a data component must be standard-layout");
    static_assert(std::is_default_constructible_v<T>, "a data component needs a default value");

    DataRegistrar(std::string_view name, void (*each)(FieldCollector&, const T&), bool resource,
                  std::uint32_t flags) {
        DataEntry entry;
        entry.name = std::string(unqualified(name));
        entry.size = sizeof(T);
        entry.align = alignof(T);
        entry.collect = [](std::vector<AckeeFieldInfo>& fields, std::vector<AckeeFieldExt>& exts, TypeRegistry& types) {
            collect_data_fields<T>(fields, exts, types, registered_each());
        };
        entry.defaults = &default_bytes<T>;
        entry.flags = flags;
        registered_each() = each;
        (resource ? resource_registry() : data_registry()).push_back(std::move(entry));
    }

    static void (*&registered_each())(FieldCollector&, const T&) {
        static void (*each)(FieldCollector&, const T&) = nullptr;
        return each;
    }
};

template <class T>
struct DataFieldRegistrar {
    DataFieldRegistrar(std::string_view field, FieldMeta meta) { data_field_options<T>().emplace_back(field, meta); }
};

} // namespace detail
} // namespace ackee

// The declaration macros (`ACKEE_DATA`, `ACKEE_RESOURCE`, `ACKEE_DATA_FIELD`, `ACKEE_SYSTEM`) are in
// <ackee/macros.hpp>, which modules include after `import ackee;`.
#include "macros.hpp"
