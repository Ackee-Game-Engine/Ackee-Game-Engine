// Ackee C++ SDK — components, properties, engine access and module registration.
//
// Include <ackee/ackee.hpp> (headers) or `import ackee;` plus <ackee/macros.hpp> (modules).
#pragma once

#include "config.hpp"
#include "ease.hpp"
#include "math.hpp"
#include "reflect.hpp"
#include "types.hpp"
#include "version.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <concepts>
#include <cstddef>
#include <cstdint>
#include <exception>
#include <format>
#include <initializer_list>
#include <limits>
#include <new>
#include <optional>
#include <span>
#include <stdexcept>
#include <string>
#include <string_view>
#include <tuple>
#include <type_traits>
#include <utility>
#include <variant>
#include <deque>
#include <vector>

namespace ackee {

// ----- Properties --------------------------------------------------------------------------


namespace detail {

/// A string literal usable as a template argument (C++20 class-type NTTP).
template <std::size_t N>
struct FixedString {
    char data[N]{};

    constexpr FixedString(const char (&text)[N]) noexcept {
        for (std::size_t i = 0; i < N; ++i) {
            data[i] = text[i];
        }
    }
};

/// First base of every property: counts properties under construction (see
/// `property_depth`).
struct PropertyConstruction {
    PropertyConstruction() noexcept { ++property_depth(); }
};

} // namespace detail

/// A reflected member. Declare with `ACKEE_PROPERTY(float, speed) = 1.0f;`, optionally with
/// options: `ACKEE_PROPERTY(float, health, ackee::replicated, ackee::range(0, 100)) = 100;`.
///
/// Behaves like a `T` (implicit conversion, assignment, compound assignment). Reflected
/// properties show up in the editor and keep their values across hot reloads.
template <PropertyValue T, detail::FixedString Name, detail::FieldMeta Meta = detail::FieldMeta{}>
class Property : private detail::PropertyConstruction {
public:
    Property() : value_{} { track(); }
    Property(const T& value) : value_(value) { track(); } // NOLINT(google-explicit-constructor)
    template <class U>
        requires std::constructible_from<T, U&&> && (!std::same_as<std::remove_cvref_t<U>, T>) &&
                 (!std::same_as<std::remove_cvref_t<U>, Property>)
    Property(U&& value) : value_(std::forward<U>(value)) { track(); } // NOLINT(google-explicit-constructor)
    Property(const Property& other) : value_(other.value_) { track(); }

    Property& operator=(const Property& other) {
        value_ = other.value_;
        return *this;
    }
    Property& operator=(const T& value) {
        value_ = value;
        return *this;
    }
    template <class U>
        requires(!std::same_as<std::remove_cvref_t<U>, Property>) && requires(T& t, U&& u) { t = std::forward<U>(u); }
    Property& operator=(U&& value) {
        value_ = std::forward<U>(value);
        return *this;
    }

    operator T&() noexcept { return value_; } // NOLINT(google-explicit-constructor)
    operator const T&() const noexcept { return value_; } // NOLINT(google-explicit-constructor)

    [[nodiscard]] T& get() noexcept { return value_; }
    [[nodiscard]] const T& get() const noexcept { return value_; }
    T* operator->() noexcept { return &value_; }
    const T* operator->() const noexcept { return &value_; }

    template <class U>
        requires requires(T& t, const U& u) { t += u; }
    Property& operator+=(const U& u) {
        value_ += u;
        return *this;
    }
    template <class U>
        requires requires(T& t, const U& u) { t -= u; }
    Property& operator-=(const U& u) {
        value_ -= u;
        return *this;
    }
    template <class U>
        requires requires(T& t, const U& u) { t *= u; }
    Property& operator*=(const U& u) {
        value_ *= u;
        return *this;
    }

    [[nodiscard]] static constexpr std::string_view name() noexcept { return Name.data; }

private:
    void track() {
        // Members of a struct property constructed inside this one saw a deeper level and
        // stayed out of the collector; this property registers at the level it lives on.
        if (--detail::property_depth() == 0) {
            if (detail::FieldCollector* collector = detail::active_collector()) {
                collector->add<T>(Name.data, &value_, Meta);
            }
        }
    }

    T value_;
};

// ----- Physics types (ABI 1.5) ----------------------------------------------------------

/// A set of collision layers for queries: bit i is the project's layer i (from ackee.toml).
/// Build one with `Component::layer_mask` or combine masks with `|`.
struct LayerMask {
    std::uint32_t bits = ACKEE_LAYERS_ALL;

    /// Every layer.
    [[nodiscard]] static constexpr LayerMask all() noexcept { return LayerMask{ACKEE_LAYERS_ALL}; }
    [[nodiscard]] static constexpr LayerMask none() noexcept { return LayerMask{0}; }
    [[nodiscard]] constexpr bool empty() const noexcept { return bits == 0; }

    friend constexpr bool operator==(LayerMask a, LayerMask b) noexcept { return a.bits == b.bits; }
    friend constexpr LayerMask operator|(LayerMask a, LayerMask b) noexcept { return LayerMask{a.bits | b.bits}; }
    constexpr LayerMask& operator|=(LayerMask o) noexcept { bits |= o.bits; return *this; }
};

/// A primitive shape for `Component::shape_cast`.
struct Shape {
    AckeeShape raw{};

    [[nodiscard]] static constexpr Shape ball(float radius) noexcept {
        return Shape{AckeeShape{ACKEE_SHAPE_BALL, radius, 0.0f, {}}};
    }
    [[nodiscard]] static constexpr Shape cuboid(Vec3 half_extents) noexcept {
        return Shape{AckeeShape{ACKEE_SHAPE_CUBOID, 0.0f, 0.0f, {half_extents.x, half_extents.y, half_extents.z}}};
    }
    /// Along Y.
    [[nodiscard]] static constexpr Shape capsule(float half_height, float radius) noexcept {
        return Shape{AckeeShape{ACKEE_SHAPE_CAPSULE, radius, half_height, {}}};
    }
    /// Along Y.
    [[nodiscard]] static constexpr Shape cylinder(float half_height, float radius) noexcept {
        return Shape{AckeeShape{ACKEE_SHAPE_CYLINDER, radius, half_height, {}}};
    }
    /// Along Y, with its base at -half_height.
    [[nodiscard]] static constexpr Shape cone(float half_height, float radius) noexcept {
        return Shape{AckeeShape{ACKEE_SHAPE_CONE, radius, half_height, {}}};
    }
    /// A cuboid with border_radius added around its edges.
    [[nodiscard]] static constexpr Shape round_cuboid(Vec3 half_extents, float border_radius) noexcept {
        return Shape{AckeeShape{ACKEE_SHAPE_ROUND_CUBOID, border_radius, 0.0f,
                                {half_extents.x, half_extents.y, half_extents.z}}};
    }
};

/// Result of `Component::shape_cast`.
struct ShapeHit {
    Entity entity;
    /// How far the shape travelled before touching.
    float distance;
    /// Where they touch, on the hit collider.
    Vec3 point;
    /// The hit collider's surface normal there.
    Vec3 normal;
    /// The shape already overlapped the collider where it started (point and normal are
    /// then approximate).
    bool started_inside;
};

/// How a ragdoll relates to its animation (ABI 1.6). See the book's ragdoll chapter.
enum class RagdollMode : std::uint32_t {
    /// The bodies follow the animation.
    Kinematic = ACKEE_RAGDOLL_KINEMATIC,
    /// The bodies fall freely and the animation follows them.
    Dynamic = ACKEE_RAGDOLL_DYNAMIC,
    /// Motors track the animation.
    Powered = ACKEE_RAGDOLL_POWERED,
    /// Powered (or loose with strength 0) from a root bone down, kinematic above.
    Partial = ACKEE_RAGDOLL_PARTIAL,
};

/// What this machine is in a networked session (ABI 1.7).
enum class NetMode : std::uint32_t {
    /// No networking.
    Standalone = ACKEE_NET_STANDALONE,
    /// A server without a local player.
    DedicatedServer = ACKEE_NET_DEDICATED_SERVER,
    /// A server with a local player.
    ListenServer = ACKEE_NET_LISTEN_SERVER,
    /// Connected to a server.
    Client = ACKEE_NET_CLIENT,
};

/// The owner id of the server, for `net_set_owner` and `net_spawn`; clients have ids from 1.
inline constexpr std::uint32_t net_server = ACKEE_NET_SERVER;

/// The splat layer painted most under a point (ABI 1.8): its index in the terrain's manifest
/// and its name, for choosing footstep sounds, say.
struct TerrainLayer {
    std::uint32_t index;
    std::string name;
};

/// An agent type of the scene's navigation (ABI 1.18), looked up by name with `nav_agent`.
class NavAgent {
public:
    constexpr NavAgent() noexcept = default;
    constexpr explicit NavAgent(std::int32_t index) noexcept : index_(index) {}
    [[nodiscard]] constexpr std::int32_t raw() const noexcept { return index_; }
    friend constexpr bool operator==(NavAgent a, NavAgent b) noexcept { return a.index_ == b.index_; }

private:
    std::int32_t index_ = -1;
};

/// What an off-mesh link is (ABI 1.18).
enum class NavLinkKind : std::uint32_t {
    Jump = ACKEE_NAV_LINK_JUMP,
    Drop = ACKEE_NAV_LINK_DROP,
    Ladder = ACKEE_NAV_LINK_LADDER,
    Lift = ACKEE_NAV_LINK_LIFT,
    Climb = ACKEE_NAV_LINK_CLIMB,
    Custom = ACKEE_NAV_LINK_CUSTOM,
};

/// An off-mesh link a path takes: its kind, and the entity whose `nav_link` it is (none for a
/// link the bake generated from a ledge).
struct NavLink {
    NavLinkKind kind = NavLinkKind::Jump;
    std::optional<Entity> entity;
};

/// A navigation link as the scene's navigation has it (`nav_link`, ABI 1.53): where it starts
/// and ends in the world, as the navigation was last built with them, and what it is.
struct NavLinkInfo {
    /// Where the link starts: its entity's position.
    Vec3 start;
    /// Where it ends: the far end.
    Vec3 end;
    NavLinkKind kind = NavLinkKind::Jump;
    /// It can be taken from its end to its start as well.
    bool bidirectional = false;
    /// It is switched on (`nav_set_link_enabled`).
    bool enabled = false;
    /// Both ends reached the navigation of some agent type, so paths can take it.
    bool joined = false;
    /// How far from each end the navigation looked for a floor to join it to, in metres.
    float radius = 0.0f;
    /// What a path pays to take the link, as a multiple of its length.
    float cost = 0.0f;

    /// From the start to the end: a ladder's rise, a jump's reach.
    [[nodiscard]] Vec3 span() const { return Vec3{end.x - start.x, end.y - start.y, end.z - start.z}; }
};

/// A date and a time of day in the Gregorian calendar (ABI 1.53).
struct DateTime {
    std::int32_t year = 1970;
    /// 1 to 12.
    std::uint32_t month = 1;
    /// 1 to 31.
    std::uint32_t day = 1;
    /// 0 to 23.
    std::uint32_t hour = 0;
    /// 0 to 59.
    std::uint32_t minute = 0;
    /// 0 to 59.
    std::uint32_t second = 0;
    /// The day of the week, 0 for Monday to 6 for Sunday.
    std::uint32_t weekday = 3;

    /// The date and time a count of seconds since 1970-01-01 00:00:00 is. Add a local offset to
    /// the seconds first for local time (`Clock::local` does). Whole-number arithmetic only,
    /// the Rust SDK's written out again, so both give the same date for the same seconds.
    [[nodiscard]] static constexpr DateTime from_unix(std::int64_t seconds) noexcept {
        // Division that rounds down and a remainder that is never negative, as Rust's
        // `div_euclid` and `rem_euclid` are for a positive divisor.
        const auto floor_div = [](std::int64_t a, std::int64_t b) constexpr noexcept {
            return a / b - ((a % b != 0 && (a < 0) != (b < 0)) ? 1 : 0);
        };
        const auto floor_mod = [](std::int64_t a, std::int64_t b) constexpr noexcept {
            const std::int64_t r = a % b;
            return r < 0 ? r + b : r;
        };
        const std::int64_t days = floor_div(seconds, 86'400);
        const std::int64_t of_day = floor_mod(seconds, 86'400);
        // Howard Hinnant's civil_from_days: eras of 400 years, each starting on 1 March.
        const std::int64_t z = days + 719'468;
        const std::int64_t era = floor_div(z, 146'097);
        const std::int64_t day_of_era = floor_mod(z, 146'097);
        const std::int64_t year_of_era =
            (day_of_era - day_of_era / 1'460 + day_of_era / 36'524 - day_of_era / 146'096) / 365;
        const std::int64_t day_of_year =
            day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        const std::int64_t shifted_month = (5 * day_of_year + 2) / 153;
        const std::int64_t day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
        const std::int64_t month = shifted_month < 10 ? shifted_month + 3 : shifted_month - 9;
        const std::int64_t year = year_of_era + era * 400 + (month <= 2 ? 1 : 0);
        DateTime out;
        out.year = static_cast<std::int32_t>(year);
        out.month = static_cast<std::uint32_t>(month);
        out.day = static_cast<std::uint32_t>(day);
        out.hour = static_cast<std::uint32_t>(of_day / 3'600);
        out.minute = static_cast<std::uint32_t>(of_day / 60 % 60);
        out.second = static_cast<std::uint32_t>(of_day % 60);
        // 1970-01-01 was a Thursday, day 3 of a week that starts on Monday.
        out.weekday = static_cast<std::uint32_t>(floor_mod(days + 3, 7));
        return out;
    }

    /// The date as `YYYY-MM-DD`: what a `{name:date}` argument of a localised string takes.
    [[nodiscard]] std::string iso_date() const { return std::format("{:04}-{:02}-{:02}", year, month, day); }
    /// The time of day as `HH:MM:SS`.
    [[nodiscard]] std::string iso_time() const {
        return std::format("{:02}:{:02}:{:02}", hour, minute, second);
    }

    friend constexpr bool operator==(const DateTime&, const DateTime&) noexcept = default;
};

/// The date and time (`clock`, ABI 1.53): for stamping a save and showing a clock, not for the
/// simulation. Two machines in a network session read two clocks.
struct Clock {
    /// Seconds since 1970-01-01 00:00:00 UTC, leap seconds not counted: what to keep in a save.
    std::int64_t unix_seconds = 0;
    /// Local time less UTC, in seconds; 0 where the machine would not say.
    std::int32_t utc_offset_seconds = 0;
    /// Not the machine's clock: a run that takes no real time (it counts on from 2000-01-01 by
    /// the time it has run), or a replay answering what its recording answered.
    bool simulated = false;

    /// The date and time in UTC.
    [[nodiscard]] constexpr DateTime utc() const noexcept { return DateTime::from_unix(unix_seconds); }
    /// The date and time where the player is.
    [[nodiscard]] constexpr DateTime local() const noexcept {
        return DateTime::from_unix(unix_seconds + static_cast<std::int64_t>(utc_offset_seconds));
    }
    /// Whole seconds from `earlier` (a stamp kept from an earlier read) to now.
    [[nodiscard]] constexpr std::int64_t seconds_since(std::int64_t earlier) const noexcept {
        return unix_seconds - earlier;
    }

    friend constexpr bool operator==(const Clock&, const Clock&) noexcept = default;
};

/// One corner of a path. A point with a link is where the link starts; the next point is
/// where it lands.
struct NavPoint {
    Vec3 position;
    std::optional<NavLink> link;
};

/// A path: its corners, whether it stops short of the goal, and the navigation version it was
/// found at (for `nav_path_stale`).
struct NavPath {
    std::vector<NavPoint> points;
    bool partial = false;
    std::uint64_t version = 0;

    /// The path's length along its corners.
    [[nodiscard]] float length() const noexcept {
        float total = 0.0f;
        for (std::size_t i = 1; i < points.size(); ++i) {
            total += (points[i].position - points[i - 1].position).length();
        }
        return total;
    }
};

/// Where a walk along the floor met a wall.
struct NavHit {
    Vec3 point;
    /// In the floor's plane, facing back along the walk.
    Vec3 normal;
    /// How far along, 0 to 1.
    float fraction = 0.0f;
};

/// Result of `Component::ragdoll_state`.
struct RagdollState {
    RagdollMode mode;
    /// Bones are numbered as in the ragdoll asset, from 0 to bone_count - 1.
    std::uint32_t bone_count;
    /// How much of the visible pose comes from the bodies: 0 animation, 1 ragdoll.
    float blend;
    bool getting_up;
};

/// An axis of a joint's frame. X is along the joint's axis: prismatic joints slide on
/// LinearX and revolute joints turn about AngularX.
enum class JointAxis : std::uint32_t {
    LinearX = ACKEE_JOINT_AXIS_LINEAR_X,
    LinearY = ACKEE_JOINT_AXIS_LINEAR_Y,
    LinearZ = ACKEE_JOINT_AXIS_LINEAR_Z,
    AngularX = ACKEE_JOINT_AXIS_ANGULAR_X,
    AngularY = ACKEE_JOINT_AXIS_ANGULAR_Y,
    AngularZ = ACKEE_JOINT_AXIS_ANGULAR_Z,
};

// ----- Characters (ABI 1.14) ----------------------------------------------------------------

/// A value an animation-graph parameter can hold.
///
/// The ABI carries one as an `AckeeValue`, the tagged union reflection v2 already passes
/// function arguments and component fields in, so a parameter of any of these types is one call
/// rather than one call per type. A plain `bool`, `std::int32_t`, `float`, `Vec2`, `Vec3` or
/// string converts to one, so `set_animation_parameter(e, "Speed", 3.2f)` needs no wrapper at
/// the call site.
class AnimationParameter {
public:
    AnimationParameter(bool value) : value_{make(ACKEE_PROPERTY_BOOL)} { value_.data.boolean = value; }
    AnimationParameter(std::int32_t value) : value_{make(ACKEE_PROPERTY_I32)} { value_.data.i32_ = value; }
    AnimationParameter(float value) : value_{make(ACKEE_PROPERTY_F32)} { value_.data.f32_ = value; }
    AnimationParameter(Vec2 value) : value_{make(ACKEE_PROPERTY_VEC2)} {
        value_.data.vec2 = AckeeVec2{value.x, value.y};
    }
    AnimationParameter(Vec3 value) : value_{make(ACKEE_PROPERTY_VEC3)} {
        value_.data.vec3 = AckeeVec3{value.x, value.y, value.z};
    }
    /// Text, and the name of an enumerator. The characters must outlive the call, which a
    /// literal and any string the caller is holding do.
    AnimationParameter(std::string_view value) : value_{make(ACKEE_PROPERTY_STRING)} {
        value_.data.string = AckeeStr{value.data(), value.size()};
    }
    AnimationParameter(const char* value) : AnimationParameter(std::string_view(value)) {}

    /// The value as the engine returned it (see `Component::animation_parameter`).
    explicit AnimationParameter(const AckeeValue& raw) : value_{raw} {}

    [[nodiscard]] const AckeeValue& raw() const { return value_; }
    [[nodiscard]] std::uint32_t type() const { return value_.type_; }

    [[nodiscard]] std::optional<bool> as_bool() const {
        return value_.type_ == ACKEE_PROPERTY_BOOL ? std::optional<bool>(value_.data.boolean) : std::nullopt;
    }
    [[nodiscard]] std::optional<std::int32_t> as_int() const {
        return value_.type_ == ACKEE_PROPERTY_I32 || value_.type_ == ACKEE_PROPERTY_ENUM
                   ? std::optional<std::int32_t>(value_.data.i32_)
                   : std::nullopt;
    }
    [[nodiscard]] std::optional<float> as_float() const {
        return value_.type_ == ACKEE_PROPERTY_F32 ? std::optional<float>(value_.data.f32_) : std::nullopt;
    }
    [[nodiscard]] std::optional<Vec2> as_vec2() const {
        return value_.type_ == ACKEE_PROPERTY_VEC2 ? std::optional<Vec2>(Vec2{value_.data.vec2.x, value_.data.vec2.y})
                                                   : std::nullopt;
    }
    [[nodiscard]] std::optional<Vec3> as_vec3() const {
        return value_.type_ == ACKEE_PROPERTY_VEC3
                   ? std::optional<Vec3>(Vec3{value_.data.vec3.x, value_.data.vec3.y, value_.data.vec3.z})
                   : std::nullopt;
    }
    /// The text of a string parameter. It points at engine memory that lives until the current
    /// script update finishes, so copy it to keep it.
    [[nodiscard]] std::optional<std::string_view> as_text() const {
        if (value_.type_ != ACKEE_PROPERTY_STRING && value_.type_ != ACKEE_PROPERTY_ASSET) {
            return std::nullopt;
        }
        if (value_.data.string.data == nullptr) {
            return std::string_view{};
        }
        return std::string_view(value_.data.string.data, value_.data.string.length);
    }

private:
    static AckeeValue make(std::uint32_t type) {
        AckeeValue value{};
        value.type_ = type;
        return value;
    }

    AckeeValue value_;
};

/// Result of `Component::socket_transform`: where a socket is in world space.
struct SocketTransform {
    Vec3 position;
    Quat rotation;
};

/// Foot features a character switches per foot at run time (ABI 1.24), for
/// `Component::set_foot_features`; combine them with `|`.
struct FootFeatures {
    std::uint32_t bits = 0;

    [[nodiscard]] static constexpr FootFeatures none() noexcept { return FootFeatures{0}; }
    /// A planted foot is pinned where it landed until the animation lifts it.
    [[nodiscard]] static constexpr FootFeatures lock() noexcept { return FootFeatures{ACKEE_FOOT_LOCK}; }
    /// The foot pivots onto its ball where the heel is higher than the ground under the toes.
    [[nodiscard]] static constexpr FootFeatures toe_roll() noexcept { return FootFeatures{ACKEE_FOOT_TOE_ROLL}; }
    /// The stride is scaled to the speed the character moves at over its root motion's.
    [[nodiscard]] static constexpr FootFeatures stride_warp() noexcept {
        return FootFeatures{ACKEE_FOOT_STRIDE_WARP};
    }
    [[nodiscard]] static constexpr FootFeatures all() noexcept {
        return FootFeatures{ACKEE_FOOT_LOCK | ACKEE_FOOT_TOE_ROLL | ACKEE_FOOT_STRIDE_WARP};
    }
    /// Whether every feature in `other` is in this set.
    [[nodiscard]] constexpr bool contains(FootFeatures other) const noexcept {
        return (bits & other.bits) == other.bits;
    }

    friend constexpr bool operator==(FootFeatures a, FootFeatures b) noexcept { return a.bits == b.bits; }
    friend constexpr FootFeatures operator|(FootFeatures a, FootFeatures b) noexcept {
        return FootFeatures{a.bits | b.bits};
    }
};

/// Result of `Component::foot_state`: what one of a character's feet is doing.
struct FootState {
    /// Pinned where it planted.
    bool locked = false;
    /// Where it is pinned, in world space; zero while it is not.
    Vec3 pinned_at;
    /// How far it rolled onto its ball at the last fixed step, radians.
    float toe_roll = 0.0f;
    /// The ratio its stride is scaled by along the direction of travel: one unless stride
    /// warping is on and the character outpaces or lags its root motion.
    float stride_ratio = 1.0f;
    /// The features on for the foot.
    FootFeatures features;
};

/// Rain or snow. A switch, not a dial: there is nothing between the two to walk through.
enum class Precipitation : std::uint32_t {
    Rain = ACKEE_PRECIPITATION_RAIN,
    Snow = ACKEE_PRECIPITATION_SNOW,
};

/// The whole weather: the ten fields that move, and the clock and place that do not.
///
/// One value rather than a call per field, because the weather moves together: a storm is
/// cloud, rain, wind and lightning arriving over the same two minutes. The way to change it is
/// to read it, change what the game cares about and set it back, so that the fields the game
/// said nothing about ask for what they already have:
///
/// ```
/// ackee::Weather weather = *this->weather();
/// weather.cloud_cover = 1.0f;
/// weather.wind_speed = 18.0f;
/// set_weather(weather, 120.0f);
/// ```
struct Weather {
    /// Local solar time in hours, 0 to 24. Snaps rather than easing.
    float time_of_day = 12.0f;
    /// Real seconds one game day takes; zero freezes the clock. Snaps.
    float day_length = 0.0f;
    /// Degrees north of the equator, negative south. Snaps.
    float latitude = 0.0f;
    /// Day of the year, 1 to 366. Snaps.
    std::uint32_t date = 1;
    float cloud_cover = 0.0f;
    /// Which of the two falls. Snaps.
    Precipitation precipitation = Precipitation::Rain;
    float precipitation_intensity = 0.0f;
    float wetness = 0.0f;
    float snow_cover = 0.0f;
    float fog_density = 0.0f;
    /// Degrees clockwise from north of where the wind blows *towards*.
    float wind_direction = 0.0f;
    /// The steady wind in metres a second, before the gust.
    float wind_speed = 0.0f;
    float wind_gustiness = 0.0f;
    /// Strikes a minute a storm is aiming for.
    float lightning_rate = 0.0f;
    /// Degrees Celsius, which is what decides whether snow settles or melts.
    float temperature = 15.0f;

    friend bool operator==(const Weather&, const Weather&) = default;

    /// The ABI struct this makes. `_reserved` is zero: a later minor may name some of it.
    [[nodiscard]] AckeeWeather to_abi() const {
        return AckeeWeather{
            .time_of_day = time_of_day,
            .day_length = day_length,
            .latitude = latitude,
            .date = date,
            .cloud_cover = cloud_cover,
            .precipitation_kind = static_cast<std::uint32_t>(precipitation),
            .precipitation_intensity = precipitation_intensity,
            .wetness = wetness,
            .snow_cover = snow_cover,
            .fog_density = fog_density,
            .wind_direction = wind_direction,
            .wind_speed = wind_speed,
            .wind_gustiness = wind_gustiness,
            .lightning_rate = lightning_rate,
            .temperature = temperature,
            ._reserved = {},
        };
    }

    static Weather from_abi(const AckeeWeather& raw) {
        return Weather{
            .time_of_day = raw.time_of_day,
            .day_length = raw.day_length,
            .latitude = raw.latitude,
            .date = raw.date,
            .cloud_cover = raw.cloud_cover,
            .precipitation = raw.precipitation_kind == ACKEE_PRECIPITATION_SNOW ? Precipitation::Snow
                                                                                : Precipitation::Rain,
            .precipitation_intensity = raw.precipitation_intensity,
            .wetness = raw.wetness,
            .snow_cover = raw.snow_cover,
            .fog_density = raw.fog_density,
            .wind_direction = raw.wind_direction,
            .wind_speed = raw.wind_speed,
            .wind_gustiness = raw.wind_gustiness,
            .lightning_rate = raw.lightning_rate,
            .temperature = raw.temperature,
        };
    }
};

/// What a weather event was.
enum class WeatherEventKind : std::uint32_t {
    /// What the weather is being asked for changed - a target set, a preset applied, the clock
    /// moved. Raised on the edge, not every tick.
    Changed = ACKEE_WEATHER_EVENT_CHANGED,
    /// A bolt came down.
    Lightning = ACKEE_WEATHER_EVENT_LIGHTNING,
};

/// One thing the weather did this fixed step, from `Component::weather_events`.
struct WeatherEvent {
    WeatherEventKind kind = WeatherEventKind::Changed;
    /// Where a bolt struck, in world space; the origin for a change, which happens nowhere in
    /// particular.
    Vec3 position;
    /// Metres from the active camera, which is where the thunder is heard from. A component
    /// that wants the distance from its own entity works it out from `position`.
    float distance = 0.0f;
    /// The fixed tick the weather decided on it, which on a client replaying a bolt late is
    /// the server's tick rather than the one it flashed on.
    std::uint64_t tick = 0;

    friend bool operator==(const WeatherEvent&, const WeatherEvent&) = default;
};

/// A loop started with `Component::play_loop`. Zero means it was not started, and is a handle
/// nothing will ever answer to, so passing it on is harmless.
struct Sound {
    std::uint32_t handle = 0;

    [[nodiscard]] bool is_valid() const { return handle != 0; }

    friend bool operator==(const Sound&, const Sound&) = default;
};

/// A mixer bus (ABI 1.19), for `Component::set_bus_reverb`.
enum class Bus : std::uint32_t {
    /// The master, which carries the other three.
    Master = ACKEE_BUS_MASTER,
    /// The ambience beds.
    Ambience = ACKEE_BUS_AMBIENCE,
    /// One-shots and loops, unless another bus is named.
    Sfx = ACKEE_BUS_SFX,
    /// The music.
    Music = ACKEE_BUS_MUSIC,
};

/// Where a musical change lands (ABI 1.27), for `Component::play_music` and friends.
enum class Quantize : std::uint32_t {
    /// At once.
    Now = ACKEE_QUANTIZE_NOW,
    /// On the next beat of the music that can be heard.
    Beat = ACKEE_QUANTIZE_BEAT,
    /// On the next bar line.
    Bar = ACKEE_QUANTIZE_BAR,
};

/// A sequence playing (ABI 1.28), from `Component::play_sequence`; 0 is none.
struct SequenceHandle {
    std::uint32_t handle = 0;
    explicit operator bool() const { return handle != 0; }
    bool operator==(const SequenceHandle&) const = default;
};

/// A montage played into a slot (ABI 1.28), from `Component::play_montage`; 0 is none.
struct MontageId {
    std::uint32_t id = 0;
    explicit operator bool() const { return id != 0; }
    bool operator==(const MontageId&) const = default;
};

/// Where a montage is (ABI 1.28).
enum class MontageState : std::uint32_t {
    /// No montage with that id was played on the entity.
    Unknown = ACKEE_MONTAGE_UNKNOWN,
    Playing = ACKEE_MONTAGE_PLAYING,
    /// It played to its end.
    Completed = ACKEE_MONTAGE_COMPLETED,
    /// Another montage played into its slot cut it short.
    Interrupted = ACKEE_MONTAGE_INTERRUPTED,
    /// It was stopped.
    Stopped = ACKEE_MONTAGE_STOPPED,
};

/// A scene added to the world (ABI 1.29), from `Component::add_scene`; 0 is none.
struct SceneHandle {
    std::uint32_t handle = 0;
    explicit operator bool() const { return handle != 0; }
    bool operator==(const SceneHandle&) const = default;
};

/// How an agent last sensed something (ABI 1.31).
enum class Sense : std::uint32_t {
    Hearing = ACKEE_SENSE_HEARING,
    Sight = ACKEE_SENSE_SIGHT,
    Damage = ACKEE_SENSE_DAMAGE,
    /// A teammate within its team sense's radius sensed it and passed it on: the weakest
    /// (ABI 1.51; an older host reports it as `Sight`).
    Team = ACKEE_SENSE_TEAM,
    /// It touched it, or gameplay reported a touch: between sight and damage (ABI 1.51; an older
    /// host reports it as `Damage`).
    Touch = ACKEE_SENSE_TOUCH,
};

/// A biome under a point (ABI 1.34): its index in the terrain's biome map, and its name.
struct Biome {
    std::uint32_t index = 0;
    std::string name;
};

/// A point a terrain's scatter layer placed (ABI 1.34): on the ground, turned and scaled.
struct ScatterPoint {
    Vec3 position{};
    /// Radians around +Y.
    float yaw = 0.0f;
    float scale = 1.0f;
};

/// What is falling (ABI 1.36), beside 1.15's rain-or-snow Precipitation.
enum class PrecipitationKind : std::uint32_t {
    Rain = ACKEE_PRECIPITATION_RAIN,
    Snow = ACKEE_PRECIPITATION_SNOW,
    Sleet = ACKEE_PRECIPITATION_SLEET,
    Hail = ACKEE_PRECIPITATION_HAIL,
    Dust = ACKEE_PRECIPITATION_DUST,
    Ash = ACKEE_PRECIPITATION_ASH,
};

/// The weather at one place (ABI 1.36): the global weather with the volumes, the storms and
/// the climate there.
struct WeatherSample {
    float cloud_cover = 0.0f;
    /// 0 stratus, 1 cumulus, 2 cumulonimbus, blended between.
    float cloud_type = 1.0f;
    float precipitation = 0.0f;
    PrecipitationKind kind = PrecipitationKind::Rain;
    /// Degrees Celsius.
    float temperature = 0.0f;
    float humidity = 0.0f;
    /// Degrees clockwise from north the wind blows towards.
    float wind_direction = 0.0f;
    /// Metres a second, before the gust.
    float wind_speed = 0.0f;
    float fog_density = 0.0f;
    /// Strikes a minute.
    float lightning_rate = 0.0f;
    /// How far one can see, metres (infinite in clear air).
    float visibility = 0.0f;
};

/// How a storm cell is made (ABI 1.36).
struct StormCell {
    float radius = 600.0f;
    float precipitation = 0.9f;
    float lightning_rate = 4.0f;
    float wind = 8.0f;
    float grow = 60.0f;
    float hold = 240.0f;
    float decay = 120.0f;
    float drift = 1.0f;
    float chill = 4.0f;
};

/// A storm in the sky (ABI 1.36).
struct Storm {
    std::uint64_t id = 0;
    /// World x and z of its centre (y is 0).
    Vec3 position{};
    float age = 0.0f;
    /// How built it is, 0 to 1.
    float strength = 0.0f;
};

/// A season (ABI 1.36).
enum class Season : std::uint32_t {
    Spring = ACKEE_SEASON_SPRING,
    Summer = ACKEE_SEASON_SUMMER,
    Autumn = ACKEE_SEASON_AUTUMN,
    Winter = ACKEE_SEASON_WINTER,
};

/// The season and how far into it (ABI 1.36).
struct SeasonInfo {
    Season season = Season::Spring;
    float progress = 0.0f;
    /// -1 midwinter to 1 midsummer.
    float warmth = 0.0f;
};

/// Where the world's origin is (ABI 1.38): positions everywhere else are relative to it.
struct WorldOrigin {
    /// Absolute metres.
    double x = 0.0;
    double y = 0.0;
    double z = 0.0;
    /// Rebases so far.
    std::uint64_t epoch = 0;
    /// Whether the scene has a floating origin (or the origin has moved).
    bool floating = false;
};

/// What a 2D character's move did (ABI 1.39).
struct Move2d {
    /// The entity is a 2D character and moved.
    bool moved = false;
    /// It stands on something after the move.
    bool grounded = false;
};

/// A 2D body's velocity (ABI 1.39): metres a second, and its turn in radians a second.
struct Velocity2d {
    Vec2 linear;
    float angular = 0.0f;
};

/// What a 2D skeleton's event is (ABI 1.51).
enum class Skeleton2dEventKind : std::int32_t {
    /// A named event: a footstep, a hit frame.
    Event = ACKEE_SKELETON_EVENT_EVENT,
    /// A sound to play, by name.
    Sound = ACKEE_SKELETON_EVENT_SOUND,
};

/// An event a 2D skeleton's clip passed this frame (ABI 1.51).
struct Skeleton2dEvent {
    std::string name;
    Skeleton2dEventKind kind = Skeleton2dEventKind::Event;
};

/// The streaming grid's state for one cell (ABI 1.51).
enum class GridCell : std::int32_t {
    /// No grid, or the partition has no such cell.
    None = ACKEE_GRID_CELL_NONE,
    /// Not asked for: out of every source's reach.
    Idle = ACKEE_GRID_CELL_IDLE,
    /// Being read, or its preload decoding.
    Loading = ACKEE_GRID_CELL_LOADING,
    /// Read and decoded, waiting to be due.
    Loaded = ACKEE_GRID_CELL_LOADED,
    /// In the world.
    InWorld = ACKEE_GRID_CELL_IN_WORLD,
};

/// What an effect's data channel has done since it was made (ABI 1.51).
struct ChannelStats {
    /// Events written.
    std::uint64_t written = 0;
    /// Events drained into the pool.
    std::uint64_t taken = 0;
    /// Events dropped for their distance from the camera.
    std::uint64_t culled = 0;
    /// Events dropped for the channel's budget.
    std::uint64_t over_budget = 0;
    /// Particles burst.
    std::uint64_t particles = 0;
};

/// What an IME is composing and has not committed (ABI 1.51, Phase 70d): the text and the IME's
/// caret in it, in bytes. What it commits arrives as typed text. The widget kit draws it in place.
struct Composition {
    std::string text;
    std::size_t caret = 0;

    friend bool operator==(const Composition&, const Composition&) = default;
};

/// How `Component::ui_text_styled` draws text (ABI 1.51, Phase 70c). The default draws exactly
/// what `ui_text_box` draws.
struct TextStyle {
    /// Drawn from the multi-channel signed distance field atlas: sharp at any scale, with true
    /// outlines and soft shadows. The coverage atlas otherwise.
    bool distance_field = false;
    /// Wrapped lines but the last of each paragraph stretched to the width.
    bool justify = false;
    /// Text cut short by `max_lines`, or a line that will not fit the width, ends in "...".
    bool ellipsis = false;
    /// At most this many lines; zero is any number.
    std::uint32_t max_lines = 0;
    /// UI units added between characters.
    float letter_spacing = 0.0f;
    /// Lines this many times the size apart; zero is one.
    float line_height = 0.0f;
    /// An outline round each glyph this many UI units wide; zero is none.
    float outline_width = 0.0f;
    Color outline_color = Color::rgba(0.0f, 0.0f, 0.0f, 0.0f);
    /// A shadow this far right and down in UI units, behind the outline; a transparent
    /// `shadow_color` is none.
    Vec2 shadow_offset{};
    /// How far the shadow's edge spreads in UI units.
    float shadow_softness = 0.0f;
    Color shadow_color = Color::rgba(0.0f, 0.0f, 0.0f, 0.0f);

    /// As the ABI carries it.
    [[nodiscard]] AckeeTextStyle to_abi() const noexcept {
        return AckeeTextStyle{static_cast<std::uint32_t>(sizeof(AckeeTextStyle)),
                              (distance_field ? ACKEE_TEXT_DISTANCE_FIELD : 0u) | (justify ? ACKEE_TEXT_JUSTIFY : 0u) |
                                  (ellipsis ? ACKEE_TEXT_ELLIPSIS : 0u),
                              max_lines,
                              letter_spacing,
                              line_height,
                              outline_width,
                              outline_color.to_abi(),
                              AckeeVec2{shadow_offset.x, shadow_offset.y},
                              shadow_softness,
                              shadow_color.to_abi()};
    }
};

/// Which rows of a leaderboard to download (ABI 1.51, Phase 69b), for
/// `Component::request_scores`.
struct ScoreRange {
    std::int32_t kind = ACKEE_SCORES_TOP;
    std::uint32_t first_or_before = 1;
    std::uint32_t last_or_after = 10;

    /// Ranks `first` to `last`, from 1 (the best).
    [[nodiscard]] static constexpr ScoreRange top(std::uint32_t first, std::uint32_t last) noexcept {
        return {ACKEE_SCORES_TOP, first, last};
    }
    /// The player's own row, with `before` rows above it and `after` below.
    [[nodiscard]] static constexpr ScoreRange around_player(std::uint32_t before, std::uint32_t after) noexcept {
        return {ACKEE_SCORES_AROUND_PLAYER, before, after};
    }
    /// The player and their friends.
    [[nodiscard]] static constexpr ScoreRange friends() noexcept { return {ACKEE_SCORES_FRIENDS, 0, 0}; }
};

/// A row of a leaderboard (ABI 1.51): its rank (from 1), the player's name and score.
struct LeaderboardEntry {
    std::uint32_t rank = 0;
    std::string name;
    std::int64_t score = 0;

    friend bool operator==(const LeaderboardEntry&, const LeaderboardEntry&) = default;
};

/// How a lobby search compares a lobby's data with a filter's value (ABI 1.51).
enum class LobbyComparison : std::int32_t {
    Equal = ACKEE_LOBBY_EQUAL,
    NotEqual = ACKEE_LOBBY_NOT_EQUAL,
    Less = ACKEE_LOBBY_LESS,
    LessOrEqual = ACKEE_LOBBY_LESS_OR_EQUAL,
    Greater = ACKEE_LOBBY_GREATER,
    GreaterOrEqual = ACKEE_LOBBY_GREATER_OR_EQUAL,
};

/// How far afield a lobby search looks (ABI 1.51); `Any` is the store's own reach.
enum class LobbyDistance : std::int32_t {
    Any = ACKEE_LOBBY_DISTANCE_ANY,
    Close = ACKEE_LOBBY_DISTANCE_CLOSE,
    Default = ACKEE_LOBBY_DISTANCE_DEFAULT,
    Far = ACKEE_LOBBY_DISTANCE_FAR,
    Worldwide = ACKEE_LOBBY_DISTANCE_WORLDWIDE,
};

/// One condition on a lobby's data: compared with `text`, or with `number` when `is_number` (a
/// lobby whose data is not a number fails a number filter).
struct LobbyFilter {
    std::string key;
    LobbyComparison comparison = LobbyComparison::Equal;
    bool is_number = false;
    std::string text;
    std::int64_t number = 0;
};

/// What `Component::search_lobbies` looks for (ABI 1.51).
struct LobbyQuery {
    /// Every one must hold; at most eight (`ACKEE_LOBBY_FILTERS_MAX`).
    std::vector<LobbyFilter> filters;
    /// Lobbies with at least this many places free; zero for any.
    std::uint32_t open_slots = 0;
    LobbyDistance distance = LobbyDistance::Any;
    /// At most this many lobbies; zero for the store's limit.
    std::uint32_t max_results = 0;

    /// Adds a filter on text.
    LobbyQuery& text(std::string_view key, LobbyComparison comparison, std::string_view value) {
        filters.push_back(LobbyFilter{std::string(key), comparison, false, std::string(value), 0});
        return *this;
    }
    /// Adds a filter on a number.
    LobbyQuery& number(std::string_view key, LobbyComparison comparison, std::int64_t value) {
        filters.push_back(LobbyFilter{std::string(key), comparison, true, {}, value});
        return *this;
    }
};

/// A lobby a search found (ABI 1.51): enough to choose one to join.
struct LobbyListing {
    std::uint64_t id = 0;
    std::uint32_t members = 0;
    std::uint32_t max_members = 0;
    /// The lobby's data under the keys the search asked for, in their order; a key the lobby has
    /// not got is left out.
    std::vector<std::pair<std::string, std::string>> data;

    /// The lobby's data under `key`, if the search asked for it and the lobby has it.
    [[nodiscard]] std::optional<std::string_view> get(std::string_view key) const {
        for (const auto& [k, v] : data) {
            if (k == key) {
                return std::string_view(v);
            }
        }
        return std::nullopt;
    }
};

/// Where a network replay is (ABI 1.51, `Component::net_replay_state`).
struct ReplayState {
    /// The tick shown.
    std::uint64_t tick = 0;
    /// The recording's first and last ticks.
    std::uint64_t first = 0;
    std::uint64_t last = 0;
    /// How many keyframes it has: the ticks a seek starts from.
    std::uint32_t keyframes = 0;
    /// Whether it has played to its end.
    bool finished = false;

    friend bool operator==(const ReplayState&, const ReplayState&) = default;
};

/// What a console variable of the game's own holds (ABI 1.51).
enum class CvarKind : std::uint32_t {
    Bool = ACKEE_CVAR_BOOL,
    Switch = ACKEE_CVAR_SWITCH,
    Int = ACKEE_CVAR_INT,
    Float = ACKEE_CVAR_FLOAT,
    Text = ACKEE_CVAR_TEXT,
    Choice = ACKEE_CVAR_CHOICE,
};

/// A console variable of the game's own, for `Component::register_cvar` (ABI 1.51).
struct CvarDef {
    /// `category.name`, one word: `game.gravity`.
    std::string_view name;
    CvarKind kind = CvarKind::Bool;
    /// The default, as the console would type it: `9.8`, `true`, `normal`.
    std::string_view default_value;
    std::string_view help;
    /// An int's or a float's range, inclusive; equal for any.
    double min = 0.0;
    double max = 0.0;
    /// A choice's words.
    std::span<const std::string_view> choices = {};
    /// Honoured by a shipped game too; otherwise a development variable.
    bool shipping = false;
    /// Refused by the console in a networked session unless the host allows cheats.
    bool cheat = false;
};

/// Why an ability did not activate (ABI 1.51, `Component::activate_ability`).
enum class AbilityBlocked : std::int32_t {
    /// The call was refused (a parallel tick, or an older host).
    Refused = ACKEE_ABILITY_REFUSED,
    NotGranted = ACKEE_ABILITY_NOT_GRANTED,
    Active = ACKEE_ABILITY_ACTIVE,
    MissingTags = ACKEE_ABILITY_MISSING_TAGS,
    BlockedByTags = ACKEE_ABILITY_BLOCKED_BY_TAGS,
    OnCooldown = ACKEE_ABILITY_ON_COOLDOWN,
    CannotAfford = ACKEE_ABILITY_CANNOT_AFFORD,
    MissingEffect = ACKEE_ABILITY_MISSING_EFFECT,
};

/// An activation, or why there was none (ABI 1.51, `Component::activate_ability`).
struct AbilityActivation {
    /// The activation's id; 0 when it did not activate.
    std::uint64_t id = 0;
    /// Why it did not; meaningless when `id` is set.
    AbilityBlocked blocked = AbilityBlocked::Refused;

    [[nodiscard]] explicit operator bool() const noexcept { return id != 0; }
    friend bool operator==(const AbilityActivation&, const AbilityActivation&) = default;
};

/// A cue an entity's ability played (ABI 1.51, `Component::next_ability_cue`).
struct AbilityCue {
    /// The ability's path.
    std::string ability;
    /// The activation's serial: the ability's activation count when it started.
    std::uint32_t serial = 0;
    std::string cue;
    /// Played by a client's prediction the server has not answered yet.
    bool predicted = false;

    friend bool operator==(const AbilityCue&, const AbilityCue&) = default;
};

/// How `Component::set_view_target` blends from what was shown (ABI 1.51).
enum class CameraBlend : std::uint32_t {
    Linear = ACKEE_CAMERA_BLEND_LINEAR,
    /// Slow at both ends.
    EaseInOut = ACKEE_CAMERA_BLEND_EASE_IN_OUT,
    /// Fast, then slow.
    EaseOut = ACKEE_CAMERA_BLEND_EASE_OUT,
};

/// A camera shake (ABI 1.51, `Component::shake_camera`): seeded value noise, faded out at its end.
struct CameraShake {
    /// Seconds.
    float duration = 0.0f;
    /// Noise cycles a second; 0 for the default, 12.
    float frequency = 0.0f;
    /// Metres along the camera's right, up and back.
    Vec3 position{};
    /// Degrees of pitch, yaw and roll.
    Vec3 rotation{};
    /// Seconds at the end it fades out over.
    float blend_out = 0.0f;
    std::uint32_t seed = 0;
};

/// A modifier laid over the directed camera's view (ABI 1.51, `Component::add_camera_modifier`).
struct CameraModifier {
    /// Degrees added to the field of view.
    float fov = 0.0f;
    /// Metres along the camera's right, up and back.
    Vec3 offset{};
    /// Seconds in all; 0 lasts until it is removed.
    float duration = 0.0f;
    float blend_in = 0.0f;
    float blend_out = 0.0f;
};

/// The match's phase (ABI 1.51, `Component::match_phase`).
enum class MatchPhase : std::uint32_t {
    Waiting = ACKEE_MATCH_WAITING,
    Warmup = ACKEE_MATCH_WARMUP,
    Playing = ACKEE_MATCH_PLAYING,
    Ended = ACKEE_MATCH_ENDED,
};

/// A player of the match (ABI 1.51, `Component::match_player`).
struct MatchPlayer {
    std::uint32_t id = 0;
    std::string name;
    /// Their team, when the rules have teams.
    std::optional<std::string> team;
    std::int32_t score = 0;
    std::uint32_t kills = 0;
    std::uint32_t deaths = 0;
    bool alive = false;
    /// Seconds until they respawn, while dead.
    float respawn_in = 0.0f;

    friend bool operator==(const MatchPlayer&, const MatchPlayer&) = default;
};

/// A value a scene change keeps (ABI 1.51, `Component::persist`).
using PersistValue = std::variant<bool, std::int64_t, double, std::string>;

/// One field's value in a typed record (ABI 1.51): a text list's items hold no line break.
using RecordValue = std::variant<bool, std::int64_t, double, std::string, std::vector<std::string>>;

/// One field of a record to save (ABI 1.51, `Component::save_record`).
struct RecordField {
    std::string_view name;
    RecordValue value;
};

/// A record read back (ABI 1.51, `Component::load_record`): its fields in the schema's order, and
/// the version it was written at.
struct Record {
    std::vector<std::pair<std::string, RecordValue>> fields;
    std::uint32_t written_at = 0;

    /// The field `name`, or null.
    [[nodiscard]] const RecordValue* get(std::string_view name) const {
        for (const auto& [field, value] : fields) {
            if (field == name) {
                return &value;
            }
        }
        return nullptr;
    }
    friend bool operator==(const Record&, const Record&) = default;
};

/// What a positional sound comes from (ABI 1.51), for `Component::set_sound_shape`: `kind` names
/// the fields that count. Metres and degrees; `outer_gain` is linear.
struct SoundShape {
    enum class Kind : std::uint32_t {
        /// A point: the shape a sound has until one is set.
        Point = ACKEE_SOUND_SHAPE_POINT,
        /// A ball round the sound: full volume inside, heard from its surface outside.
        Sphere = ACKEE_SOUND_SHAPE_SPHERE,
        /// A box of half extents turned by a rotation, centred on the sound.
        Box = ACKEE_SOUND_SHAPE_BOX,
        /// A segment `half_height` either way along the rotation's Y, `radius` round it.
        Capsule = ACKEE_SOUND_SHAPE_CAPSULE,
        /// A point facing `forward`: full volume within `inner_degrees` (the whole cone's
        /// angle), `outer_gain` beyond `outer_degrees`, eased between.
        Cone = ACKEE_SOUND_SHAPE_CONE,
    };
    Kind kind = Kind::Point;
    float radius = 0.0f;
    float half_height = 0.0f;
    Vec3 half_extents{};
    Quat rotation{};
    Vec3 forward{0.0f, 0.0f, -1.0f};
    float inner_degrees = 0.0f;
    float outer_degrees = 0.0f;
    float outer_gain = 1.0f;

    [[nodiscard]] static SoundShape point() noexcept { return {}; }
    [[nodiscard]] static SoundShape sphere(float radius) noexcept {
        SoundShape shape;
        shape.kind = Kind::Sphere;
        shape.radius = radius;
        return shape;
    }
    [[nodiscard]] static SoundShape box(Vec3 half_extents, Quat rotation = Quat::identity()) noexcept {
        SoundShape shape;
        shape.kind = Kind::Box;
        shape.half_extents = half_extents;
        shape.rotation = rotation;
        return shape;
    }
    [[nodiscard]] static SoundShape capsule(float radius, float half_height,
                                            Quat rotation = Quat::identity()) noexcept {
        SoundShape shape;
        shape.kind = Kind::Capsule;
        shape.radius = radius;
        shape.half_height = half_height;
        shape.rotation = rotation;
        return shape;
    }
    [[nodiscard]] static SoundShape cone(Vec3 forward, float inner_degrees, float outer_degrees,
                                         float outer_gain) noexcept {
        SoundShape shape;
        shape.kind = Kind::Cone;
        shape.forward = forward;
        shape.inner_degrees = inner_degrees;
        shape.outer_degrees = outer_degrees;
        shape.outer_gain = outer_gain;
        return shape;
    }

    /// The shape as the ABI carries it.
    [[nodiscard]] AckeeSoundShape to_abi() const noexcept {
        return AckeeSoundShape{static_cast<std::uint32_t>(sizeof(AckeeSoundShape)),
                               static_cast<std::uint32_t>(kind),
                               radius,
                               half_height,
                               AckeeVec3{half_extents.x, half_extents.y, half_extents.z},
                               AckeeQuat{rotation.x, rotation.y, rotation.z, rotation.w},
                               AckeeVec3{forward.x, forward.y, forward.z},
                               inner_degrees,
                               outer_degrees,
                               outer_gain};
    }

    friend bool operator==(const SoundShape&, const SoundShape&) = default;
};

/// Where along a spline, and which way is which there (ABI 1.51, `Component::spline_at`):
/// upright in the world, turned about `forward` by the points' roll.
struct SplineFrame {
    Vec3 position{};
    Vec3 forward{};
    Vec3 right{};
    Vec3 up{};

    friend bool operator==(const SplineFrame&, const SplineFrame&) = default;
};

/// A runtime mesh the engine holds (ABI 1.54, `Component::create_mesh`).
struct MeshHandle {
    std::uint32_t id = 0;
    friend bool operator==(const MeshHandle&, const MeshHandle&) = default;
};

/// A material a runtime mesh's submesh wears: a material file (`Component::material_asset`) or
/// a runtime material (`Component::create_material`).
struct MaterialRef {
    std::uint32_t id = 0;
    friend bool operator==(const MaterialRef&, const MaterialRef&) = default;
};

/// A run of a runtime mesh's indices and the material slot it wears.
struct Submesh {
    std::uint32_t first_index = 0;
    std::uint32_t index_count = 0;
    std::uint32_t material_slot = 0;
    friend bool operator==(const Submesh&, const Submesh&) = default;
};

/// A runtime mesh's geometry (ABI 1.54), as the Rust SDK's `MeshData`: one position and normal
/// per vertex, one UV and colour per vertex or none, a triangle list (counter-clockwise front
/// faces) and the submeshes it is split into (none: one of every index, slot 0).
struct MeshData {
    std::vector<Vec3> positions;
    std::vector<Vec3> normals;
    std::vector<Vec2> uvs;
    std::vector<Color> colors;
    std::vector<std::uint32_t> indices;
    std::vector<Submesh> submeshes;
};

/// What an entity wearing a runtime mesh gets beside its drawing.
enum class MeshFlags : std::uint32_t {
    None = 0,
    /// A fixed triangle collider of the mesh, made again whenever it changes.
    Collider = ACKEE_MESH_COLLIDER,
};

/// What a `Sculpt` does to the ground in its circle (ABI 1.55, `Component::terrain_sculpt`).
enum class SculptTool : std::uint32_t {
    /// Lifts it by `amount` metres at the centre.
    Raise = ACKEE_SCULPT_RAISE,
    /// Sinks it by `amount` metres at the centre.
    Lower = ACKEE_SCULPT_LOWER,
    /// Blends it toward its neighbours by `amount` (0 to 1).
    Smooth = ACKEE_SCULPT_SMOOTH,
    /// Blends it toward `target_height` by `amount` (0 to 1; 1 sets it).
    Flatten = ACKEE_SCULPT_FLATTEN,
    /// Adds value noise of up to `amount` metres, `noise_size` metres across.
    Noise = ACKEE_SCULPT_NOISE,
};

/// What a rule (a named system of the schedule, ABI 1.56) is doing.
enum class RuleState : std::int32_t {
    /// No rule has that name (or the host is older than ABI 1.56).
    Unknown = ACKEE_RULE_UNKNOWN,
    Off = ACKEE_RULE_OFF,
    On = ACKEE_RULE_ON,
    /// A module system runs in its place.
    Replaced = ACKEE_RULE_REPLACED,
};

/// What a terraforming edit clears from the ground it changes (ABI 1.55); combine with `|`.
enum class TerrainClear : std::uint32_t {
    None = 0,
    Trees = ACKEE_TERRAIN_CLEAR_TREES,
    Grass = ACKEE_TERRAIN_CLEAR_GRASS,
    All = ACKEE_TERRAIN_CLEAR_TREES | ACKEE_TERRAIN_CLEAR_GRASS,
};

constexpr TerrainClear operator|(TerrainClear a, TerrainClear b) {
    return static_cast<TerrainClear>(static_cast<std::uint32_t>(a) | static_cast<std::uint32_t>(b));
}

/// A point a road goes through (ABI 1.62, `Component::road_build`).
struct RoadPoint {
    Vec3 position;
    /// How far its right side is turned up, in radians.
    float bank = 0.0f;
};

/// A point of a road cut across: metres from the middle, metres over the path, and which of the
/// materials the strip from there to the next point wears.
struct RoadSectionPoint {
    float offset = 0.0f;
    float height = 0.0f;
    std::uint32_t slot = 0;
};

/// What a road looks like cut across, and what holds it up and back (ABI 1.62).
struct RoadProfile {
    /// From left to right.
    std::vector<RoadSectionPoint> section;
    /// By slot; the engine's plain ones where there are fewer, or where one is 0.
    std::vector<MaterialRef> materials;
    /// The slot of its sides, walls, underside and supports.
    std::uint32_t structure = 1;
    /// How thick a deck is.
    float deck = 0.8f;
    /// Metres over the ground past which the road is a deck.
    float bridge_above = 3.0f;
    /// Metres under the ground past which the hill is left as it is, for a tunnel.
    float buried_below = 8.0f;
    /// Metres between supports; none at 0.
    float support_spacing = 24.0f;
    float support_width = 1.5f;
    /// Level the ground under it first, `shoulder` metres past its edges and easing out over
    /// `falloff`, and clear its trees and grass.
    bool level_ground = true;
    float shoulder = 1.5f;
    float falloff = 8.0f;
    bool collider = true;

    /// A flat road: its surface is slot 0 and its structure slot 1.
    [[nodiscard]] static RoadProfile flat(float width) {
        RoadProfile profile;
        profile.section = {{-width * 0.5f, 0.0f, 0}, {width * 0.5f, 0.0f, 0}};
        return profile;
    }
    /// A road between raised edges `edge` metres wide and `kerb` high: its surface is slot 0, its
    /// edges slot 1 and its structure slot 2.
    [[nodiscard]] static RoadProfile kerbed(float width, float edge, float kerb) {
        const float half = width * 0.5f;
        RoadProfile profile;
        profile.section = {{-half - edge, kerb, 1}, {-half, kerb, 1}, {-half, 0.0f, 0},
                           {half, 0.0f, 1},         {half, kerb, 1},  {half + edge, kerb, 1}};
        profile.structure = 2;
        return profile;
    }
};

/// What came of `Component::assembly_fit` (ABI 1.67).
enum class Fitted : std::uint32_t {
    Ok = ACKEE_FIT_OK,
    /// There is no such place, or no more room.
    NoPlace = ACKEE_FIT_NO_PLACE,
    /// Another kind of part goes there.
    WrongKind = ACKEE_FIT_WRONG_KIND,
    /// The part's file cannot be used; the log says why.
    NoPart = ACKEE_FIT_NO_PART,
    /// There is no such entity, or the host is older than ABI 1.67.
    NoEntity = ACKEE_FIT_NO_ENTITY,
};

/// What a place of an assembly is asked for (`Component::assembly_place_text`, ABI 1.67).
enum class PlaceText : std::uint32_t {
    /// The file of the part there, its name, and its kind.
    Part = ACKEE_PLACE_PART,
    Name = ACKEE_PLACE_NAME,
    Kind = ACKEE_PLACE_KIND,
    /// What the place takes, one to a line.
    Takes = ACKEE_PLACE_TAKES,
};

/// How a `LiveryLayer` is put on (ABI 1.67).
enum class LayerWay : std::uint32_t {
    /// Onto what is in its box and faces it.
    Projected = ACKEE_LAYER_PROJECTED,
    /// The same, and on the far side, where it is turned to be read from there.
    Through = ACKEE_LAYER_THROUGH,
    /// By the mesh's texture coordinates.
    Flat = ACKEE_LAYER_FLAT,
};

/// A place on an assembly, and what is on it (ABI 1.67, `Component::assembly_place`).
struct AssemblyPlace {
    /// The entity its part is drawn with; none without one.
    Entity model{};
    /// Where it is in the assembly's space: metres and a rotation.
    Vec3 position{};
    Quat rotation{};
    /// The assembly is not whole without a part here.
    bool needed = false;
    /// There is one, and whether it has failed.
    bool taken = false;
    bool failed = false;
    /// From 0, new, to 1, and its kilograms.
    float wear = 0.0f;
    float mass = 0.0f;
};

/// One of an assembly's numbers (ABI 1.67, `Component::assembly_value`).
struct AssemblyValue {
    float value = 0.0f;
    /// Between what it may be tuned, where it may.
    float least = 0.0f;
    float most = 0.0f;
    /// A part lets it be tuned, and it is.
    bool tunable = false;
    bool tuned = false;
};

/// Under what an assembly is asked what it would do (ABI 1.67, `Component::assembly_sample`).
struct AssemblyInput {
    /// The first and the last x of the curve.
    float from = 0.0f;
    float to = 1.0f;
    /// 0 to 1.
    float throttle = 1.0f;
    /// Degrees Celsius of its engine, and of the air.
    float heat = 90.0f;
    float air = 20.0f;
    /// For what a vehicle does: which gear it is in, and the best one at 0.
    std::uint32_t gear = 0;
};

/// What a livery paints a mesh with before its layers (ABI 1.67, `Component::livery_set_paint`).
struct Paint {
    /// Linear red, green and blue.
    Vec3 color{0.6f, 0.6f, 0.6f};
    /// 0 to 1, as a material has them.
    float metallic = 0.0f;
    float roughness = 0.4f;
    /// A layer of lacquer over it, 0 to 1.
    float clearcoat = 0.0f;
};

/// One decal of a livery (ABI 1.67, `Component::livery_layer_set`).
struct LiveryLayer {
    /// The middle of it: metres in the mesh's space, or texture coordinates for a flat one.
    Vec3 at{};
    /// Euler degrees, as a scene has them; a flat one turns by the last. It is put onto what faces
    /// its +Z.
    Vec3 rotation{};
    /// Its width, its height and how deep it reaches.
    Vec3 size{0.5f, 0.5f, 1.0f};
    /// Linear, over its picture's own, and how much it covers.
    Color color{1.0f, 1.0f, 1.0f, 1.0f};
    /// How it is put on.
    LayerWay way = LayerWay::Projected;
    /// Round, where it has no picture.
    bool disc = false;
};

/// What a vehicle is asked to do (ABI 1.66, `Component::vehicle_set_controls`).
struct VehicleControls {
    /// -1 to 1. Below 0 it brakes, and then drives backwards, where no gear is asked for.
    float throttle = 0.0f;
    /// 0 to 1.
    float brake = 0.0f;
    /// -1 (left) to 1 (right).
    float steer = 0.0f;
    float handbrake = 0.0f;
    /// How far down the clutch is, 0 to 1. Only a manual gearbox needs it.
    float clutch = 0.0f;
    /// -1 is reverse, 0 neutral; none leaves it to the gearbox.
    std::optional<std::int32_t> gear;
};

/// A wheel's tyre and brake (ABI 1.66, `Component::vehicle_tyre`).
struct VehicleTyre {
    /// Degrees Celsius of its tread, its body and its brake.
    float tread = 0.0f;
    float body = 0.0f;
    float brake = 0.0f;
    /// Kilopascals now, and when cold.
    float pressure = 0.0f;
    float cold_pressure = 0.0f;
    /// From 0, new, to 1.
    float wear = 0.0f;
    /// The share of its grip it has, with the ground it is on.
    float grip = 0.0f;
    /// Newtons on it, and that the ground pushes it with forwards and to its right.
    float load = 0.0f;
    float along = 0.0f;
    float across = 0.0f;
    /// How much faster than the ground it turns, as a share, and the radians it slides to the
    /// right.
    float slip = 0.0f;
    float slip_angle = 0.0f;
    /// How far along its curve it is: it holds the most at about 2, and slides past that.
    float slide = 0.0f;
    /// Radians a second.
    float spin = 0.0f;
    /// How badly the wheel is bent, 0 to 1.
    float harm = 0.0f;
};

/// How a tyre is (ABI 1.66, `Component::vehicle_tyre_set_condition`).
struct TyreCondition {
    /// Kilopascals when cold.
    float pressure = 230.0f;
    /// Degrees Celsius.
    float tread = 20.0f;
    float body = 20.0f;
    /// 0 to 1.
    float wear = 0.0f;
};

/// A place on the middle of a route (ABI 1.66, `Component::driving_line_set`).
struct RoutePoint {
    Vec3 position{};
    /// Metres to its edges.
    float left = 4.0f;
    float right = 4.0f;
    /// Radians its right side is turned up.
    float bank = 0.0f;
};

/// What is to drive a line (ABI 1.66, `Component::driving_line_set`).
struct LinePace {
    /// The share of its weight a vehicle holds across, and how much more for each square metre a
    /// second squared of speed.
    float grip = 1.0f;
    float grip_by_speed = 0.0f;
    /// Metres a second squared it speeds up by from rest, and brakes by.
    float accelerate = 6.0f;
    float brake = 9.0f;
    /// Metres a second at most.
    float top = 70.0f;
    /// Metres it keeps from the edges: half its width and a little.
    float margin = 1.2f;
};

/// A place on a driving line (ABI 1.66, `Component::driving_line_at`).
struct LinePlace {
    Vec3 position{};
    /// The way it goes.
    Vec3 heading{};
    /// Metres along the line.
    float distance = 0.0f;
    /// One over the radius it bends with, below 0 to the left.
    float bend = 0.0f;
    /// Metres a second, and metres a second squared it speeds up by there; below 0 it brakes.
    float speed = 0.0f;
    float gains = 0.0f;
    /// Metres to the route's edges.
    float left = 0.0f;
    float right = 0.0f;
};

/// How somebody drives (ABI 1.66, `Component::driver_agent_set`).
struct DriverStyle {
    /// 1 drives as fast as the line says, 0 a fifth slower and less near it.
    float skill = 0.8f;
    /// How close behind and beside others they go, 0 to 1.
    float aggression = 0.5f;
    /// How often and how badly they go wrong, 0 to 1.
    float mistakes = 0.0f;
    /// Times the line's speeds.
    float pace = 1.0f;
    /// What makes their mistakes theirs.
    std::uint32_t seed = 1;
};

/// How an entity dents (ABI 1.66, `Component::deformable_set`).
struct DeformableProfile {
    /// The change of speed an impact does nothing below, metres a second.
    float harmless = 1.5f;
    /// Metres it gives for each metre a second past that.
    float give = 0.03f;
    /// How far about an impact it is dented, and how deep at most, metres.
    float radius = 0.7f;
    float deepest = 0.35f;
};

/// A part of an entity that dents (ABI 1.66, `Component::deformable_add_part`).
struct DeformPart {
    /// The changes of speed past the harmless one, added up, that it takes near it; any number at
    /// 0.
    float holds = 10.0f;
    /// It breaks and is seen no more, where another comes off as a body.
    bool glass = false;
    /// Half the size of that body, and its mass in kilograms. A part with a collider keeps that.
    Vec3 half_extents{0.3f, 0.1f, 0.3f};
    float mass = 15.0f;
};

/// A road of a network (ABI 1.65, `Component::road_network_roads`).
struct NetworkRoad {
    /// Its id in the file, and its nodes'.
    std::uint32_t id = 0;
    std::uint32_t from = 0;
    std::uint32_t to = 0;
    /// What its style says a map draws it as.
    std::uint32_t map = 0;
    float length = 0.0f;
    float width = 0.0f;
    /// As it stands, with the query term `Road`, while it is built.
    std::optional<Entity> road;
};

/// A node of a network (ABI 1.65, `Component::road_network_nodes`).
struct NetworkNode {
    /// Its id in the file.
    std::uint32_t id = 0;
    Vec3 position;
    /// Metres from it that its roads stop short.
    float radius = 0.0f;
    /// How many roads meet there.
    std::uint32_t roads = 0;
    /// The junction, with the query term `RoadJunction`, while one is built.
    std::optional<Entity> junction;
};

/// How something is put down (ABI 1.64, `Component::place_cast`).
struct PlaceRules {
    /// It stands along the surface, not upright.
    bool align = false;
    /// What is not seen: the thing being placed.
    Entity exclude{};
    /// The collision layers it may stand on.
    std::uint32_t layers = ACKEE_LAYERS_ALL;
    /// How far the player points.
    float max_distance = 1000.0f;
    /// Metres between the grid's lines along each axis, free along one at 0.
    Vec3 grid{};
    /// Where lines cross.
    Vec3 grid_origin{};
    /// How it is turned about its up, in radians, rounded to whole `yaw_step`s where that is not 0.
    float yaw = 0.0f;
    float yaw_step = 0.0f;
    /// Half the size of the box it takes up, which stands on its origin; not checked at zero.
    Vec3 half_extents{};
    /// Metres it stands off the surface.
    float offset = 0.0f;
    /// The steepest surface it takes, in radians; any at 0.
    float max_slope = 0.0f;
    /// How near a snap point draws it there; none do at 0.
    float snap_radius = 0.0f;
    /// The kinds of snap point that do.
    std::uint32_t snap_kinds = 0xFFFFFFFFu;
};

/// Where something would stand (ABI 1.64, `Component::place_cast`).
struct Placement {
    Transform transform;
    /// The surface's normal there, and how steep it is in radians.
    Vec3 normal;
    float slope = 0.0f;
    /// What it would stand on.
    Entity surface{};
    /// Whose snap point it is on, and which.
    std::optional<Entity> snapped;
    std::uint32_t snap_index = 0;
    bool on_grid = false;
    /// A solid collider stands where it would.
    bool blocked = false;
    bool too_steep = false;
    /// It is outside `Component::world_bounds`.
    bool out_of_bounds = false;

    /// Nothing stands against it.
    [[nodiscard]] bool allowed() const { return !(blocked || too_steep || out_of_bounds); }
};

/// A place on an entity that others snap to (ABI 1.64), in its own space.
struct SnapPoint {
    Vec3 position{};
    /// The way out of the entity there: what snaps to it faces that way.
    Vec3 direction{0.0f, 0.0f, -1.0f};
    /// Bits with the game's own meaning.
    std::uint32_t kinds = 1;
};

/// What a gate is like (ABI 1.64, `Component::gate_set`).
struct GateProfile {
    /// Half the size of its box. Its forward is the entity's, -Z.
    Vec3 half_extents{5.0f, 3.0f, 0.5f};
    /// The gates that belong together, as the game numbers them.
    std::uint32_t group = 0;
    /// Its place among them; gates of the same place are ways round each other.
    std::uint32_t order = 0;
    /// Passes count only along its forward.
    bool one_way = false;
    /// The collision layers of the bodies it notes.
    std::uint32_t layers = ACKEE_LAYERS_ALL;
};

/// How far an entity has come through a group of gates (ABI 1.64, `Component::gate_progress`).
struct GateProgress {
    /// The order of the gate that comes next.
    std::uint32_t next = 0;
    /// Gates passed in order, all rounds together.
    std::uint32_t passed = 0;
    /// Times it came back to the first gate by way of all the others.
    std::uint32_t rounds = 0;
    /// Gates passed out of order.
    std::uint32_t out_of_order = 0;
    /// When it began this round and passed its last gate in order, in seconds of fixed steps.
    double round_started = 0.0;
    double last_seconds = 0.0;
    /// Seconds its last round and its quickest took, once it has made one.
    std::optional<float> last_round;
    std::optional<float> best_round;
};

/// An upright box: half its size, and its middle (ABI 1.64).
struct Volume {
    Vec3 half_extents;
    Vec3 center;
};
/// The box between two corners a player clicked, `height` metres high over the lower of them: a
/// volume drawn on the ground.
[[nodiscard]] inline Volume volume_between(Vec3 a, Vec3 b, float height) {
    const Vec3 half{std::abs(a.x - b.x) * 0.5f, height * 0.5f, std::abs(a.z - b.z) * 0.5f};
    return Volume{half, Vec3{std::min(a.x, b.x) + half.x, std::min(a.y, b.y) + half.y,
                             std::min(a.z, b.z) + half.z}};
}

/// What a package says of itself (ABI 1.64, `Component::content_save`).
struct ContentInfo {
    std::string title;
    /// What the game calls this sort of content.
    std::string kind;
    /// The content's own version, as its maker counts it.
    std::string version;
    std::string author;
    std::string description;
    friend bool operator==(const ContentInfo&, const ContentInfo&) = default;
};

/// What `Component::content_validate` found (ABI 1.64): everything wrong, or why it could not say.
struct ContentCheck {
    std::vector<std::string> problems;
    std::optional<std::string> error;
    /// It may be used.
    [[nodiscard]] bool sound() const { return !error && problems.empty(); }
};

/// Who sees an item of the Workshop (ABI 1.64).
enum class Visibility : std::uint32_t {
    Public = ACKEE_WORKSHOP_PUBLIC,
    Friends = ACKEE_WORKSHOP_FRIENDS,
    Private = ACKEE_WORKSHOP_PRIVATE,
};

/// How publishing goes (ABI 1.64, `Component::workshop_status`).
struct Publishing {
    /// `ACKEE_WORKSHOP_IDLE` to `ACKEE_WORKSHOP_NEEDS_AGREEMENT`.
    std::uint32_t state = ACKEE_WORKSHOP_IDLE;
    /// The item, once it has a number.
    std::uint64_t item = 0;
    std::uint64_t bytes_sent = 0;
    std::uint64_t bytes = 0;
};

/// An item the player subscribes to (ABI 1.64, `Component::workshop_items`).
struct WorkshopItem {
    std::uint64_t item = 0;
    /// Its files are here: `name()` is in `Component::content_list`.
    bool installed = false;
    /// It, or a newer version, is being fetched.
    bool fetching = false;
    /// What its package is called.
    [[nodiscard]] std::string name() const { return "workshop-" + std::to_string(item); }
};

/// A lane's name (ABI 1.63). They are not used again, so one kept after its lane has gone names
/// nothing.
struct LaneId {
    std::uint32_t id = 0;
    friend bool operator==(const LaneId&, const LaneId&) = default;
    friend auto operator<=>(const LaneId&, const LaneId&) = default;
};

/// A timetable's number (ABI 1.63, `Component::timetable_add`).
struct Timetable {
    std::uint32_t number = 0;
    friend bool operator==(const Timetable&, const Timetable&) = default;
};

/// A place on a lane (ABI 1.63).
struct LanePlace {
    LaneId lane;
    /// Metres from the lane's start.
    float distance = 0.0f;
    friend bool operator==(const LanePlace&, const LanePlace&) = default;
};

/// What a lane is like (ABI 1.63, `Component::lane_add`).
struct LaneProfile {
    /// Who may use it, as bits with the game's own meaning.
    std::uint32_t kinds = 1;
    float width = 3.5f;
    /// Metres a second drivers keep to.
    float speed = 14.0f;
    /// Who goes first where lanes cross: the greater.
    std::int32_t priority = 0;
};

/// The lanes of a road (ABI 1.63, `Component::lanes_from_road`).
struct RoadLanes {
    /// Lanes the way the road was built, and the other way; 8 of each at most.
    std::uint32_t forward = 1;
    std::uint32_t backward = 1;
    /// Metres between the two directions.
    float median = 0.0f;
    /// Traffic keeps to the left of the road.
    bool keep_left = false;
    LaneProfile lane;
};

/// A lane at a place along it (ABI 1.63, `Component::lane_state`).
struct LaneState {
    Vec3 position;
    /// The way it goes there.
    Vec3 heading;
    float length = 0.0f;
    float width = 0.0f;
    float speed = 0.0f;
    /// How full it is, 0 to 1.
    float busy = 0.0f;
    std::uint32_t kinds = 0;
    /// Drivers may enter it.
    bool open = false;
    /// It is a way over a junction.
    bool connector = false;
};

/// The quickest way between two places (ABI 1.63, `Component::route_find`).
struct Route {
    /// The lanes in the order they are driven.
    std::vector<LaneId> lanes;
    float seconds = 0.0f;
};

/// How a driver drives (ABI 1.63, `Component::traffic_driver_add`).
struct DriverProfile {
    /// Which lanes it may use.
    std::uint32_t kinds = 1;
    float length = 4.5f;
    /// How high the entity stands over the lane, in metres.
    float height = 0.0f;
    /// A share of each lane's speed it drives at.
    float pace = 1.0f;
    /// Metres a second squared it speeds up by, and slows comfortably by.
    float acceleration = 1.8f;
    float braking = 2.5f;
    /// Seconds it keeps behind the one in front, and metres between them when they stand.
    float headway = 1.2f;
    float gap = 2.0f;
    /// Once it has arrived it is out of others' way, as if parked.
    bool pulls_over = false;
    /// What the ways it wanders are picked by.
    std::uint32_t seed = 0;
};

/// A stop of a timetable (ABI 1.63, `Component::timetable_add`).
struct TrafficStop {
    LanePlace place;
    /// The least seconds a driver stands there.
    float dwell = 0.0f;
};

/// A rectangle of ground (ABI 1.62, `Component::terrain_buildable`).
struct GroundArea {
    /// Its middle; `y` is not read.
    Vec3 center;
    /// Metres along its own X and Z.
    Vec2 size;
    /// Its turn about Y, in radians.
    float yaw = 0.0f;
    /// The steepest that is not too steep, in radians: 15 degrees.
    float max_slope = 0.2617994f;
    /// How high over its highest ground it must be clear of `blockers`; not looked at when 0.
    float clearance = 3.0f;
    LayerMask blockers = LayerMask{0xffffffffu};
    /// A thing that does not block it, such as the one being placed.
    std::optional<Entity> ignore = std::nullopt;
};

/// What `Component::terrain_buildable` found (ABI 1.62).
struct GroundReport {
    bool off_terrain = false;
    bool too_steep = false;
    bool under_water = false;
    bool over_hole = false;
    bool out_of_bounds = false;
    /// Something that stands in it.
    std::optional<Entity> blocked_by;
    /// World heights of its ground.
    float lowest = 0.0f;
    float highest = 0.0f;
    float mean = 0.0f;
    /// Its steepest, in radians.
    float slope = 0.0f;

    /// Nothing stands against building on it.
    [[nodiscard]] bool is_clear() const {
        return !(off_terrain || too_steep || under_water || over_hole || out_of_bounds || blocked_by);
    }
};

/// Where a heightmap goes (ABI 1.62, `Component::terrain_import_heightmap`).
struct HeightmapPlacement {
    /// Its middle. `y` is the height ground at the image's sea level gets.
    Vec3 center;
    /// Metres it covers along X and Z.
    Vec2 size;
    /// Metres from the image's darkest to its brightest.
    float scale = 1.0f;
    /// The value, 0 (darkest) to 1 (brightest), that is sea level.
    float sea_level = 0.0f;
    /// Metres at its edge over which it eases into the ground that is there.
    float falloff = 0.0f;
    TerrainClear clear = TerrainClear::None;
    /// A RAW file's width and height; square when 0.
    std::uint32_t raw_width = 0;
    std::uint32_t raw_height = 0;
    /// The values of a float image that are darkest and brightest.
    float range_low = 0.0f;
    float range_high = 1.0f;
};

/// A grid of a game's values over the world (ABI 1.62, `Component::overlay_set`).
struct OverlayGrid {
    /// Cells along X and Z.
    std::uint32_t columns = 0;
    std::uint32_t rows = 0;
    /// The corner with the least X and Z; `y` is not read.
    Vec3 origin;
    /// Metres along a cell's side.
    float cell = 1.0f;
    /// A value to a cell, along X and then Z; not a number for a cell left as it is.
    std::span<const float> values;
    /// The colours from `low` to `high`, evenly spaced, 1 to 64 of them.
    std::span<const Color> colors;
    float low = 0.0f;
    float high = 1.0f;
    /// Blend values between cells.
    bool smooth = false;
    /// The world heights it tints between, such as a layer of pipes seen with `terrain_set_xray`;
    /// all heights when they are equal.
    float bottom = 0.0f;
    float top = 0.0f;
};

/// A circular sculpt of the ground (ABI 1.55, `Component::terrain_sculpt`).
struct Sculpt {
    SculptTool tool = SculptTool::Raise;
    /// The circle's centre in the world; its `y` is not read.
    Vec3 center{};
    /// Metres to the circle's edge.
    float radius = 8.0f;
    /// The part of the radius (0 to 1) at full strength; beyond it the effect eases out.
    float hardness = 0.5f;
    /// Metres for raise, lower and noise; 0 to 1 for smooth and flatten.
    float amount = 1.0f;
    /// Flatten's height, in the world.
    float target_height = 0.0f;
    /// Noise's feature size in metres.
    float noise_size = 8.0f;
    std::uint32_t seed = 0;
    TerrainClear clear = TerrainClear::None;
};

/// A material made from numbers (ABI 1.54, `Component::create_material`): lit, and blended
/// where `base_color`'s alpha is below 1.
struct RuntimeMaterial {
    Color base_color{1.0f, 1.0f, 1.0f, 1.0f};
    float roughness = 0.5f;
    float metallic = 0.0f;
    Vec3 emissive{};
    /// An sRGB image relative to the asset directory, tiled by `uv_scale`; empty for none.
    std::string texture;
    Vec2 uv_scale{1.0f, 1.0f};
    bool double_sided = false;
    bool cast_shadows = true;
};

/// What a graph's first motion-matching node chose on its last tick (ABI 1.51,
/// `Component::motion_match_state`).
struct MatchState {
    /// The clip it plays after the tick, and seconds into it.
    std::string clip;
    float time = 0.0f;
    /// The cheapest candidate's cost on a tick it searched; 0 on one it did not.
    float cost = 0.0f;
    /// Whether it searched this tick, and whether it switched to what it found.
    bool searched = false;
    bool switched = false;

    friend bool operator==(const MatchState&, const MatchState&) = default;
};

/// A cell of a point graph's grid (ABI 1.51, `Component::request_procedural_cells`).
struct CellXZ {
    std::int32_t x = 0;
    std::int32_t z = 0;

    friend bool operator==(const CellXZ&, const CellXZ&) = default;
};

/// A cell a runtime procedural volume holds and the hash of what it made (ABI 1.51,
/// `Component::procedural_cells`), the same on every machine.
struct ProceduralCell {
    CellXZ cell{};
    std::uint64_t hash = 0;

    friend bool operator==(const ProceduralCell&, const ProceduralCell&) = default;
};

/// A field of a spawned prefab's gameplay component, set as it is added (ABI 1.51,
/// `Component::spawn_prefab_with`): the component's type (`Type` or `module.Type`), the field
/// and a value of the field's own type. Text values borrow the caller's bytes for the call.
struct FieldOverride {
    std::string_view component;
    std::string_view field;
    AckeeValue value{};

    template <class T>
        requires detail::FunctionValue<std::remove_cvref_t<T>>
    FieldOverride(std::string_view component_, std::string_view field_, const T& value_)
        : component(component_),
          field(field_),
          value(detail::ValueTraits<std::remove_cvref_t<T>>::to_value(value_)) {}
};

/// A cinematic rig's keyable numbers (ABI 1.51, `Component::set_cine_camera`), the `CineCamera`
/// fields a sequence keys.
enum class CineControl : std::uint32_t {
    /// Where along its rail the camera is, 0 to 1 (`rail_position`).
    Rail = ACKEE_CINE_RAIL,
    /// The crane's turn about the vertical, degrees (`crane_yaw`).
    CraneYaw = ACKEE_CINE_CRANE_YAW,
    /// The crane's lift, degrees above the horizontal (`crane_lift`).
    CraneLift = ACKEE_CINE_CRANE_LIFT,
    /// The crane's arm, metres (`crane_arm`).
    CraneArm = ACKEE_CINE_CRANE_ARM,
    /// Metres added to the focus distance (`focus_offset`).
    FocusOffset = ACKEE_CINE_FOCUS_OFFSET,
    /// The handheld shake's scale, 1 as rigged (`shake_scale`).
    Shake = ACKEE_CINE_SHAKE,
};

/// A layout the engine holds (ABI 1.51, `Component::open_layout`); 0 is none.
struct LayoutHandle {
    std::uint32_t handle = 0;
    explicit operator bool() const { return handle != 0; }
    bool operator==(const LayoutHandle&) const = default;
};

/// The driver technology behind a window's low latency mode (ABI 1.51,
/// `Component::low_latency_technology`).
enum class LatencyTechnology : std::uint32_t {
    /// NVIDIA Reflex.
    NvidiaReflex = ACKEE_LATENCY_TECH_NVIDIA_REFLEX,
};

/// A latency technology's name as its owner writes it, for a settings menu's label (ABI 1.51).
[[nodiscard]] constexpr std::string_view latency_technology_name(LatencyTechnology technology) noexcept {
    switch (technology) {
    case LatencyTechnology::NvidiaReflex:
        return "NVIDIA Reflex";
    }
    return {};
}

/// What a game asks of the low latency mode (ABI 1.51, `Component::set_low_latency`).
enum class LowLatencyMode : std::uint32_t {
    /// The driver does not pace frames.
    Off = ACKEE_LOW_LATENCY_OFF,
    /// The driver starts each frame just in time for the GPU.
    On = ACKEE_LOW_LATENCY_ON,
    /// As `On`, and the GPU keeps its clocks up while it waits for a CPU-bound game, at some cost
    /// in power.
    Boost = ACKEE_LOW_LATENCY_BOOST,
};

/// The GPU driver's own latency figures, each the mean of the frames it timed whole, in
/// milliseconds (ABI 1.51, `LatencyReport::driver`).
struct DriverLatency {
    /// How many frames the figures are the mean of.
    std::uint32_t frames = 0;
    /// From the simulation's start to the GPU finishing the frame: the whole of what the game and
    /// the GPU add to latency.
    float total_ms = 0.0f;
    /// From the simulation's start to the driver handing the frame on: the game's share.
    float game_ms = 0.0f;
    /// From the frame entering the operating system's render queue to the GPU finishing it: the
    /// queue's and the GPU's share.
    float render_ms = 0.0f;
    float simulation_ms = 0.0f;
    float render_submit_ms = 0.0f;
    float present_ms = 0.0f;
    float driver_ms = 0.0f;
    float os_render_queue_ms = 0.0f;
    float gpu_render_ms = 0.0f;

    friend bool operator==(const DriverLatency&, const DriverLatency&) = default;
};

/// The window's latest latency figures, in milliseconds (ABI 1.51, `Component::latency_report`).
struct LatencyReport {
    /// The newest frame whose real present returned, as the engine numbers frames.
    std::uint64_t frame = 0;
    /// The engine's own measure: from a frame's input being read to the present of its real frame
    /// returning, smoothed.
    float input_to_present_ms = 0.0f;
    /// The driver's figures, once it has reported any; empty where there is no technology and
    /// while the mode's report is not filled yet.
    std::optional<DriverLatency> driver;

    friend bool operator==(const LatencyReport&, const LatencyReport&) = default;
};

/// What kind of value a data-table cell holds (ABI 1.37).
enum class CellKind : std::uint32_t {
    Int = ACKEE_CELL_INT,
    Float = ACKEE_CELL_FLOAT,
    Bool = ACKEE_CELL_BOOL,
    Text = ACKEE_CELL_TEXT,
};

/// A data-table cell (ABI 1.37). A number is in both `whole` and `number`; a bool is 1 or 0 in
/// both; text (or an asset path) is in `text`.
struct TableCell {
    CellKind kind = CellKind::Int;
    std::int64_t whole = 0;
    double number = 0.0;
    std::string text;
};

/// A free smart-object slot (ABI 1.37).
struct SmartSlot {
    Entity object{};
    std::uint32_t slot = 0;
    /// Where its user stands, in the world.
    Vec3 position{};
    /// Which way they face: degrees about +Y in the world.
    float yaw = 0.0f;
    /// From the point asked about.
    float distance = 0.0f;
};

/// A point an environment query found, and its score (ABI 1.31).
struct QueryItem {
    Vec3 position;
    float score = 0.0f;
};

/// What a vehicle is asked to do (ABI 1.32).
struct VehicleInput {
    /// -1 to 1: forward drives; backward brakes while rolling forward, then reverses.
    float throttle = 0.0f;
    /// 0 to 1.
    float brake = 0.0f;
    /// -1 (left) to 1 (right).
    float steer = 0.0f;
    bool handbrake = false;
};

/// A vehicle as its last physics step left it (ABI 1.32).
struct VehicleState {
    /// 1 and up forward, -1 reverse, 0 neutral.
    std::int32_t gear = 0;
    float rpm = 0.0f;
    /// Metres a second along the chassis's forward.
    float speed = 0.0f;
    /// Radians, right positive.
    float steer = 0.0f;
    std::uint32_t wheel_count = 0;
    std::uint32_t wheels_on_ground = 0;
};

/// One wheel of a vehicle: where to draw it, and how it grips (ABI 1.32).
struct VehicleWheel {
    Vec3 position;
    Quat rotation;
    float suspension_length = 0.0f;
    float slip = 0.0f;
    float load = 0.0f;
    bool contact = false;
    bool sliding = false;
};

/// Where an added scene is (ABI 1.29).
enum class AddedScene : std::uint32_t {
    /// Not added: never, removed, or its file did not load.
    None = ACKEE_SCENE_NONE,
    /// Its entities arrive at the end of the frame.
    Pending = ACKEE_SCENE_PENDING,
    /// Its entities are in the world.
    Loaded = ACKEE_SCENE_LOADED,
};

/// How a positional sound fades between its minimum and maximum distances (ABI 1.22).
enum class Rolloff : std::uint32_t {
    /// The inverse-distance law of a real point source, eased to reach silence at the maximum.
    Inverse = ACKEE_ROLLOFF_INVERSE,
    /// Full volume at the minimum, falling in a straight line to silence at the maximum.
    Linear = ACKEE_ROLLOFF_LINEAR,
    /// Falling evenly in decibels, 0 dB at the minimum to -60 dB at the maximum, then silence
    /// (ABI 1.51; an older engine hears it as `Inverse`).
    Logarithmic = ACKEE_ROLLOFF_LOGARITHMIC,
};

/// The rolloff that falls as the project's attenuation curve number `curve` draws (ABI 1.51,
/// `Component::find_audio_curve` finds it by name; an older engine hears it as `Inverse`).
[[nodiscard]] constexpr Rolloff rolloff_curve(std::uint8_t curve) noexcept {
    return static_cast<Rolloff>(ACKEE_ROLLOFF_CURVE_BASE + curve);
}

/// How a positional sound is heard (ABI 1.22): from the active camera, panned by which side of
/// it the sound is on and quieter with distance. The defaults are a footstep's or a gunshot's.
struct Spatial {
    /// Metres within which it is at full volume.
    float min_distance = 1.0f;
    /// Metres beyond which it is silent.
    float max_distance = 50.0f;
    Rolloff rolloff = Rolloff::Inverse;
    /// The bus it plays on, whose volume and reverb it takes.
    Bus bus = Bus::Sfx;
    /// Loop until stopped, rather than play once.
    bool looping = false;

    /// Heard from `min_distance` to `max_distance`, with the other settings the defaults.
    [[nodiscard]] static Spatial range(float min_distance, float max_distance) {
        Spatial spatial;
        spatial.min_distance = min_distance;
        spatial.max_distance = max_distance;
        return spatial;
    }
    /// The same settings, looping.
    [[nodiscard]] Spatial looped() const {
        Spatial spatial = *this;
        spatial.looping = true;
        return spatial;
    }

    friend bool operator==(const Spatial&, const Spatial&) = default;
};

/// One of the three bands of a bus's or a sound's equaliser (ABI 1.49).
enum class EqBand : std::uint32_t {
    LowShelf = ACKEE_EQ_LOW_SHELF,
    Peak = ACKEE_EQ_PEAK,
    HighShelf = ACKEE_EQ_HIGH_SHELF,
};

/// Which way the mouse wheel turned, for a binding (ABI 1.49).
enum class Wheel : std::uint32_t {
    /// Away from the player.
    Up = ACKEE_WHEEL_UP,
    Down = ACKEE_WHEEL_DOWN,
    /// A tilting wheel's or a touchpad's sideways scroll.
    Left = ACKEE_WHEEL_LEFT,
    Right = ACKEE_WHEEL_RIGHT,
};

/// One binding of an input action (ABI 1.49), as the Rust SDK's `InputBinding`: made with
/// `key`, `mouse`, `wheel`, `pad_button` or `pad_axis`. A key the input map binds that the ABI
/// has no code for reads back as a key with `ACKEE_KEY_UNKNOWN` (`other_key()`), and cannot be
/// set.
struct InputBinding {
    enum class Kind : std::uint32_t {
        Key = ACKEE_BINDING_KEY,
        Mouse = ACKEE_BINDING_MOUSE,
        Wheel = ACKEE_BINDING_WHEEL,
        PadButton = ACKEE_BINDING_PAD_BUTTON,
        PadAxis = ACKEE_BINDING_PAD_AXIS,
    };
    Kind kind = Kind::Key;
    /// The key's, button's, wheel's or axis's ABI code.
    std::uint32_t code = ACKEE_KEY_UNKNOWN;
    /// A pad axis pushed towards -1 rather than +1.
    bool negative = false;
    /// How far a pad axis is pushed, 0 to 1; 0 for the rest.
    float threshold = 0.0f;

    [[nodiscard]] static constexpr InputBinding key(Key key) { return {Kind::Key, static_cast<std::uint32_t>(key)}; }
    [[nodiscard]] static constexpr InputBinding other_key() { return {Kind::Key, ACKEE_KEY_UNKNOWN}; }
    [[nodiscard]] static constexpr InputBinding mouse(MouseButton button) {
        return {Kind::Mouse, static_cast<std::uint32_t>(button)};
    }
    [[nodiscard]] static constexpr InputBinding wheel(Wheel wheel) {
        return {Kind::Wheel, static_cast<std::uint32_t>(wheel)};
    }
    [[nodiscard]] static constexpr InputBinding pad_button(PadButton button) {
        return {Kind::PadButton, static_cast<std::uint32_t>(button)};
    }
    [[nodiscard]] static constexpr InputBinding pad_axis(PadAxis axis, bool negative, float threshold) {
        return {Kind::PadAxis, static_cast<std::uint32_t>(axis), negative, threshold};
    }
    /// As the ABI carries it.
    [[nodiscard]] constexpr AckeeBinding raw() const {
        const bool axis = kind == Kind::PadAxis;
        const std::uint32_t direction = axis && negative ? ACKEE_AXIS_NEGATIVE : ACKEE_AXIS_POSITIVE;
        return AckeeBinding{static_cast<std::uint32_t>(kind), code, direction, axis ? threshold : 0.0f};
    }
    /// From the ABI's; none for one this SDK does not know.
    [[nodiscard]] static constexpr std::optional<InputBinding> from_raw(const AckeeBinding& raw) {
        switch (raw.kind) {
        case ACKEE_BINDING_KEY:
            return InputBinding{Kind::Key,
                                raw.code >= ACKEE_KEY_A && raw.code <= ACKEE_KEY_DELETE ? raw.code : ACKEE_KEY_UNKNOWN};
        case ACKEE_BINDING_MOUSE:
            if (raw.code < ACKEE_MOUSE_LEFT || raw.code > ACKEE_MOUSE_MIDDLE) {
                return std::nullopt;
            }
            return InputBinding{Kind::Mouse, raw.code};
        case ACKEE_BINDING_WHEEL:
            if (raw.code > ACKEE_WHEEL_RIGHT) {
                return std::nullopt;
            }
            return InputBinding{Kind::Wheel, raw.code};
        case ACKEE_BINDING_PAD_BUTTON:
            if (raw.code > ACKEE_PAD_BUTTON_DPAD_RIGHT) {
                return std::nullopt;
            }
            return InputBinding{Kind::PadButton, raw.code};
        case ACKEE_BINDING_PAD_AXIS:
            if (raw.code > ACKEE_PAD_AXIS_RIGHT_TRIGGER) {
                return std::nullopt;
            }
            return InputBinding{Kind::PadAxis, raw.code, raw.direction == ACKEE_AXIS_NEGATIVE, raw.threshold};
        default:
            return std::nullopt;
        }
    }
    friend bool operator==(const InputBinding&, const InputBinding&) = default;
};

/// What a widget is to a screen reader (ABI 1.49), for `Component::ui_accessible`.
enum class AccessRole : std::uint32_t {
    /// Text that is read and not used.
    Label = ACKEE_ROLE_LABEL,
    Button = ACKEE_ROLE_BUTTON,
    /// A switch, on or off (a check box).
    Toggle = ACKEE_ROLE_TOGGLE,
    Slider = ACKEE_ROLE_SLIDER,
    ListItem = ACKEE_ROLE_LIST_ITEM,
    Tab = ACKEE_ROLE_TAB,
    TextField = ACKEE_ROLE_TEXT_FIELD,
    /// A choice stepped through one option at a time (a combo box).
    Cycle = ACKEE_ROLE_CYCLE,
};

/// A crowd's distance bands (ABI 1.49), in metres from the camera.
struct CrowdBands {
    /// Within it members play every baked frame. (Not `near`, which Windows' headers take.)
    float near_distance = 0.0f;
    /// Within it every second frame, past it every fourth; at least `near_distance`.
    float mid_distance = 0.0f;
    /// Past it nobody is drawn; 0 for never.
    float cull_distance = 0.0f;
    friend bool operator==(const CrowdBands&, const CrowdBands&) = default;
};

/// An entity's impostor (ABI 1.49), as a scene's `impostor` section gives one; the defaults are
/// the section's.
struct Impostor {
    /// Metres from the camera past which the impostor is drawn.
    float distance = 60.0f;
    /// Metres over which the model dithers out as the impostor dithers in.
    float fade = 6.0f;
    /// Views across the octahedron's side.
    std::uint32_t frames = 8;
    /// Texels across each view.
    std::uint32_t resolution = 128;
    /// Views from above only (things standing on the ground), or from every side.
    bool hemisphere = true;
    /// Whether the impostor casts shadows past its distance.
    bool shadows = true;
    friend bool operator==(const Impostor&, const Impostor&) = default;
};

/// One agent of a walking crowd (ABI 1.48), relative to the crowd's entity.
struct CrowdAgent {
    Vec3 position{};
    /// Metres per second.
    Vec3 velocity{};
    Vec3 goal{};
    /// Whether it has arrived at its goal.
    bool arrived = false;
    /// How far it is from the camera, which sets how often it steers: 0 near, 1 mid, 2 far.
    std::uint32_t band = 0;
    friend bool operator==(const CrowdAgent&, const CrowdAgent&) = default;
};

/// What an observer watches (ABI 1.47), for `Component::observe`: a component added to an entity
/// that did not have it, changed on one that did, or about to be removed (or its entity
/// despawned); or an event triggered on an entity (`Component::trigger_event`).
enum class Observe : std::uint32_t {
    added = ACKEE_OBSERVE_ADDED,
    changed = ACKEE_OBSERVE_CHANGED,
    removed = ACKEE_OBSERVE_REMOVED,
    event = ACKEE_OBSERVE_EVENT,
};

/// A synth playing (ABI 1.45), from `Component::play_synth`; 0 is none.
struct SynthHandle {
    std::uint32_t handle = 0;
    explicit operator bool() const { return handle != 0; }
    bool operator==(const SynthHandle&) const = default;
};

/// One member of a crowd (ABI 1.44).
struct CrowdMember {
    /// Relative to the crowd's entity.
    Vec3 position{};
    /// About +Y, radians.
    float yaw = 0.0f;
    float scale = 1.0f;
    /// Index into the crowd's clips, in the order its `*.vat.ron` lists them.
    std::uint32_t clip = 0;
    /// Seconds into the clip.
    float time = 0.0f;
    /// 1 at the clip's own rate.
    float speed = 1.0f;
    friend bool operator==(const CrowdMember&, const CrowdMember&) = default;
};

/// How broken a destructible is (ABI 1.43).
struct DestructibleState {
    std::uint32_t pieces = 0;
    /// Pieces no longer on the original body.
    std::uint32_t pieces_off = 0;
    std::uint32_t connections = 0;
    std::uint32_t broken = 0;
    friend bool operator==(const DestructibleState&, const DestructibleState&) = default;
};

/// When the microphone sends (ABI 1.42).
enum class TalkMode : std::uint32_t {
    /// While the voice is louder than a threshold, and a moment after.
    VoiceActivity = ACKEE_TALK_VOICE_ACTIVITY,
    /// While push-to-talk is held.
    PushToTalk = ACKEE_TALK_PUSH_TO_TALK,
    /// Never.
    Off = ACKEE_TALK_OFF,
};

/// Something that happened to a connection this frame (ABI 1.42).
struct ConnectionEvent {
    enum class Kind : std::uint32_t {
        /// On a server: a client's connection dropped; its seat is kept for it to rejoin.
        Away = ACKEE_CONNECTION_AWAY,
        /// A client came back to its seat under a new id (`client` was its id, `new_client` is).
        Rejoined = ACKEE_CONNECTION_REJOINED,
        /// On a client: the server was lost, and it is trying to get back.
        Lost = ACKEE_CONNECTION_LOST,
        /// On a client: the host left; it is going to the client taking over (`client`).
        HostLeft = ACKEE_CONNECTION_HOST_LEFT,
        /// The listen server's host left and this machine took over.
        BecameHost = ACKEE_CONNECTION_BECAME_HOST,
    };
    Kind kind = Kind::Away;
    std::uint32_t client = 0;
    std::uint32_t new_client = 0;
    friend bool operator==(const ConnectionEvent&, const ConnectionEvent&) = default;
};

/// A local player's device (ABI 1.41).
struct PlayerInfo {
    /// Their pad, or none for the keyboard and mouse.
    std::optional<Pad> pad;
    /// Their pad's family, while it is there.
    std::optional<PadFamily> family;
    /// Their pad went and has not come back.
    bool lost = false;
};

/// Something that happened to the local players this frame (ABI 1.41).
struct PlayerEvent {
    enum class Kind : std::uint32_t {
        Joined = ACKEE_PLAYER_JOINED,
        Lost = ACKEE_PLAYER_LOST,
        Returned = ACKEE_PLAYER_RETURNED,
        /// A player was removed; those after them moved down one.
        Left = ACKEE_PLAYER_LEFT,
    };
    Kind kind = Kind::Joined;
    std::uint32_t player = 0;
    friend bool operator==(const PlayerEvent&, const PlayerEvent&) = default;
};

/// What a pad has beyond buttons, sticks and rumble (ABI 1.41).
struct PadCapabilities {
    bool motion = false;
    bool adaptive_triggers = false;
    bool hd_haptics = false;
    friend bool operator==(const PadCapabilities&, const PadCapabilities&) = default;
};

/// A pad's motion sensors, in the pad's frame: x right, y up, z towards the player.
struct PadMotion {
    /// Radians a second.
    Vec3 gyro;
    /// Metres a second squared, gravity included.
    Vec3 accel;
};

/// How an adaptive trigger pushes back (ABI 1.41). Positions and strengths run 0 to 1.
struct TriggerEffect {
    enum class Kind : std::uint32_t {
        Off = ACKEE_TRIGGER_OFF,
        /// Resists from `start` on.
        Feedback = ACKEE_TRIGGER_FEEDBACK,
        /// Resists between `start` and `end`, then gives: a weapon's trigger.
        Weapon = ACKEE_TRIGGER_WEAPON,
        /// Buzzes from `start` on, `frequency` times a second.
        Vibration = ACKEE_TRIGGER_VIBRATION,
    };
    Kind kind = Kind::Off;
    float start = 0.0f;
    float end = 0.0f;
    float strength = 0.0f;
    float frequency = 0.0f;
};

/// A font for `Component::ui_text_box` (ABI 1.22): from `Component::ui_font`, or the default
/// (Hack, with the project's fallback fonts after it).
struct Font {
    std::uint32_t id = ACKEE_FONT_DEFAULT;

    [[nodiscard]] static constexpr Font default_font() { return Font{}; }

    friend bool operator==(const Font&, const Font&) = default;
};

/// How far a preload got (ABI 1.23, `Component::asset_state`).
enum class AssetState : std::uint32_t {
    /// Nothing asked for it (or the host predates preloading).
    None = ACKEE_ASSET_NONE,
    /// Decoding on the engine's I/O workers.
    Loading = ACKEE_ASSET_LOADING,
    /// Decoded and in the engine's asset cache: spawning it loads nothing.
    Ready = ACKEE_ASSET_READY,
    /// It, or something it names, could not be read or decoded; the log says why.
    Failed = ACKEE_ASSET_FAILED,
};

/// Whether a preload is over, one way or the other.
[[nodiscard]] constexpr bool asset_done(AssetState state) noexcept {
    return state == AssetState::Ready || state == AssetState::Failed;
}

namespace detail {

/// Points on a unit circle, every 15 degrees: (cos, sin). The Rust SDK's table, literal for
/// literal, so a debug circle is the same lines in both languages.
inline constexpr std::array<std::array<float, 2>, 24> debug_circle{{
    {1.0f, 0.0f},
    {0.9659258f, 0.25881904f},
    {0.8660254f, 0.5f},
    {0.70710677f, 0.70710677f},
    {0.5f, 0.8660254f},
    {0.25881904f, 0.9659258f},
    {0.0f, 1.0f},
    {-0.25881904f, 0.9659258f},
    {-0.5f, 0.8660254f},
    {-0.70710677f, 0.70710677f},
    {-0.8660254f, 0.5f},
    {-0.9659258f, 0.25881904f},
    {-1.0f, 0.0f},
    {-0.9659258f, -0.25881904f},
    {-0.8660254f, -0.5f},
    {-0.70710677f, -0.70710677f},
    {-0.5f, -0.8660254f},
    {-0.25881904f, -0.9659258f},
    {0.0f, -1.0f},
    {0.25881904f, -0.9659258f},
    {0.5f, -0.8660254f},
    {0.70710677f, -0.70710677f},
    {0.8660254f, -0.5f},
    {0.9659258f, -0.25881904f},
}};

/// `a + b * s`, one operation at a time.
[[nodiscard]] inline Vec3 debug_add_scaled(Vec3 a, Vec3 b, float s) noexcept {
    ACKEE_EASE_NO_CONTRACT
    const float x = b.x * s;
    const float y = b.y * s;
    const float z = b.z * s;
    return Vec3{a.x + x, a.y + y, a.z + z};
}

[[nodiscard]] inline Vec3 debug_cross(Vec3 a, Vec3 b) noexcept {
    ACKEE_EASE_NO_CONTRACT
    const float x1 = a.y * b.z;
    const float x2 = a.z * b.y;
    const float y1 = a.z * b.x;
    const float y2 = a.x * b.z;
    const float z1 = a.x * b.y;
    const float z2 = a.y * b.x;
    return Vec3{x1 - x2, y1 - y2, z1 - z2};
}

/// `v` rotated by `q`, written out as the Rust SDK writes it: `v + 2w(q × v) + 2 q × (q × v)`.
[[nodiscard]] inline Vec3 debug_rotate(Quat q, Vec3 v) noexcept {
    ACKEE_EASE_NO_CONTRACT
    const Vec3 axis{q.x, q.y, q.z};
    const Vec3 c = debug_cross(axis, v);
    const Vec3 t{c.x * 2.0f, c.y * 2.0f, c.z * 2.0f};
    const Vec3 u = debug_cross(axis, t);
    const float wx = q.w * t.x;
    const float wy = q.w * t.y;
    const float wz = q.w * t.z;
    return Vec3{v.x + wx + u.x, v.y + wy + u.y, v.z + wz + u.z};
}

/// `v` scaled to length 1, or nothing for a vector too short to have a direction.
[[nodiscard]] inline std::optional<Vec3> debug_normalized(Vec3 v) noexcept {
    ACKEE_EASE_NO_CONTRACT
    const float xx = v.x * v.x;
    const float yy = v.y * v.y;
    const float zz = v.z * v.z;
    const float length = std::sqrt(xx + yy + zz);
    if (!(length > 1e-6f)) {
        return std::nullopt;
    }
    return Vec3{v.x / length, v.y / length, v.z / length};
}

/// Two unit vectors at right angles to the unit vector `dir` and to each other.
[[nodiscard]] inline std::array<Vec3, 2> debug_perpendiculars(Vec3 dir) noexcept {
    const Vec3 helper = std::fabs(dir.x) < 0.9f ? Vec3{1.0f, 0.0f, 0.0f} : Vec3{0.0f, 1.0f, 0.0f};
    const Vec3 u = debug_normalized(debug_cross(dir, helper)).value_or(Vec3{0.0f, 0.0f, 1.0f});
    const Vec3 v = debug_cross(dir, u);
    return {u, v};
}

/// A key's US name, as an engine older than ABI 1.22 has it: the letter or the digit.
[[nodiscard]] inline std::string us_key_label(std::uint32_t key) {
    if (key >= ACKEE_KEY_A && key <= ACKEE_KEY_Z) {
        return std::string(1, static_cast<char>('A' + (key - ACKEE_KEY_A)));
    }
    if (key >= ACKEE_KEY_DIGIT_0 && key <= ACKEE_KEY_DIGIT_9) {
        return std::string(1, static_cast<char>('0' + (key - ACKEE_KEY_DIGIT_0)));
    }
    return {};
}

} // namespace detail

/// A bus's reverb (ABI 1.19): how much, how long it rings, how dull its tail is and how late it
/// starts. The presets are the engine's own, number for number.
struct Reverb {
    /// Dry to wet, 0 to 1, at equal power. 0 is no reverb.
    float mix = 0.0f;
    /// The decay, 0 to 0.98: 0.55 rings about 0.35 s, 0.88 about 1.7 s.
    float feedback = 0.5f;
    /// How much faster the highs die, 0 to 1.
    float damping = 0.5f;
    /// Seconds before the reverb starts, 0 to 0.25.
    float pre_delay = 0.0f;

    /// No reverb.
    static constexpr Reverb off() { return {0.0f, 0.5f, 0.5f, 0.0f}; }
    /// A drift or a corridor: close walls, short and dull.
    static constexpr Reverb tunnel() { return {0.25f, 0.55f, 0.6f, 0.008f}; }
    /// A timbered room: a lift station, a landing.
    static constexpr Reverb station() { return {0.2f, 0.45f, 0.5f, 0.012f}; }
    /// A big room of rock: a stope, a hall.
    static constexpr Reverb stope() { return {0.35f, 0.75f, 0.4f, 0.025f}; }
    /// A small stone room with a high roof.
    static constexpr Reverb chapel() { return {0.4f, 0.85f, 0.5f, 0.02f}; }
    /// Far walls and a long, bright tail.
    static constexpr Reverb cavern() { return {0.45f, 0.88f, 0.3f, 0.045f}; }

    friend bool operator==(const Reverb&, const Reverb&) = default;
};

/// The reverb presets in the engine's order (and a scene's `preset` numbering): tunnel, station,
/// stope, chapel, cavern.
inline constexpr std::array<Reverb, 5> reverb_presets{Reverb::tunnel(), Reverb::station(),
                                                      Reverb::stope(), Reverb::chapel(),
                                                      Reverb::cavern()};

/// How the window covers the screen (ABI 1.20).
enum class WindowMode : std::uint32_t {
    /// A window with a title bar and borders, that can be moved and resized.
    Windowed = ACKEE_WINDOW_WINDOWED,
    /// A window with no title bar or borders, at a size, centred on its monitor.
    BorderlessWindow = ACKEE_WINDOW_BORDERLESS,
    /// A borderless window covering its monitor at the desktop's own display mode.
    BorderlessFullscreen = ACKEE_WINDOW_BORDERLESS_FULLSCREEN,
    /// The monitor switched to a display mode of the game's, the window covering it; borderless
    /// fullscreen where the platform refuses the mode.
    Fullscreen = ACKEE_WINDOW_FULLSCREEN,
};

/// One of a monitor's display modes (ABI 1.20).
struct DisplayMode {
    std::uint32_t width = 0;
    std::uint32_t height = 0;
    /// Refreshes a second, times a thousand: 59,940 is 59.94 Hz.
    std::uint32_t refresh_millihertz = 0;

    [[nodiscard]] float refresh_hz() const { return static_cast<float>(refresh_millihertz) / 1000.0f; }
    friend bool operator==(const DisplayMode&, const DisplayMode&) = default;
};

/// A monitor the window can be on (ABI 1.20).
struct Monitor {
    /// Its place in `monitors()`, which is how the other calls name it.
    std::uint32_t index = 0;
    /// The monitor's own name where the platform has it (`DELL U2720Q`), the display's
    /// otherwise.
    std::string name;
    /// Its top-left corner on the desktop and its size, in physical pixels.
    std::int32_t x = 0;
    std::int32_t y = 0;
    std::uint32_t width = 0;
    std::uint32_t height = 0;
    /// The desktop's refresh in millihertz; 0 where the platform does not say.
    std::uint32_t refresh_millihertz = 0;
    float scale_factor = 1.0f;
    bool primary = false;
    /// Whether the window is on it.
    bool has_window = false;
};

/// What the player is asked to share (ABI 1.21), each asked for separately.
enum class Sharing : std::uint32_t {
    /// Crash reports, sent to the game's crash service on the next start.
    CrashReports = ACKEE_CONSENT_CRASH_REPORTS,
    /// Anonymous telemetry: the machine, load times, frame times.
    Telemetry = ACKEE_CONSENT_TELEMETRY,
};

/// The player's answer (ABI 1.21).
enum class Consent {
    /// Not asked yet: nothing is sent.
    Unset,
    Granted,
    Refused,
};

/// How the window covers the screen now (ABI 1.20).
struct WindowState {
    WindowMode mode = WindowMode::Windowed;
    /// The monitor it is on, as a place in `monitors()`; empty where the platform cannot say.
    std::optional<std::uint32_t> monitor;
    /// The window's inside, in physical pixels.
    std::uint32_t width = 0;
    std::uint32_t height = 0;
    /// The refresh of the display mode in force on its monitor, in millihertz; 0 where not
    /// known.
    std::uint32_t refresh_millihertz = 0;
};

/// A named moment a clip passed over: the clip it belongs to and the moment's own name.
///
/// A character file names where they are (`events: {"Walk": [(time: 0.15, name: "Footstep")]}`),
/// the graph fires them as it passes them, and gameplay reads them back with
/// `Component::animation_events`.
struct AnimationEvent {
    /// The clip the moment belongs to, so that one handler can tell a walk's step from a run's.
    std::string clip;
    std::string name;

    friend bool operator==(const AnimationEvent&, const AnimationEvent&) = default;
};

// ----- Components --------------------------------------------------------------------------

class Component;
class TransformRef;

/// What a query term or a command names (ABI 1.52): specialized by `ACKEE_DATA` for each data
/// component, and in <ackee/data.hpp> for `TransformData`, `GlobalTransformData` and
/// `ParentData`. `name` is the component's name; `writable` whether a system may write it.
template <class T>
struct TermTraits;
/// Specialized by `ACKEE_RESOURCE` for each module resource.
template <class R>
struct ResourceTraits;
class Widgets;
struct WidgetInput;
// UI layouts (`layout.hpp`, Phase 82) draw through the component they are given.
namespace layout {
class Ui;
class Screens;
} // namespace layout

namespace detail {
struct ComponentAccess;
template <class F>
struct MemberFunction;
template <class C, class F>
const char* rpc_function_name(F function);
} // namespace detail

/// Base class for gameplay components, in the spirit of Unreal's UActorComponent and
/// Unity's MonoBehaviour. Engine access (transform, input, spawning, ...) is only
/// valid inside the callbacks.
class Component {
public:
    Component() = default;
    Component(const Component&) = delete;
    Component& operator=(const Component&) = delete;
    virtual ~Component() = default;

    /// Called once, on the first update after the component is added.
    virtual void on_begin_play() {}
    /// Called every frame.
    virtual void on_tick([[maybe_unused]] float delta_seconds) {}
    /// Called once per fixed simulation step (60 per second by default), before physics,
    /// with the step length in seconds. Starts after on_begin_play.
    virtual void on_fixed_tick([[maybe_unused]] float step_seconds) {}
    /// Called when the entity is despawned (if play had begun).
    virtual void on_end_play() {}
    /// On a client, after the server changed a property marked with `ackee::notify` (and after
    /// that property's own notify function), with the property's name (ABI 1.7).
    virtual void on_rep_notify([[maybe_unused]] std::string_view field) {}
    /// On a server, when a client has joined (ABI 1.7).
    virtual void on_client_connected([[maybe_unused]] std::uint32_t client_id) {}
    /// On a server, when a client has left (ABI 1.7).
    virtual void on_client_disconnected([[maybe_unused]] std::uint32_t client_id) {}

protected:
    // The widget kit (`widgets.hpp`) draws and reads input through the component it is given.
    friend class Widgets;
    friend struct WidgetInput;
    friend class layout::Ui;
    friend class layout::Screens;

    [[nodiscard]] Entity entity() const { return Entity{context().entity}; }

    /// `e`'s data component `T` (ABI 1.52; `ACKEE_DATA`, or `TransformData`), valid until the
    /// callback returns or it next changes the world's shape; null for an entity without it. In
    /// a parallel tick, only this component's own entity.
    template <class T>
    [[nodiscard]] const T* data(Entity e) const {
        return static_cast<const T*>(data_pointer(TermTraits<T>::name, e, false));
    }
    /// `data` for writing: stamps the component changed, which the next system's `Changed<T>`
    /// sees.
    template <class T>
    [[nodiscard]] T* data_mut(Entity e) {
        static_assert(TermTraits<T>::writable, "this engine component is read only");
        return static_cast<T*>(data_pointer(TermTraits<T>::name, e, true));
    }
    /// Queues inserting (or replacing) a data component on `e`, applied at the end of the
    /// update as despawns are.
    template <class T>
    bool insert_data(Entity e, const T& value) {
        if (api().abi_minor < ACKEE_DATA_SYSTEMS_MINOR) {
            return false;
        }
        return api().command_insert(context().host, e.raw(), data_handle(TermTraits<T>::name), &value);
    }
    /// Queues removing the data component `T` from `e`, applied at the end of the update.
    template <class T>
    bool remove_data(Entity e) {
        if (api().abi_minor < ACKEE_DATA_SYSTEMS_MINOR) {
            return false;
        }
        return api().command_remove(context().host, e.raw(), data_handle(TermTraits<T>::name));
    }
    /// A module resource (`ACKEE_RESOURCE`), valid until the callback returns; null when it has
    /// no value. Refused in a parallel tick.
    template <class R>
    [[nodiscard]] const R* resource() const {
        return static_cast<const R*>(resource_pointer(ResourceTraits<R>::name, false));
    }
    template <class R>
    [[nodiscard]] R* resource_mut() {
        return static_cast<R*>(resource_pointer(ResourceTraits<R>::name, true));
    }

    /// Seconds since the game started.
    [[nodiscard]] double elapsed() const { return api().time_elapsed(context().host); }

    /// This entity's transform in world space. See get_local_transform() for the transform
    /// relative to its parent.
    [[nodiscard]] Transform get_transform() const { return get_transform(entity()).value_or(Transform{}); }
    [[nodiscard]] std::optional<Transform> get_transform(Entity e) const {
        AckeeTransform out{};
        if (api().get_transform(context().host, e.raw(), &out) != ACKEE_OK) {
            return std::nullopt;
        }
        return Transform::from_abi(out);
    }
    bool set_transform(const Transform& transform) { return set_transform(entity(), transform); }
    bool set_transform(Entity e, const Transform& transform) {
        const AckeeTransform raw = transform.to_abi();
        return api().set_transform(context().host, e.raw(), &raw) == ACKEE_OK;
    }
    /// Edits this entity's transform; the change is written back at the end of the statement:
    /// `transform().rotate_y(angle);` or `transform()->translation.y += 1.0f;`
    [[nodiscard]] TransformRef transform();

    [[nodiscard]] bool key_down(Key key) const {
        return api().key_down(context().host, static_cast<std::uint32_t>(key));
    }
    [[nodiscard]] bool key_pressed(Key key) const {
        return api().key_pressed(context().host, static_cast<std::uint32_t>(key));
    }

    Entity spawn() { return Entity{api().spawn(context().host)}; }
    /// Despawns at the end of this frame's script update.
    bool despawn(Entity e) { return api().despawn(context().host, e.raw()) == ACKEE_OK; }
    [[nodiscard]] bool is_alive(Entity e) const { return api().entity_is_alive(context().host, e.raw()); }

    // ----- ABI 1.1: names, globals, input actions ------------------------------------------

    /// The first entity with this name.
    [[nodiscard]] std::optional<Entity> find_entity(std::string_view name) const {
        const AckeeEntity raw = api().find_entity(context().host, name.data(), name.size());
        return raw.generation != 0 ? std::optional<Entity>(Entity{raw}) : std::nullopt;
    }
    [[nodiscard]] std::string entity_name(Entity e) const {
        const std::size_t length = api().entity_name(context().host, e.raw(), nullptr, 0);
        std::string name(length, '\0');
        if (length > 0) {
            api().entity_name(context().host, e.raw(), name.data(), length);
        }
        return name;
    }
    /// A named number shared by all gameplay code and saved with the game (0 if unset).
    [[nodiscard]] double global(std::string_view name) const {
        return api().global_get(context().host, name.data(), name.size());
    }
    void set_global(std::string_view name, double value) {
        api().global_set(context().host, name.data(), name.size(), value);
    }
    /// Is the named input action (from the game's input map) held?
    [[nodiscard]] bool action_down(std::string_view action) const {
        return api().action_down(context().host, action.data(), action.size());
    }
    [[nodiscard]] bool action_pressed(std::string_view action) const {
        return api().action_pressed(context().host, action.data(), action.size());
    }
    /// A named input axis in [-1, 1].
    [[nodiscard]] float axis(std::string_view name) const {
        return api().axis_value(context().host, name.data(), name.size());
    }

    // ----- ABI 1.1: physics -------------------------------------------------------------------

    struct CharacterMove {
        Vec3 translation;
        bool grounded;
    };
    struct RayHit {
        Entity entity;
        float distance;
        Vec3 point;
        Vec3 normal;
    };

    [[nodiscard]] std::optional<Vec3> velocity(Entity e) const {
        AckeeVec3 out{};
        if (api().velocity_get(context().host, e.raw(), &out) != ACKEE_OK) {
            return std::nullopt;
        }
        return Vec3{out.x, out.y, out.z};
    }
    bool set_velocity(Entity e, Vec3 v) {
        const AckeeVec3 raw{v.x, v.y, v.z};
        return api().velocity_set(context().host, e.raw(), &raw) == ACKEE_OK;
    }
    bool apply_impulse(Entity e, Vec3 impulse) {
        const AckeeVec3 raw{impulse.x, impulse.y, impulse.z};
        return api().apply_impulse(context().host, e.raw(), &raw) == ACKEE_OK;
    }
    /// Moves this entity's character controller by `desired` world units.
    std::optional<CharacterMove> move_character(Vec3 desired, float delta_seconds) {
        const AckeeVec3 raw{desired.x, desired.y, desired.z};
        AckeeCharacterMove out{};
        if (api().move_character(context().host, context().entity, &raw, delta_seconds, &out) != ACKEE_OK) {
            return std::nullopt;
        }
        return CharacterMove{{out.translation.x, out.translation.y, out.translation.z}, out.grounded};
    }
    /// Whether the host has the ABI 1.26 calls: bus volumes, overlap queries and
    /// `resize_character`.
    [[nodiscard]] bool has_shipshape() const { return api().abi_minor >= ACKEE_SHIPSHAPE_MINOR; }
    /// Makes this entity's character capsule `half_height` tall, keeping its feet in place: a
    /// crouch, and standing up. False, changing nothing, when standing up would put it into
    /// something solid (or on a host before ABI 1.26).
    bool resize_character(float half_height) {
        if (!has_shipshape()) {
            return false;
        }
        return api().character_resize(context().host, context().entity, half_height);
    }
    /// Closest solid hit along a ray (sensors ignored).
    [[nodiscard]] std::optional<RayHit> raycast(Vec3 origin, Vec3 direction, float max_distance,
                                                std::optional<Entity> exclude = std::nullopt) const {
        const AckeeVec3 o{origin.x, origin.y, origin.z};
        const AckeeVec3 d{direction.x, direction.y, direction.z};
        AckeeRayHit out{};
        const AckeeEntity excluded = exclude ? exclude->raw() : AckeeEntity{};
        if (!api().raycast(context().host, &o, &d, max_distance, excluded, &out)) {
            return std::nullopt;
        }
        return RayHit{Entity{out.entity}, out.distance, {out.point.x, out.point.y, out.point.z},
                      {out.normal.x, out.normal.y, out.normal.z}};
    }
    /// Entities overlapping this entity's sensor collider.
    [[nodiscard]] std::vector<Entity> overlaps() const {
        return collect_entities([&](AckeeEntity* out, std::uint32_t capacity) {
            return api().overlaps(context().host, context().entity, out, capacity);
        });
    }

    // ----- ABI 1.5: forces, angular velocity, layer masks, shape casts and joints ----------

    /// A force (N) through the entity's center of mass during the next fixed step. Call it
    /// every fixed tick for a steady push.
    bool add_force(Entity e, Vec3 force) {
        const AckeeVec3 raw{force.x, force.y, force.z};
        return api().physics_add_force(context().host, e.raw(), &raw) == ACKEE_OK;
    }
    /// A force (N) at a world-space point during the next fixed step.
    bool add_force_at_point(Entity e, Vec3 force, Vec3 point) {
        const AckeeVec3 raw_force{force.x, force.y, force.z};
        const AckeeVec3 raw_point{point.x, point.y, point.z};
        return api().physics_add_force_at_point(context().host, e.raw(), &raw_force, &raw_point) == ACKEE_OK;
    }
    /// A torque (N·m) during the next fixed step.
    bool add_torque(Entity e, Vec3 torque) {
        const AckeeVec3 raw{torque.x, torque.y, torque.z};
        return api().physics_add_torque(context().host, e.raw(), &raw) == ACKEE_OK;
    }
    /// An impulse (N·s) at a world-space point, changing linear and angular velocity at once.
    bool apply_impulse_at_point(Entity e, Vec3 impulse, Vec3 point) {
        const AckeeVec3 raw_impulse{impulse.x, impulse.y, impulse.z};
        const AckeeVec3 raw_point{point.x, point.y, point.z};
        return api().physics_apply_impulse_at_point(context().host, e.raw(), &raw_impulse, &raw_point) == ACKEE_OK;
    }
    /// An angular impulse (N·m·s) about the center of mass.
    bool apply_torque_impulse(Entity e, Vec3 impulse) {
        const AckeeVec3 raw{impulse.x, impulse.y, impulse.z};
        return api().physics_apply_torque_impulse(context().host, e.raw(), &raw) == ACKEE_OK;
    }
    /// Radians per second about each world axis.
    [[nodiscard]] std::optional<Vec3> angular_velocity(Entity e) const {
        AckeeVec3 out{};
        if (api().angular_velocity_get(context().host, e.raw(), &out) != ACKEE_OK) {
            return std::nullopt;
        }
        return Vec3{out.x, out.y, out.z};
    }
    bool set_angular_velocity(Entity e, Vec3 v) {
        const AckeeVec3 raw{v.x, v.y, v.z};
        return api().angular_velocity_set(context().host, e.raw(), &raw) == ACKEE_OK;
    }
    /// The mask of the named collision layers (from ackee.toml); unknown names add nothing.
    [[nodiscard]] LayerMask layer_mask(std::initializer_list<std::string_view> names) const {
        LayerMask mask = LayerMask::none();
        for (const std::string_view name : names) {
            mask.bits |= api().physics_layer_mask(context().host, name.data(), name.size());
        }
        return mask;
    }
    [[nodiscard]] LayerMask layer_mask(std::string_view name) const { return layer_mask({name}); }
    /// `raycast` hitting only colliders on the layers in `mask`.
    [[nodiscard]] std::optional<RayHit> raycast_layers(Vec3 origin, Vec3 direction, float max_distance,
                                                       std::optional<Entity> exclude, LayerMask mask) const {
        const AckeeVec3 o{origin.x, origin.y, origin.z};
        const AckeeVec3 d{direction.x, direction.y, direction.z};
        AckeeRayHit out{};
        const AckeeEntity excluded = exclude ? exclude->raw() : AckeeEntity{};
        if (!api().raycast_layers(context().host, &o, &d, max_distance, excluded, mask.bits, &out)) {
            return std::nullopt;
        }
        return RayHit{Entity{out.entity}, out.distance, {out.point.x, out.point.y, out.point.z},
                      {out.normal.x, out.normal.y, out.normal.z}};
    }
    /// Entities on the layers in `mask` overlapping this entity's sensor collider.
    [[nodiscard]] std::vector<Entity> overlaps_layers(LayerMask mask) const { return overlaps_of(entity(), mask); }
    /// Entities on the layers in `mask` overlapping another entity's sensor collider.
    [[nodiscard]] std::vector<Entity> overlaps_of(Entity e, LayerMask mask) const {
        return collect_entities([&](AckeeEntity* out, std::uint32_t capacity) {
            return api().overlaps_layers(context().host, e.raw(), mask.bits, out, capacity);
        });
    }
    /// The entities with solid colliders on the layers in `mask` that a sphere overlaps, now:
    /// no sensor, no step. Each once, in the order a sensor of the shape reports. Empty on a
    /// host before ABI 1.26.
    [[nodiscard]] std::vector<Entity> overlap_sphere(Vec3 center, float radius,
                                                     LayerMask mask = LayerMask::all()) const {
        if (api().abi_minor < ACKEE_SHIPSHAPE_MINOR) {
            return {};
        }
        const AckeeVec3 c{center.x, center.y, center.z};
        return collect_entities([&](AckeeEntity* out, std::uint32_t capacity) {
            return api().overlap_sphere(context().host, &c, radius, mask.bits, out, capacity);
        });
    }
    /// `overlap_sphere` for a box of `half_extents` turned by `rotation`.
    [[nodiscard]] std::vector<Entity> overlap_box(Vec3 center, Vec3 half_extents, Quat rotation,
                                                  LayerMask mask = LayerMask::all()) const {
        if (api().abi_minor < ACKEE_SHIPSHAPE_MINOR) {
            return {};
        }
        const AckeeVec3 c{center.x, center.y, center.z};
        const AckeeVec3 h{half_extents.x, half_extents.y, half_extents.z};
        const AckeeQuat r{rotation.x, rotation.y, rotation.z, rotation.w};
        return collect_entities([&](AckeeEntity* out, std::uint32_t capacity) {
            return api().overlap_box(context().host, &c, &h, &r, mask.bits, out, capacity);
        });
    }
    /// `overlap_sphere` for a capsule along its local Y (`half_height` from its centre to each
    /// end's centre) turned by `rotation`.
    [[nodiscard]] std::vector<Entity> overlap_capsule(Vec3 center, float half_height, float radius, Quat rotation,
                                                      LayerMask mask = LayerMask::all()) const {
        if (api().abi_minor < ACKEE_SHIPSHAPE_MINOR) {
            return {};
        }
        const AckeeVec3 c{center.x, center.y, center.z};
        const AckeeQuat r{rotation.x, rotation.y, rotation.z, rotation.w};
        return collect_entities([&](AckeeEntity* out, std::uint32_t capacity) {
            return api().overlap_capsule(context().host, &c, half_height, radius, &r, mask.bits, out, capacity);
        });
    }
    /// Sweeps a shape from `position` (rotated by `rotation`) along `direction` for up to
    /// `max_distance` and returns the first solid collider it touches on the layers in
    /// `mask`, ignoring `exclude`.
    [[nodiscard]] std::optional<ShapeHit> shape_cast(Shape shape, Vec3 position, Quat rotation, Vec3 direction,
                                                     float max_distance, std::optional<Entity> exclude = std::nullopt,
                                                     LayerMask mask = LayerMask::all()) const {
        const AckeeVec3 p{position.x, position.y, position.z};
        const AckeeQuat r{rotation.x, rotation.y, rotation.z, rotation.w};
        const AckeeVec3 d{direction.x, direction.y, direction.z};
        const AckeeEntity excluded = exclude ? exclude->raw() : AckeeEntity{};
        AckeeShapeHit out{};
        if (!api().shape_cast(context().host, &shape.raw, &p, &r, &d, max_distance, excluded, mask.bits, &out)) {
            return std::nullopt;
        }
        return ShapeHit{Entity{out.entity}, out.distance, {out.point.x, out.point.y, out.point.z},
                        {out.normal.x, out.normal.y, out.normal.z}, out.started_inside};
    }
    /// How far the entity's joint has moved along or about `axis` (meters or radians) from
    /// where it started, if the entity has a joint.
    [[nodiscard]] std::optional<float> joint_position(Entity e, JointAxis axis) const {
        float out = 0.0f;
        if (api().joint_get_position(context().host, e.raw(), static_cast<std::uint32_t>(axis), &out) != ACKEE_OK) {
            return std::nullopt;
        }
        return out;
    }
    /// Retargets the motor on `axis` of the entity's joint (meters or radians, and per
    /// second), keeping its stiffness and damping. False without a motor on that axis.
    bool set_joint_motor_target(Entity e, JointAxis axis, float target_position, float target_velocity) {
        return api().joint_set_motor_target(context().host, e.raw(), static_cast<std::uint32_t>(axis), target_position,
                                            target_velocity) == ACKEE_OK;
    }

    // ----- ABI 1.6: ragdolls ---------------------------------------------------------------

    /// A ray hit and the ragdoll bone it landed on, if any.
    struct BoneHit {
        RayHit hit;
        std::optional<std::uint32_t> bone;
    };

    /// Switches an entity's ragdoll to `mode`, blending the visible pose over `blend_seconds`
    /// (0 switches at once); `root_bone` is the partial mode's root. False without a ragdoll
    /// or for an unknown root bone.
    bool ragdoll_set_mode(Entity e, RagdollMode mode, float blend_seconds = 0.2f, std::string_view root_bone = {}) {
        return api().ragdoll_set_mode(context().host, e.raw(), static_cast<std::uint32_t>(mode), root_bone.data(),
                                      root_bone.size(), blend_seconds) == ACKEE_OK;
    }
    /// The ragdoll's mode, blend and bone count, if the entity has one.
    [[nodiscard]] std::optional<RagdollState> ragdoll_state(Entity e) const {
        AckeeRagdollState out{};
        if (api().ragdoll_get_state(context().host, e.raw(), &out) != ACKEE_OK) {
            return std::nullopt;
        }
        return RagdollState{static_cast<RagdollMode>(out.mode), out.bone_count, out.blend, out.getting_up};
    }
    /// An impulse (N·s) on a ragdoll bone at a world-space point, at the next fixed step.
    bool ragdoll_apply_impulse(Entity e, std::uint32_t bone, Vec3 impulse, Vec3 point) {
        const AckeeVec3 raw_impulse{impulse.x, impulse.y, impulse.z};
        const AckeeVec3 raw_point{point.x, point.y, point.z};
        return api().ragdoll_apply_impulse(context().host, e.raw(), bone, &raw_impulse, &raw_point) == ACKEE_OK;
    }
    /// Motor strength (0 to 1) for powered and partial modes, and the balance spring on the
    /// root bone (0 to 1).
    bool ragdoll_set_strength(Entity e, float strength, float balance = 0.0f) {
        return api().ragdoll_set_strength(context().host, e.raw(), strength, balance) == ACKEE_OK;
    }
    /// A bone body's world pose after the last physics step (unit scale), once the bodies
    /// exist (the first fixed step after the entity spawned).
    [[nodiscard]] std::optional<Transform> ragdoll_bone_transform(Entity e, std::uint32_t bone) const {
        AckeeTransform out{};
        if (api().ragdoll_get_bone_transform(context().host, e.raw(), bone, &out) != ACKEE_OK) {
            return std::nullopt;
        }
        return Transform::from_abi(out);
    }
    /// The number of a ragdoll bone by its joint name.
    [[nodiscard]] std::optional<std::uint32_t> ragdoll_bone_index(Entity e, std::string_view name) const {
        const std::int32_t index = api().ragdoll_bone_index(context().host, e.raw(), name.data(), name.size());
        if (index < 0) {
            return std::nullopt;
        }
        return static_cast<std::uint32_t>(index);
    }
    /// Brings a fallen ragdoll back to its animation over `seconds`: plays the get-up clip
    /// for how it lies, moves the entity under its root bone and blends the pose.
    bool ragdoll_get_up(Entity e, float seconds) { return api().ragdoll_get_up(context().host, e.raw(), seconds) == ACKEE_OK; }
    /// `raycast_layers` that also says which ragdoll bone was hit.
    [[nodiscard]] std::optional<BoneHit> raycast_bone(Vec3 origin, Vec3 direction, float max_distance,
                                                      std::optional<Entity> exclude = std::nullopt,
                                                      LayerMask mask = LayerMask::all()) const {
        const AckeeVec3 o{origin.x, origin.y, origin.z};
        const AckeeVec3 d{direction.x, direction.y, direction.z};
        AckeeRayHit out{};
        std::int32_t bone = -1;
        const AckeeEntity excluded = exclude ? exclude->raw() : AckeeEntity{};
        if (!api().raycast_bone(context().host, &o, &d, max_distance, excluded, mask.bits, &out, &bone)) {
            return std::nullopt;
        }
        BoneHit result{RayHit{Entity{out.entity}, out.distance, {out.point.x, out.point.y, out.point.z},
                              {out.normal.x, out.normal.y, out.normal.z}},
                       std::nullopt};
        if (bone >= 0) {
            result.bone = static_cast<std::uint32_t>(bone);
        }
        return result;
    }

    // ----- ABI 1.2: mouse, random numbers, UI, particles, animation, profiling ---------------

    /// Mouse cursor position in UI units (720 tall, (0, 0) top left), if over the game view.
    [[nodiscard]] std::optional<Vec2> mouse_position() const {
        AckeeVec2 out{};
        if (!api().mouse_position(context().host, &out)) {
            return std::nullopt;
        }
        return Vec2{out.x, out.y};
    }
    [[nodiscard]] bool mouse_down(MouseButton button) const {
        return api().mouse_down(context().host, static_cast<std::uint32_t>(button));
    }
    [[nodiscard]] bool mouse_pressed(MouseButton button) const {
        return api().mouse_pressed(context().host, static_cast<std::uint32_t>(button));
    }
    /// A number in [0, 1) from the game's seeded generator: the same sequence on every run.
    double random() { return api().random(context().host); }
    /// A number in [min, max) from the game's seeded generator.
    float random_range(float min, float max) {
        return min + (max - min) * static_cast<float>(random());
    }

    // ----- ABI 1.11: graphics settings and the window ----------------------------------------

    /// A named graphics setting, for a game that puts its own options menu on screen.
    ///
    /// `dynamic_gi`, `reflections`, `ray_traced_reflections`, `ambient_occlusion` and
    /// `tonemapping` read back 0 or 1; `reflection_resolution` is 0 half, 1 full; `bloom`,
    /// `exposure` and `virtual_geometry_error` read their value.
    ///
    /// `anti_aliasing` is 0 off, 1 FXAA, 2 TAA, 3 FSR, 4 DLSS. On the Full tier FSR is the FSR 3.1
    /// port, and DLSS runs where it can (an NVIDIA GPU, the `ackee_ngx` shim beside the
    /// executable, and only in the windowed player) and falls back to FSR 3 elsewhere. Below the
    /// Full tier both draw at the quality mode's scale with TAA and upscale with FSR 1.
    /// `upscaler_quality` is 0 Native (DLAA), 1 Quality (1.5x per axis), 2 Balanced (1.7x),
    /// 3 Performance (2x), 4 Ultra Performance (3x); DLSS draws at NGX's recommended size for the
    /// mode. `sharpness` is FSR's sharpening, 0 (off) to 1, 0.8 by default; DLSS ignores it.
    /// `render_scale` is the scene's size over the window's (0.25 to 2; the UI stays at the
    /// window's); while FSR or DLSS is chosen it is the upscaler's scale, and setting it overrides
    /// the quality mode's, up to 1.
    ///
    /// `ray_reconstruction` (0 or 1, on by default) lets DLSS denoise traced reflections with Ray
    /// Reconstruction where it can. `frame_generation` (0 or 1, off by default) presents a
    /// generated frame between every two rendered ones; it is stored everywhere and only the
    /// windowed player generates. `dynamic_resolution` (0 or 1, off by default) moves the render
    /// scale between `dynamic_resolution_min` and `dynamic_resolution_max` (0.25 to 2; 0.5 and 1
    /// by default) to hold a GPU frame time of `dynamic_resolution_budget` milliseconds (1 to
    /// 1000; 16.6 by default); only the windowed player runs it, and not while it replays a
    /// recording. While it runs, `render_scale` reads the scale it chose.
    ///
    /// `dlss_model` chooses the network DLSS Super Resolution runs: 0 Auto (NVIDIA's default for
    /// each quality mode, the default), 1 Transformer, 2 CNN; it takes effect from the next frame
    /// while DLSS draws. `dlss_model_active` (read-only) is what runs: 1 Transformer, 2 CNN, 0
    /// while DLSS does not draw; a CNN request reading 1 was not taken by the driver.
    /// `ray_reconstruction_model_active` reads 1 while Ray Reconstruction, always a Transformer
    /// model, draws.
    ///
    /// `upscaler_available_fsr` (always 1), `upscaler_available_dlss`,
    /// `upscaler_available_ray_reconstruction` and `frame_generation_available` read 1 where that
    /// feature runs as itself here, and `dynamic_resolution_scale` reads the render scale in use
    /// (the fixed one wherever the controller does not run), and `tier` the rendering tier, 2
    /// Full and 1 Downlevel; none of them can be written. An unknown name reads 0.
    [[nodiscard]] float graphics(std::string_view name) const {
        return api().graphics_get(context().host, name.data(), name.size());
    }
    /// Sets a named graphics setting, in force from this frame on and over whatever the scene
    /// or a render volume says. False for a name the engine does not know or a read-only one,
    /// a value out of range, or a setting this GPU cannot do - ray tracing without ray queries,
    /// or anything but the Full tier for global illumination and reflections.
    bool set_graphics(std::string_view name, float value) {
        return api().graphics_set(context().host, name.data(), name.size(), value);
    }
    /// The size of the window the game is drawing into, in physical pixels.
    [[nodiscard]] Vec2 resolution() const {
        AckeeVec2 out{};
        api().resolution_get(context().host, &out);
        return Vec2{out.x, out.y};
    }
    /// Asks the window for a size, in physical pixels. The request reaches the window at the end
    /// of the frame, so reading the resolution back in the same frame still gives the old one.
    /// False without a window: a headless run, a server, or the editor's viewport.
    bool set_resolution(std::uint32_t width, std::uint32_t height) {
        return api().resolution_set(context().host, width, height);
    }

    // ----- ABI 1.12: mouse look, save slots and quitting -------------------------------------

    /// How far the mouse moved this frame, in the device's own counts. Raw motion rather than
    /// the cursor, so it keeps arriving while a captured cursor is pinned to the window's edge:
    /// what a first-person camera turns with.
    [[nodiscard]] Vec2 mouse_delta() const {
        AckeeVec2 out{};
        api().mouse_delta(context().host, &out);
        return Vec2{out.x, out.y};
    }
    /// Captures the mouse for the window - confined and hidden - or releases it. Release it
    /// while a menu is up.
    void capture_mouse(bool captured) { api().mouse_capture(context().host, captured); }
    /// Whether a save slot holds a save.
    [[nodiscard]] bool save_exists(std::string_view slot) const {
        return api().save_peek(context().host, slot.data(), slot.size(), nullptr, 0, nullptr);
    }
    /// A global as a save slot holds it, without loading the save: nothing when the slot is
    /// empty, 0 when the save has no such global. What a slot menu shows beside each slot.
    [[nodiscard]] std::optional<double> save_peek(std::string_view slot, std::string_view name) const {
        double out = 0.0;
        if (!api().save_peek(context().host, slot.data(), slot.size(), name.data(), name.size(), &out)) {
            return std::nullopt;
        }
        return out;
    }
    /// Closes the game after this frame.
    void quit() { api().quit(context().host); }

    // ----- ABI 1.13: settings that outlive saves, and putting the scene back -----------------

    /// A player setting: a number kept between runs, apart from any save - a key binding, a
    /// volume, a graphics choice. Nothing when nothing has been stored under the name, which is
    /// how a game tells "never set" from zero and knows to use its default.
    [[nodiscard]] std::optional<double> setting(std::string_view name) const {
        double out = 0.0;
        if (!api().setting_get(context().host, name.data(), name.size(), &out)) {
            return std::nullopt;
        }
        return out;
    }
    /// Stores a player setting. It reads back at once, and the engine writes it beside the
    /// saves at the end of the frame, so it is there the next time the game starts, whatever is
    /// loaded or reloaded in between.
    void set_setting(std::string_view name, double value) {
        api().setting_set(context().host, name.data(), name.size(), value);
    }
    /// Forgets a player setting, so that `setting` has nothing for it again.
    void clear_setting(std::string_view name) {
        set_setting(name, std::numeric_limits<double>::quiet_NaN());
    }
    /// Puts the startup scene back as it was, at the end of the frame: every entity the scene
    /// file has, where the file has it, and the globals it names at the values it gives them.
    /// This component goes with the rest and begins play again. Globals the scene does not name
    /// keep their values, which is how to tell the fresh scene why it was reloaded: set one
    /// before calling this and read it in `on_begin_play`.
    void reload_scene() { api().scene_reload(context().host); }

    /// Replaces the scene with another scene file, at the end of the frame (ABI 1.16): a game
    /// with more than one level going from one to the next. `path` is relative to the asset
    /// directory. Globals the new scene does not name are carried over, and the file becomes
    /// the scene `reload_scene` puts back. False on a host older than ABI 1.16, which has no
    /// such call in its table, and for an empty path.
    bool load_scene(std::string_view path) {
        if (api().abi_minor < ACKEE_SCENE_LOAD_MINOR) {
            return false;
        }
        return api().scene_load(context().host, path.data(), path.size()) == ACKEE_OK;
    }

    // ----- ABI 1.18: navigation -----------------------------------------------------------------
    //
    // A scene with an `environment.navigation` section has a mesh for each agent type it names
    // (a grid for a flying one). On a host older than 1.18, or in a scene without navigation,
    // every call answers "nothing found".

    [[nodiscard]] bool has_navigation() const {
        return api().abi_minor >= ACKEE_NAVIGATION_MINOR;
    }
    /// The scene's agent type called `name`.
    [[nodiscard]] std::optional<NavAgent> nav_agent(std::string_view name) const {
        if (!has_navigation()) {
            return std::nullopt;
        }
        const std::int32_t index = api().nav_agent(context().host, name.data(), name.size());
        if (index < 0) {
            return std::nullopt;
        }
        return NavAgent{index};
    }
    /// A path for `agent` from `from` to `to`, each snapped to the mesh nearby. Nothing when
    /// there is none at all; a path that cannot reach `to` ends as near as it gets and says it
    /// is `partial`.
    [[nodiscard]] std::optional<NavPath> nav_path(NavAgent agent, Vec3 from, Vec3 to) const {
        if (!has_navigation()) {
            return std::nullopt;
        }
        const std::uint64_t version = nav_version();
        const AckeeVec3 a{from.x, from.y, from.z};
        const AckeeVec3 b{to.x, to.y, to.z};
        std::vector<AckeeNavPoint> buffer(32);
        for (;;) {
            std::uint32_t count = 0;
            const std::uint32_t status =
                api().nav_find_path(context().host, agent.raw(), &a, &b, buffer.data(),
                                    static_cast<std::uint32_t>(buffer.size()), &count);
            if (status == ACKEE_NAV_PATH_NONE) {
                return std::nullopt;
            }
            if (count > buffer.size()) {
                buffer.resize(count);
                continue;
            }
            NavPath path;
            path.partial = status == ACKEE_NAV_PATH_PARTIAL;
            path.version = version;
            path.points.reserve(count);
            for (std::uint32_t i = 0; i < count; ++i) {
                const AckeeNavPoint& raw = buffer[i];
                NavPoint point{Vec3{raw.position.x, raw.position.y, raw.position.z}, std::nullopt};
                if ((raw.flags & ACKEE_NAV_POINT_LINK) != 0) {
                    NavLink link;
                    link.kind = static_cast<NavLinkKind>((raw.flags >> ACKEE_NAV_LINK_KIND_SHIFT) & 0xffu);
                    if (raw.link.index != 0 || raw.link.generation != 0) {
                        link.entity = Entity{raw.link};
                    }
                    point.link = link;
                }
                path.points.push_back(point);
            }
            return path;
        }
    }
    /// The point on `agent`'s mesh nearest `point` within the box of half-size `extents`.
    [[nodiscard]] std::optional<Vec3> nav_nearest(NavAgent agent, Vec3 point, Vec3 extents) const {
        if (!has_navigation()) {
            return std::nullopt;
        }
        const AckeeVec3 p{point.x, point.y, point.z};
        const AckeeVec3 e{extents.x, extents.y, extents.z};
        AckeeVec3 out{};
        if (!api().nav_nearest_point(context().host, agent.raw(), &p, &e, &out)) {
            return std::nullopt;
        }
        return Vec3{out.x, out.y, out.z};
    }
    /// A random point reachable from `center` within about `radius` of it, from `seed`: the
    /// same seed gives the same point.
    [[nodiscard]] std::optional<Vec3> nav_random_point(NavAgent agent, Vec3 center, float radius,
                                                       std::uint64_t seed) const {
        if (!has_navigation()) {
            return std::nullopt;
        }
        const AckeeVec3 c{center.x, center.y, center.z};
        AckeeVec3 out{};
        if (!api().nav_random_point(context().host, agent.raw(), &c, radius, seed, &out)) {
            return std::nullopt;
        }
        return Vec3{out.x, out.y, out.z};
    }
    /// Walks the floor from `from` towards `to`: the wall it meets first, or nothing when the
    /// way is clear.
    [[nodiscard]] std::optional<NavHit> nav_raycast(NavAgent agent, Vec3 from, Vec3 to) const {
        if (!has_navigation()) {
            return std::nullopt;
        }
        const AckeeVec3 a{from.x, from.y, from.z};
        const AckeeVec3 b{to.x, to.y, to.z};
        AckeeNavHit out{};
        if (!api().nav_raycast(context().host, agent.raw(), &a, &b, &out)) {
            return std::nullopt;
        }
        return NavHit{Vec3{out.point.x, out.point.y, out.point.z},
                      Vec3{out.normal.x, out.normal.y, out.normal.z}, out.fraction};
    }
    /// The height of `agent`'s floor under `point`, nearest its own height.
    [[nodiscard]] std::optional<float> nav_height(NavAgent agent, Vec3 point) const {
        if (!has_navigation()) {
            return std::nullopt;
        }
        const AckeeVec3 p{point.x, point.y, point.z};
        float out = 0.0f;
        if (!api().nav_height(context().host, agent.raw(), &p, &out)) {
            return std::nullopt;
        }
        return out;
    }
    /// The id of the area called `name` (`walkable`, `water`, ...).
    [[nodiscard]] std::optional<std::uint8_t> nav_area(std::string_view name) const {
        if (!has_navigation()) {
            return std::nullopt;
        }
        const std::int32_t id = api().nav_area(context().host, name.data(), name.size());
        if (id < 0 || id > 255) {
            return std::nullopt;
        }
        return static_cast<std::uint8_t>(id);
    }
    /// Sets what a metre of `area` costs `agent`; no cost keeps it out of the area altogether.
    bool nav_set_area_cost(NavAgent agent, std::uint8_t area, std::optional<float> cost) {
        return has_navigation() &&
               api().nav_set_area_cost(context().host, agent.raw(), area, cost.value_or(-1.0f)) ==
                   ACKEE_OK;
    }
    /// Switches the link on `link`'s `nav_link` section on or off (a lift whose car has left).
    bool nav_set_link_enabled(Entity link, bool enabled) {
        return has_navigation() &&
               api().nav_set_link_enabled(context().host, link.raw(), enabled) == ACKEE_OK;
    }
    /// Whether the host hands back a link's ends (ABI 1.53).
    [[nodiscard]] bool has_nav_link_ends() const {
        return api().abi_minor >= ACKEE_NAV_LINK_ENDS_MINOR;
    }
    /// The navigation link of the entity `link` (the one with the scene's `nav_link` section):
    /// where it starts and ends, its kind and whether it is switched on. Nothing where the
    /// scene has no navigation or its navigation has no such link, and on a host older than
    /// 1.53.
    [[nodiscard]] std::optional<NavLinkInfo> nav_link(Entity link) const {
        if (!has_nav_link_ends()) {
            return std::nullopt;
        }
        AckeeNavLink raw{};
        if (!api().nav_link(context().host, link.raw(), &raw)) {
            return std::nullopt;
        }
        NavLinkInfo info;
        info.start = Vec3{raw.start.x, raw.start.y, raw.start.z};
        info.end = Vec3{raw.end.x, raw.end.y, raw.end.z};
        info.kind = static_cast<NavLinkKind>(raw.kind);
        info.bidirectional = (raw.flags & ACKEE_NAV_LINK_BIDIRECTIONAL) != 0;
        info.enabled = (raw.flags & ACKEE_NAV_LINK_ENABLED) != 0;
        info.joined = (raw.flags & ACKEE_NAV_LINK_JOINED) != 0;
        info.radius = raw.radius;
        info.cost = raw.cost;
        return info;
    }
    /// Asks for the navigation in the box to be rebuilt from the scene as it is now (a gate
    /// despawned). Served after this frame's despawns, before the next frame.
    bool nav_rebuild(Vec3 min, Vec3 max) {
        if (!has_navigation()) {
            return false;
        }
        const AckeeVec3 a{min.x, min.y, min.z};
        const AckeeVec3 b{max.x, max.y, max.z};
        return api().nav_rebuild(context().host, &a, &b) == ACKEE_OK;
    }
    /// The navigation's version: it goes up with every rebuild served.
    [[nodiscard]] std::uint64_t nav_version() const {
        return has_navigation() ? api().nav_version(context().host) : 0;
    }
    /// Whether `agent`'s navigation under `path` was rebuilt since it was found.
    [[nodiscard]] bool nav_path_stale(NavAgent agent, const NavPath& path) const {
        if (!has_navigation() || path.points.empty()) {
            return false;
        }
        std::vector<AckeeNavPoint> raw(path.points.size());
        for (std::size_t i = 0; i < raw.size(); ++i) {
            const Vec3 p = path.points[i].position;
            raw[i].position = AckeeVec3{p.x, p.y, p.z};
        }
        return api().nav_path_stale(context().host, agent.raw(), raw.data(),
                                    static_cast<std::uint32_t>(raw.size()), path.version);
    }

    // ----- ABI 1.19: reverb on a bus ----------------------------------------------------------
    //
    // Every bus carries a reverb, off until something turns it up. A scene's `reverb_zone`s drive
    // the ambience and effects buses from where the active camera stands; `set_bus_reverb` takes
    // a bus from the zones and `clear_bus_reverb` gives it back. Both apply at the end of the
    // frame and are recorded in the game report. On a host older than 1.19 both do nothing and
    // answer false.

    [[nodiscard]] bool has_bus_reverb() const { return api().abi_minor >= ACKEE_REVERB_MINOR; }
    /// Sends `bus`'s reverb towards `reverb`, linearly over `seconds` (zero for at once), and
    /// keeps the scene's reverb zones off the bus until `clear_bus_reverb`. `Reverb::off()`
    /// silences it and still holds the bus. Out-of-range numbers are clamped.
    bool set_bus_reverb(Bus bus, Reverb reverb, float seconds = 0.0f) {
        if (!has_bus_reverb()) {
            return false;
        }
        return api().sound_set_reverb(context().host, static_cast<std::uint32_t>(bus), reverb.mix,
                                      reverb.feedback, reverb.damping, reverb.pre_delay,
                                      seconds) == ACKEE_OK;
    }
    /// Hands `bus`'s reverb back to the scene's reverb zones, easing over `seconds` to what they
    /// give it (nothing, for the master and music buses, which no zone drives).
    bool clear_bus_reverb(Bus bus, float seconds = 0.0f) {
        if (!has_bus_reverb()) {
            return false;
        }
        return api().sound_clear_reverb(context().host, static_cast<std::uint32_t>(bus), seconds) ==
               ACKEE_OK;
    }
    /// Sets `bus`'s volume (1 as mixed, 0 silent) at the end of the frame; the player's
    /// settings keep it, so it is set again at the next start (ABI 1.26; false before).
    bool set_bus_volume(Bus bus, float volume) {
        if (api().abi_minor < ACKEE_SHIPSHAPE_MINOR) {
            return false;
        }
        return api().audio_bus_volume_set(context().host, static_cast<std::uint32_t>(bus), volume) == ACKEE_OK;
    }
    /// `bus`'s volume as last set (1 until it is, and on a host before ABI 1.26).
    [[nodiscard]] float bus_volume(Bus bus) const {
        if (api().abi_minor < ACKEE_SHIPSHAPE_MINOR) {
            return 1.0f;
        }
        return api().audio_bus_volume_get(context().host, static_cast<std::uint32_t>(bus));
    }

    // ----- ABI 1.27: the mix, sound containers and music --------------------------------------

    /// Whether the host has the ABI 1.27 calls.
    [[nodiscard]] bool has_heard() const { return api().abi_minor >= ACKEE_HEARD_MINOR; }
    /// The bus called `name`: one of the fixed four, or one of the project's own
    /// (`[[audio.bus]]`), which every call that takes a `Bus` accepts. Empty for a name that
    /// is no bus, and on an older host.
    [[nodiscard]] std::optional<Bus> find_bus(std::string_view name) const {
        if (!has_heard()) {
            return std::nullopt;
        }
        const std::int32_t index = api().audio_bus_find(context().host, name.data(), name.size());
        if (index < 0) {
            return std::nullopt;
        }
        return static_cast<Bus>(static_cast<std::uint32_t>(index));
    }
    /// Sends `bus`'s filters towards a low-pass at `low_pass` Hz and a high-pass at `high_pass`
    /// Hz over `seconds` (20000 and up, and 0, are off). A snapshot playing applies on top.
    bool set_bus_filter(Bus bus, float low_pass, float high_pass, float seconds = 0.0f) {
        return has_heard() && api().audio_bus_filter_set(context().host, static_cast<std::uint32_t>(bus),
                                                          low_pass, high_pass, seconds) == ACKEE_OK;
    }
    /// Sends one of the project's snapshots towards `weight` (0 out, 1 in) over `seconds`;
    /// false for a name the project has none of.
    bool blend_snapshot(std::string_view name, float weight, float seconds = 0.0f) {
        return has_heard() &&
               api().audio_snapshot_blend(context().host, name.data(), name.size(), weight, seconds) == ACKEE_OK;
    }
    /// Sends a loop's or a positional sound's own filters towards `low_pass` and `high_pass`
    /// over `seconds`; occlusion's low-pass goes on top.
    bool set_sound_filter(Sound sound, float low_pass, float high_pass, float seconds = 0.0f) {
        return has_heard() &&
               api().sound_filter_set(context().host, sound.handle, low_pass, high_pass, seconds) == ACKEE_OK;
    }
    /// Plays a voice of the sound container at `path` (a `*.sound.ron` asset) at `volume`
    /// times what it chooses; stopped like a loop.
    Sound play_container(std::string_view path, float volume = 1.0f) {
        if (!has_heard()) {
            return Sound{};
        }
        return Sound{api().sound_container_play(context().host, path.data(), path.size(), volume)};
    }
    /// `play_container` at a point, heard as the container's `spatial` says.
    Sound play_container_at(std::string_view path, Vec3 position, float volume = 1.0f) {
        if (!has_heard()) {
            return Sound{};
        }
        const AckeeVec3 raw{position.x, position.y, position.z};
        return Sound{api().sound_container_play_at(context().host, path.data(), path.size(), &raw, volume)};
    }
    /// Plays the `*.music.ron` track at `path` on `at` of the one playing, fading that one out
    /// over `fade` seconds from there.
    bool play_music(std::string_view path, Quantize at = Quantize::Bar, float fade = 0.0f) {
        return has_heard() && api().music_play(context().host, path.data(), path.size(),
                                               static_cast<std::uint32_t>(at), fade) == ACKEE_OK;
    }
    /// Plays a one-shot on `at` of the music, on the music's bus.
    bool music_stinger(std::string_view path, Quantize at = Quantize::Beat, float volume = 1.0f) {
        return has_heard() && api().music_stinger(context().host, path.data(), path.size(),
                                                  static_cast<std::uint32_t>(at), volume) == ACKEE_OK;
    }
    /// Sends the music's intensity towards `value` (0 to 1) over `seconds`.
    void set_music_intensity(float value, float seconds = 0.0f) {
        if (has_heard()) {
            api().music_intensity_set(context().host, value, seconds);
        }
    }
    /// Fades the music out over `fade` seconds from `at` of what is playing.
    void stop_music(Quantize at = Quantize::Bar, float fade = 0.0f) {
        if (has_heard()) {
            api().music_stop(context().host, static_cast<std::uint32_t>(at), fade);
        }
    }

    // ----- ABI 1.28: sequences, property clips and montages -----------------------------------

    /// Whether the host has the ABI 1.28 calls.
    [[nodiscard]] bool has_action() const { return api().abi_minor >= ACKEE_ACTION_MINOR; }
    /// Plays the `*.sequence.ron` at `path` from its start on the next fixed tick; an empty
    /// handle if it does not load.
    SequenceHandle play_sequence(std::string_view path) {
        if (!has_action()) {
            return SequenceHandle{};
        }
        return SequenceHandle{api().sequence_play(context().host, path.data(), path.size())};
    }
    /// Stops a sequence, leaving what its `stop` setting says. Whether it was playing.
    bool stop_sequence(SequenceHandle sequence) {
        return has_action() && api().sequence_stop(context().host, sequence.handle);
    }
    /// Seconds into a playing sequence; empty once it has stopped.
    [[nodiscard]] std::optional<float> sequence_time(SequenceHandle sequence) const {
        if (!has_action()) {
            return std::nullopt;
        }
        const float time = api().sequence_time(context().host, sequence.handle);
        if (time < 0.0f) {
            return std::nullopt;
        }
        return time;
    }
    /// Plays the property clip at `path` (`*.propclip.ron`) on `e` from its start.
    bool play_property_clip(Entity e, std::string_view path) {
        return has_action() &&
               api().property_clip_play(context().host, e.raw(), path.data(), path.size()) == ACKEE_OK;
    }
    /// Stops `e`'s property clip where it is. Whether one was playing.
    bool stop_property_clip(Entity e) { return has_action() && api().property_clip_stop(context().host, e.raw()); }
    /// Plays `montage` (a `*.montage.ron` path, or a clip's name with the default blends) into
    /// the slot `slot` of `e`'s animation graph, from `section` if not empty. A montage already
    /// in the slot is interrupted. Empty for an entity with no graph.
    MontageId play_montage(Entity e, std::string_view slot, std::string_view montage,
                           std::string_view section = {}) {
        if (!has_action()) {
            return MontageId{};
        }
        return MontageId{api().montage_play(context().host, e.raw(), slot.data(), slot.size(), montage.data(),
                                            montage.size(), section.data(), section.size())};
    }
    /// Eases the montage in `slot` out over `seconds`. Whether one was playing.
    bool stop_montage(Entity e, std::string_view slot, float seconds = 0.2f) {
        return has_action() && api().montage_stop(context().host, e.raw(), slot.data(), slot.size(), seconds);
    }
    /// Jumps the montage in `slot` to one of its sections. Whether it could.
    bool jump_montage(Entity e, std::string_view slot, std::string_view section) {
        return has_action() &&
               api().montage_jump(context().host, e.raw(), slot.data(), slot.size(), section.data(), section.size());
    }
    /// Where a montage is.
    [[nodiscard]] MontageState montage_state(Entity e, MontageId montage) const {
        if (!has_action()) {
            return MontageState::Unknown;
        }
        return static_cast<MontageState>(api().montage_state(context().host, e.raw(), montage.id));
    }

    // ----- ABI 1.30: platform services, lobbies, the relay and tests -------------------------
    //
    // What gameplay unlocks, sets and submits is recorded by the engine whatever the store said
    // and written into the game report. A test component (ACKEE_TEST) reports with test_fail,
    // check and test_pass.

    /// Whether the host has the ABI 1.30 calls.
    [[nodiscard]] bool has_storefront() const { return api().abi_minor >= ACKEE_STOREFRONT_MINOR; }
    /// Unlocks an achievement. Whether this run had not unlocked it before.
    bool unlock_achievement(std::string_view id) {
        return has_storefront() && api().achievement_unlock(context().host, id.data(), id.size());
    }
    /// Whether an achievement is unlocked, in this run or by the store's account.
    [[nodiscard]] bool achievement_unlocked(std::string_view id) const {
        return has_storefront() && api().achievement_unlocked(context().host, id.data(), id.size());
    }
    /// Sets a stat. False for a value that is not finite.
    bool set_stat(std::string_view name, double value) {
        return has_storefront() && api().stat_set(context().host, name.data(), name.size(), value);
    }
    /// A stat: as this run set it, or as the store has it.
    [[nodiscard]] std::optional<double> stat(std::string_view name) const {
        double value = 0.0;
        if (!has_storefront() || !api().stat_get(context().host, name.data(), name.size(), &value)) {
            return std::nullopt;
        }
        return value;
    }
    /// Submits a score to a leaderboard; the store keeps the player's best.
    void submit_score(std::string_view board, std::int64_t score) {
        if (has_storefront()) {
            api().leaderboard_submit(context().host, board.data(), board.size(), score);
        }
    }
    /// Sets what the player's friends see they are doing; an empty value clears the key.
    void set_presence(std::string_view key, std::string_view value) {
        if (has_storefront()) {
            api().presence_set(context().host, key.data(), key.size(), value.data(), value.size());
        }
    }
    /// Whether the store's overlay is over the game: pause for it.
    [[nodiscard]] bool overlay_active() const { return has_storefront() && api().overlay_active(context().host); }
    /// Creates a lobby with the player in it; empty without lobbies.
    std::optional<std::uint64_t> create_lobby(std::uint32_t max_members, bool is_public) {
        if (!has_storefront()) {
            return std::nullopt;
        }
        const std::uint64_t id = api().lobby_create(context().host, max_members, is_public);
        if (id == 0) {
            return std::nullopt;
        }
        return id;
    }
    /// Joins a lobby. Whether it could.
    bool join_lobby(std::uint64_t id) { return has_storefront() && api().lobby_join(context().host, id); }
    /// Leaves the lobby the player is in.
    void leave_lobby() {
        if (has_storefront()) {
            api().lobby_leave(context().host);
        }
    }
    /// Opens the store's page for inviting friends to the lobby.
    bool invite_to_lobby() { return has_storefront() && api().lobby_invite(context().host); }
    /// The lobby an invite the player accepted outside the game names, once.
    std::optional<std::uint64_t> take_lobby_invite() {
        if (!has_storefront()) {
            return std::nullopt;
        }
        const std::uint64_t id = api().lobby_take_invite(context().host);
        if (id == 0) {
            return std::nullopt;
        }
        return id;
    }
    /// Hosts a listen server over the store's relay for the lobby this player owns.
    bool host_over_relay() { return has_storefront() && api().net_host_relay(context().host) == ACKEE_OK; }
    /// Joins the lobby's host over the store's relay.
    bool join_over_relay() { return has_storefront() && api().net_join_relay(context().host) == ACKEE_OK; }
    // ----- ABI 1.50: DLC ---------------------------------------------------------------------
    //
    // Without a store (ackee run, tests) nothing is owned, unless ACKEE_FAKE_DLC=<id>,<id> names
    // it; then open_store opens nothing and says it did. On an older host: false and empty, as
    // the Rust SDK.

    /// Whether the host has the ABI 1.50 DLC calls.
    [[nodiscard]] bool has_dlc() const { return api().abi_minor >= ACKEE_DLC_MINOR; }
    /// Whether the player owns and has installed DLC `app_id` (SteamApps::BIsDlcInstalled).
    [[nodiscard]] bool dlc_owned(std::uint32_t app_id) const {
        return has_dlc() && api().dlc_owned(context().host, app_id);
    }
    /// Opens the store's overlay on DLC `app_id`'s page, put in the cart and the cart shown when
    /// `add_to_cart`. False when it could not (no Steam, overlay disabled).
    bool open_store(std::uint32_t app_id, bool add_to_cart) {
        return has_dlc() && api().store_open(context().host, app_id, add_to_cart);
    }
    /// A DLC that finished installing since the last call; empty when nothing new.
    std::optional<std::uint32_t> take_dlc_installed() {
        if (!has_dlc()) {
            return std::nullopt;
        }
        const std::uint32_t app_id = api().dlc_take_installed(context().host);
        if (app_id == 0) {
            return std::nullopt;
        }
        return app_id;
    }

    /// Fails the test running now with `message`; the first failure is the test's.
    void test_fail(std::string_view message) {
        if (has_storefront()) {
            api().test_fail(context().host, message.data(), message.size());
        }
    }
    /// Fails the test with `message` unless `condition` holds. Returns `condition`.
    bool check(bool condition, std::string_view message) {
        if (!condition) {
            test_fail(message);
        }
        return condition;
    }
    /// Ends the test running now as passed.
    void test_pass() {
        if (has_storefront()) {
            api().test_pass(context().host);
        }
    }

    // ----- ABI 1.36: the weather over the world -----------------------------------------------
    //
    // The weather at any point, storm cells, forecasts and the season: on the fixed step and
    // the same on every machine.

    /// Whether the host has the ABI 1.36 calls.
    [[nodiscard]] bool has_weather_map() const { return api().abi_minor >= ACKEE_WEATHER_MAP_MINOR; }
    /// The weather at a world point. Empty without weather.
    [[nodiscard]] std::optional<WeatherSample> weather_at(Vec3 at) const {
        AckeeWeatherSample out{};
        if (!has_weather_map() || !api().weather_at(context().host, AckeeVec3{at.x, at.y, at.z}, &out)) {
            return std::nullopt;
        }
        WeatherSample sample;
        sample.cloud_cover = out.cloud_cover;
        sample.cloud_type = out.cloud_type;
        sample.precipitation = out.precipitation;
        sample.kind = static_cast<PrecipitationKind>(out.kind);
        sample.temperature = out.temperature;
        sample.humidity = out.humidity;
        sample.wind_direction = out.wind_direction;
        sample.wind_speed = out.wind_speed;
        sample.fog_density = out.fog_density;
        sample.lightning_rate = out.lightning_rate;
        sample.visibility = out.visibility;
        return sample;
    }
    /// Starts a storm cell centred over `at` (its y is ignored). Its id; empty without weather
    /// or on a machine without authority.
    std::optional<std::uint64_t> spawn_storm(Vec3 at, const StormCell& cell = {}) {
        if (!has_weather_map()) {
            return std::nullopt;
        }
        const AckeeStormCell raw{cell.radius, cell.precipitation, cell.lightning_rate, cell.wind,
                                 cell.grow,   cell.hold,          cell.decay,          cell.drift,
                                 cell.chill};
        const std::uint64_t id = api().weather_storm_spawn(context().host, at.x, at.z, &raw);
        if (id == 0) {
            return std::nullopt;
        }
        return id;
    }
    /// The storms in the sky, oldest first.
    [[nodiscard]] std::vector<Storm> storms() const {
        std::vector<Storm> result;
        if (!has_weather_map()) {
            return result;
        }
        const std::uint32_t count = api().weather_storms(context().host, nullptr, 0);
        std::vector<AckeeStorm> raw(count);
        const std::uint32_t written = api().weather_storms(context().host, raw.data(), count);
        raw.resize(written < count ? written : count);
        for (const AckeeStorm& s : raw) {
            result.push_back(Storm{s.id, Vec3{s.x, 0.0f, s.z}, s.age, s.strength});
        }
        return result;
    }
    /// Plays a `*.forecast.ron` from the clock's hour; "" stops the one playing.
    bool set_forecast(std::string_view path) {
        return has_weather_map() && api().weather_forecast_set(context().host, path.data(), path.size());
    }
    /// The season the date and the latitude make. Empty without weather.
    [[nodiscard]] std::optional<SeasonInfo> season() const {
        AckeeSeason out{};
        if (!has_weather_map() || !api().season_get(context().host, &out)) {
            return std::nullopt;
        }
        return SeasonInfo{static_cast<Season>(out.season), out.progress, out.warmth};
    }

    // ----- ABI 1.51: 2D extras ----------------------------------------------------------------
    //
    // The events a 2D skeleton's clip passed this frame (Phase 58d) and a 2D light's shape (58c).
    // Empty and false on an older host, as the Rust SDK.

    /// Whether the host has the ABI 1.51 2D calls.
    [[nodiscard]] bool has_2d_extras() const { return api().abi_minor >= ACKEE_TWO_D_EXTRAS_MINOR; }
    /// The events the entity's 2D skeleton's clip passed in its last step, in order. Empty
    /// without a 2D skeleton.
    [[nodiscard]] std::vector<Skeleton2dEvent> skeleton2d_events(Entity entity) const {
        std::vector<Skeleton2dEvent> events;
        if (!has_2d_extras()) {
            return events;
        }
        const std::uint32_t count = api().skeleton2d_event_count(context().host, entity.raw());
        for (std::uint32_t index = 0; index < count; ++index) {
            std::string name(64, '\0');
            std::int32_t kind = ACKEE_SKELETON_EVENT_EVENT;
            std::int32_t length = api().skeleton2d_event(context().host, entity.raw(), index, name.data(),
                                                         static_cast<std::uint32_t>(name.size()), &kind);
            if (length < 0) {
                continue;
            }
            if (static_cast<std::size_t>(length) > name.size()) {
                name.resize(static_cast<std::size_t>(length));
                length = std::min(length, api().skeleton2d_event(context().host, entity.raw(), index, name.data(),
                                                                 static_cast<std::uint32_t>(name.size()), &kind));
            }
            name.resize(static_cast<std::size_t>(std::max(length, 0)));
            events.push_back(Skeleton2dEvent{std::move(name), kind == ACKEE_SKELETON_EVENT_SOUND
                                                                  ? Skeleton2dEventKind::Sound
                                                                  : Skeleton2dEventKind::Event});
        }
        return events;
    }
    /// Shapes a 2D light: its height above the plane (world units), which normal-mapped sprites
    /// are shaded from; how far its shadows' edges soften at its radius; and how far it reaches
    /// into the occluders it falls on. False without a 2D light and for a negative value.
    bool set_light_2d_shape(Entity entity, float height, float softness, float penetration) {
        return has_2d_extras() &&
               api().light2d_set_shape(context().host, entity.raw(), height, softness, penetration);
    }

    // ----- ABI 1.51: weather surfaces and the weather an entity feels -----------------------
    //
    // Deep snow and mud at a point (Phase 53f) and the weather through the volumes an entity's
    // tags match (Phase 54a). Zero and empty on an older host, as the Rust SDK.

    /// Whether the host has the ABI 1.51 surface calls and weather_for.
    [[nodiscard]] bool has_weather_surfaces() const { return api().abi_minor >= ACKEE_WEATHER_SURFACES_MINOR; }
    /// How hard the deep snow at a world point holds back something wading through it, 0 to 1:
    /// what a game scales a character's or a vehicle's speed by (the engine slows nothing on its
    /// own). 0 without deep snow.
    [[nodiscard]] float deep_snow_resistance(Vec3 at) const {
        return has_weather_surfaces()
                   ? api().weather_deep_snow_resistance(context().host, AckeeVec3{at.x, at.y, at.z})
                   : 0.0f;
    }
    /// The deep snow's surface above the ground at a world point, metres: the plain snow cover
    /// where there is no deep snow, 0 without the surface simulation.
    [[nodiscard]] float deep_snow_at(Vec3 at) const {
        return has_weather_surfaces() ? api().weather_deep_snow_depth(context().host, AckeeVec3{at.x, at.y, at.z})
                                      : 0.0f;
    }
    /// The mud's rut at a world point, 0 (none) to 1.
    [[nodiscard]] float mud_at(Vec3 at) const {
        return has_weather_surfaces() ? api().weather_mud(context().host, AckeeVec3{at.x, at.y, at.z}) : 0.0f;
    }
    /// The weather an entity feels where it stands, through the volumes its gameplay tags match.
    /// Empty without weather and for an entity that is not placed.
    [[nodiscard]] std::optional<WeatherSample> weather_for(Entity entity) const {
        AckeeWeatherSample out{};
        if (!has_weather_surfaces() || !api().weather_for(context().host, entity.raw(), &out)) {
            return std::nullopt;
        }
        WeatherSample sample;
        sample.cloud_cover = out.cloud_cover;
        sample.cloud_type = out.cloud_type;
        sample.precipitation = out.precipitation;
        sample.kind = static_cast<PrecipitationKind>(out.kind);
        sample.temperature = out.temperature;
        sample.humidity = out.humidity;
        sample.wind_direction = out.wind_direction;
        sample.wind_speed = out.wind_speed;
        sample.fog_density = out.fog_density;
        sample.lightning_rate = out.lightning_rate;
        sample.visibility = out.visibility;
        return sample;
    }

    // ----- ABI 1.51: the far field -----------------------------------------------------------
    //
    // Data layers switched from gameplay and the streaming grid's cells (Phase 77). Points are
    // the world's, relative to a moved origin. On an older host: false, empty, GridCell::None,
    // and world_ready_at true (no grid to wait for), as the Rust SDK.

    /// Whether the host has the ABI 1.51 data layer and streaming grid calls.
    [[nodiscard]] bool has_far_field() const { return api().abi_minor >= ACKEE_FAR_FIELD_MINOR; }
    /// Switches a data layer on or off: its entities come into the world or leave it at the end
    /// of this frame, and data_layer answers with the switch at once. False for a layer the scene
    /// does not declare and on a networked client.
    bool set_data_layer(std::string_view name, bool on) {
        return has_far_field() && api().data_layer_set(context().host, AckeeStr{name.data(), name.size()}, on);
    }
    /// Whether a data layer is on; empty for a layer the scene does not declare.
    [[nodiscard]] std::optional<bool> data_layer(std::string_view name) const {
        if (!has_far_field()) {
            return std::nullopt;
        }
        const std::int32_t on = api().data_layer_get(context().host, AckeeStr{name.data(), name.size()});
        if (on < 0) {
            return std::nullopt;
        }
        return on == 1;
    }
    /// The streaming grid's state for the cell of `layer` under a world point.
    [[nodiscard]] GridCell grid_cell(std::string_view layer, Vec3 at) const {
        if (!has_far_field()) {
            return GridCell::None;
        }
        const std::int32_t state =
            api().grid_cell_state(context().host, AckeeStr{layer.data(), layer.size()}, AckeeVec3{at.x, at.y, at.z});
        return state >= ACKEE_GRID_CELL_IDLE && state <= ACKEE_GRID_CELL_IN_WORLD ? static_cast<GridCell>(state)
                                                                                 : GridCell::None;
    }
    /// Whether every grid layer's cells around a world point are in the world: what a spawn or a
    /// teleport there waits for. True where there is no grid.
    [[nodiscard]] bool world_ready_at(Vec3 at) const {
        return !has_far_field() || api().grid_ready_at(context().host, AckeeVec3{at.x, at.y, at.z});
    }
    /// Whether the grid is holding the game's clock this frame (a due cell is still loading).
    [[nodiscard]] bool world_streaming_held() const {
        return has_far_field() && api().grid_hold_clock(context().host);
    }

    // ----- ABI 1.51: material parameters on one entity ----------------------------------------
    //
    // A graph material's parameters set on one entity, over its instance's values (Phase 74c).
    // The values replicate and record into replays, with or without a renderer. False and empty
    // on an older host, as the Rust SDK.

    /// Whether the host has the ABI 1.51 per-entity material calls.
    [[nodiscard]] bool has_entity_materials() const { return api().abi_minor >= ACKEE_ENTITY_MATERIALS_MINOR; }
    /// Sets a scalar or vector parameter (a scalar reads value[0]) of the graph materials `entity`
    /// is drawn with, over its instance's values. False for a dead entity, an empty name and a
    /// value that is not finite.
    bool set_material_parameter(Entity entity, std::string_view name, const float (&value)[4]) {
        return has_entity_materials() && api().material_entity_parameter_set(context().host, entity.raw(), name.data(),
                                                                            name.size(), value) == ACKEE_OK;
    }
    /// A parameter as `entity` is drawn with it: its own value, else its first graph material's.
    /// Empty where it has neither (and without a renderer, for one it has not set).
    [[nodiscard]] std::optional<std::array<float, 4>> material_parameter(Entity entity, std::string_view name) const {
        if (!has_entity_materials()) {
            return std::nullopt;
        }
        std::array<float, 4> value{};
        if (api().material_entity_parameter_get(context().host, entity.raw(), name.data(), name.size(),
                                                value.data()) != ACKEE_OK) {
            return std::nullopt;
        }
        return value;
    }
    /// Drops `entity`'s own parameters: it is drawn with its instance's again.
    bool clear_material_parameters(Entity entity) {
        return has_entity_materials() &&
               api().material_entity_parameters_clear(context().host, entity.raw()) == ACKEE_OK;
    }

    // ----- ABI 1.51: effects' data channels ------------------------------------------------------
    //
    // An event written to a channel an effect declares (Phase 76d), drained into its pool at the
    // end of the frame, and what the channel did (76f). False and empty on an older host, as the
    // Rust SDK.

    /// Whether the host has the ABI 1.51 data channel calls.
    [[nodiscard]] bool has_fx_channels() const { return api().abi_minor >= ACKEE_FX_CHANNELS_MINOR; }
    /// Writes an event to the data channel `channel`: at `position` (world metres), facing
    /// `normal`, its burst scaled by `strength` (0 to 1). False when no loaded effect declares the
    /// channel and for a position or normal that is not finite.
    bool write_channel(std::string_view channel, Vec3 position, Vec3 normal, float strength = 1.0f) {
        if (!has_fx_channels()) {
            return false;
        }
        const AckeeChannelEvent event{static_cast<std::uint32_t>(sizeof(AckeeChannelEvent)),
                                      AckeeVec3{position.x, position.y, position.z},
                                      AckeeVec3{normal.x, normal.y, normal.z}, strength};
        return api().fx_channel_write(context().host, AckeeStr{channel.data(), channel.size()}, &event);
    }
    /// What the data channel `channel` has done since it was made; empty when no loaded effect
    /// declares it.
    [[nodiscard]] std::optional<ChannelStats> channel_stats(std::string_view channel) const {
        if (!has_fx_channels()) {
            return std::nullopt;
        }
        std::array<std::uint64_t, 5> out{};
        if (!api().fx_channel_stats(context().host, AckeeStr{channel.data(), channel.size()}, out.data())) {
            return std::nullopt;
        }
        return ChannelStats{out[ACKEE_CHANNEL_WRITTEN], out[ACKEE_CHANNEL_TAKEN], out[ACKEE_CHANNEL_CULLED],
                            out[ACKEE_CHANNEL_OVER_BUDGET], out[ACKEE_CHANNEL_PARTICLES]};
    }

    // ----- ABI 1.51: text ----------------------------------------------------------------------
    //
    // What a text field needs of the platform (the IME's composition and where its candidate
    // window goes, the clipboard; Home, End and Delete are `Key`s), styled text and switching the
    // running game's language (Phases 70c, 70d, 70f). On an older host nothing is composed, the
    // clipboard is empty, styled text draws as `ui_text_box` and the language does not switch, as
    // the Rust SDK.

    /// Whether the host has ABI 1.51's text calls.
    [[nodiscard]] bool has_text_extras() const { return api().abi_minor >= ACKEE_TEXT_EXTRAS_MINOR; }
    /// What the IME is composing and has not committed, with its caret in bytes; empty while
    /// nothing is being composed.
    [[nodiscard]] std::optional<Composition> input_composition() const {
        if (!has_text_extras()) {
            return std::nullopt;
        }
        std::uint32_t caret = 0;
        std::string text(64, '\0');
        std::size_t length = api().input_composition(context().host, text.data(), text.size(), &caret);
        if (length > text.size()) {
            text.resize(length);
            length = std::min<std::size_t>(length,
                                           api().input_composition(context().host, text.data(), text.size(), &caret));
        }
        text.resize(length);
        if (text.empty()) {
            return std::nullopt;
        }
        const std::size_t at = std::min<std::size_t>(caret, text.size());
        return Composition{std::move(text), at};
    }
    /// Where the focused text field's caret is, in UI units: the IME puts its candidate window
    /// beside it. Empty lets the platform place it.
    void set_ime_area(std::optional<Rect> area) {
        if (!has_text_extras()) {
            return;
        }
        if (area) {
            const AckeeRect raw = area->to_abi();
            api().input_ime_area(context().host, &raw);
        } else {
            api().input_ime_area(context().host, nullptr);
        }
    }
    /// The clipboard's text: the system's in a windowed game, the run's own elsewhere.
    [[nodiscard]] std::string clipboard() const {
        if (!has_text_extras()) {
            return {};
        }
        std::string text(64, '\0');
        std::size_t length = api().clipboard_get(context().host, text.data(), text.size());
        if (length > text.size()) {
            text.resize(length);
            length = std::min(length, api().clipboard_get(context().host, text.data(), text.size()));
        }
        text.resize(length);
        return text;
    }
    /// Copies `text` to the clipboard (the system's too in a windowed game).
    void set_clipboard(std::string_view text) {
        if (has_text_extras()) {
            api().clipboard_set(context().host, text.data(), text.size());
        }
    }
    /// Draws text as `ui_text_box` does, with a `TextStyle`; as `ui_text_box` on an older host.
    void ui_text_styled(Font font, Vec2 position, float size, float max_width, std::string_view text, Color color,
                        Align align, const TextStyle& style) {
        if (!has_text_extras()) {
            ui_text_box(font, position, size, max_width, text, color, align);
            return;
        }
        const AckeeColor raw = color.to_abi();
        const AckeeTextStyle raw_style = style.to_abi();
        api().ui_text_styled(context().host, font.id, position.x, position.y, size, max_width, &raw,
                             static_cast<std::uint32_t>(align), text.data(), text.size(), &raw_style);
    }
    /// Switches the running game's language (`pt-BR`, `ja`, or the pseudo-locale `qps-ploc`):
    /// every string from now on is in it, and the UI's fonts follow it. False for an empty locale
    /// and a game without strings.
    bool set_locale(std::string_view locale) {
        return has_text_extras() && api().locale_set(context().host, locale.data(), locale.size());
    }

    // ----- ABI 1.51: online --------------------------------------------------------------------
    //
    // A leaderboard's rows asked for and read once they arrive, the store's lobby search, and why
    // the server refused this client (Phases 69b and 69c); outside the run's record, as what a
    // store holds differs between players and days. Nothing is found on an older host, as the
    // Rust SDK.

    /// Whether the host has the ABI 1.51 leaderboard rows, lobby search and refusal.
    [[nodiscard]] bool has_online_extras() const { return api().abi_minor >= ACKEE_ONLINE_EXTRAS_MINOR; }
    /// Asks the store for a range of `board`'s rows; `scores` has them once they arrive. False
    /// without a store and for an empty top range.
    bool request_scores(std::string_view board, ScoreRange range) {
        const auto clamp = [](std::uint32_t n) {
            return static_cast<std::int32_t>(std::min<std::uint32_t>(n, 0x7fffffffu));
        };
        return has_online_extras() && api().leaderboard_request(context().host, board.data(), board.size(), range.kind,
                                                                clamp(range.first_or_before),
                                                                clamp(range.last_or_after));
    }
    /// `board`'s rows as last downloaded, best first; empty until any arrive.
    [[nodiscard]] std::optional<std::vector<LeaderboardEntry>> scores(std::string_view board) const {
        if (!has_online_extras()) {
            return std::nullopt;
        }
        const std::int32_t count = api().leaderboard_count(context().host, board.data(), board.size());
        if (count < 0) {
            return std::nullopt;
        }
        std::vector<LeaderboardEntry> rows;
        for (std::uint32_t index = 0; index < static_cast<std::uint32_t>(count); ++index) {
            LeaderboardEntry row;
            std::string name(64, '\0');
            std::size_t length = 0;
            if (!api().leaderboard_entry(context().host, board.data(), board.size(), index, &row.rank, &row.score,
                                         name.data(), name.size(), &length)) {
                break;
            }
            if (length > name.size()) {
                name.resize(length);
                std::size_t again = 0;
                api().leaderboard_entry(context().host, board.data(), board.size(), index, nullptr, nullptr,
                                        name.data(), name.size(), &again);
                length = std::min(length, again);
            }
            name.resize(length);
            row.name = std::move(name);
            rows.push_back(std::move(row));
        }
        return rows;
    }
    /// The store's lobbies that `query` finds, each with its data under `keys`; empty without a
    /// store or before it answers (search again later), and for more than eight filters.
    std::optional<std::vector<LobbyListing>> search_lobbies(const LobbyQuery& query,
                                                            std::span<const std::string_view> keys = {}) {
        if (!has_online_extras() || query.filters.size() > ACKEE_LOBBY_FILTERS_MAX) {
            return std::nullopt;
        }
        AckeeLobbyQuery raw{};
        raw.filter_count = static_cast<std::uint32_t>(query.filters.size());
        raw.open_slots = query.open_slots;
        raw.distance = static_cast<std::int32_t>(query.distance);
        raw.max_results = query.max_results;
        for (std::size_t i = 0; i < query.filters.size(); ++i) {
            const LobbyFilter& filter = query.filters[i];
            AckeeLobbyFilter& slot = raw.filters[i];
            slot.key = AckeeStr{filter.key.data(), filter.key.size()};
            slot.comparison = static_cast<std::int32_t>(filter.comparison);
            slot.is_number = filter.is_number;
            if (filter.is_number) {
                slot.number = filter.number;
            } else {
                slot.text = AckeeStr{filter.text.data(), filter.text.size()};
            }
        }
        const std::int32_t count = api().lobby_search(context().host, &raw);
        if (count < 0) {
            return std::nullopt;
        }
        std::vector<LobbyListing> found;
        for (std::uint32_t index = 0; index < static_cast<std::uint32_t>(count); ++index) {
            LobbyListing lobby;
            lobby.id = api().lobby_search_result(context().host, index, &lobby.members, &lobby.max_members);
            if (lobby.id == 0) {
                break;
            }
            for (const std::string_view key : keys) {
                std::string value(64, '\0');
                std::size_t length =
                    api().lobby_search_data(context().host, index, key.data(), key.size(), value.data(), value.size());
                if (length > value.size()) {
                    value.resize(length);
                    length = std::min(length, api().lobby_search_data(context().host, index, key.data(), key.size(),
                                                                      value.data(), value.size()));
                }
                value.resize(length);
                if (!value.empty()) {
                    lobby.data.emplace_back(std::string(key), std::move(value));
                }
            }
            found.push_back(std::move(lobby));
        }
        return found;
    }
    /// Why the server refused this client the last time it tried; empty when it was not.
    [[nodiscard]] std::optional<std::string> net_refusal() const {
        if (!has_online_extras()) {
            return std::nullopt;
        }
        std::string why(64, '\0');
        std::size_t length = api().net_refusal(context().host, why.data(), why.size());
        if (length > why.size()) {
            why.resize(length);
            length = std::min(length, api().net_refusal(context().host, why.data(), why.size()));
        }
        why.resize(length);
        if (why.empty()) {
            return std::nullopt;
        }
        return why;
    }

    // ----- ABI 1.51: instruments --------------------------------------------------------------
    //
    // Console variables and commands of the game's own (Phases 85b and 85c), in the engine's one
    // registry beside `r.*` and `net.*`: the console, `--cvar`, profiles and MCP set them. On an
    // older host nothing registers, every variable reads as unknown and no line waits, as the
    // Rust SDK.

    /// Whether the host has ABI 1.51's console variable and command calls.
    [[nodiscard]] bool has_instruments() const { return api().abi_minor >= ACKEE_INSTRUMENTS_MINOR; }
    /// Registers a console variable; values a profile or the command line gave its name before
    /// apply now. False for a bad name, range or default, and a name another definition has.
    bool register_cvar(const CvarDef& def) {
        if (!has_instruments()) {
            return false;
        }
        std::string choices;
        for (std::string_view word : def.choices) {
            if (!choices.empty()) {
                choices += '|';
            }
            choices += word;
        }
        AckeeCvarDesc desc{};
        desc.struct_size = sizeof(AckeeCvarDesc);
        desc.kind = static_cast<std::uint32_t>(def.kind);
        desc.min = def.min;
        desc.max = def.max;
        desc.flags = (def.shipping ? ACKEE_CVAR_SHIPPING : 0u) | (def.cheat ? ACKEE_CVAR_CHEAT : 0u);
        return api().cvar_register(context().host, AckeeStr{def.name.data(), def.name.size()},
                                   AckeeStr{def.default_value.data(), def.default_value.size()},
                                   AckeeStr{def.help.data(), def.help.size()},
                                   AckeeStr{choices.data(), choices.size()}, &desc) == ACKEE_OK;
    }
    /// A flag's value (a switch is false only when `off`); false for any other variable and a
    /// name nothing registered.
    [[nodiscard]] bool cvar_bool(std::string_view name) const {
        return has_instruments() && api().cvar_get_bool(context().host, AckeeStr{name.data(), name.size()});
    }
    /// An int's or a float's value (a flag 1 or 0); empty for any other variable and a name
    /// nothing registered.
    [[nodiscard]] std::optional<double> cvar_number(std::string_view name) const {
        if (!has_instruments()) {
            return std::nullopt;
        }
        const double value = api().cvar_get_number(context().host, AckeeStr{name.data(), name.size()});
        if (value != value) {
            return std::nullopt;
        }
        return value;
    }
    /// Any variable's value as the console shows it; empty for a name nothing registered.
    [[nodiscard]] std::string cvar_text(std::string_view name) const {
        if (!has_instruments()) {
            return {};
        }
        const AckeeStr raw{name.data(), name.size()};
        std::string text(64, '\0');
        std::size_t length = api().cvar_get_text(context().host, raw, text.data(), text.size());
        if (length > text.size()) {
            text.resize(length);
            length = std::min(length, api().cvar_get_text(context().host, raw, text.data(), text.size()));
        }
        text.resize(length);
        return text;
    }
    /// Sets a variable as the console does, from text its kind reads. False for a name nothing
    /// registered, a value it does not take and a development variable in a shipping build.
    bool set_cvar(std::string_view name, std::string_view value) {
        return has_instruments() && api().cvar_set(context().host, AckeeStr{name.data(), name.size()},
                                                   AckeeStr{value.data(), value.size()}) == ACKEE_OK;
    }
    /// Goes up whenever any console variable may have changed; 0 on an older host.
    [[nodiscard]] std::uint64_t cvar_generation() const {
        return has_instruments() ? api().cvar_generation(context().host) : 0;
    }
    /// Registers (or replaces) a console command; `usage` names its arguments for help. False
    /// for a name that is not one word, a built-in's or a variable's.
    bool register_console_command(std::string_view name, std::string_view usage, std::string_view help,
                                  bool cheat = false) {
        return has_instruments() &&
               api().console_command_register(context().host, AckeeStr{name.data(), name.size()},
                                              AckeeStr{usage.data(), usage.size()},
                                              AckeeStr{help.data(), help.size()},
                                              cheat ? ACKEE_CVAR_CHEAT : 0u) == ACKEE_OK;
    }
    /// Takes the oldest line typed for the command `name`: its arguments (the words after the
    /// name, one space apart), or empty when none waits.
    std::optional<std::string> take_console_command(std::string_view name) {
        if (!has_instruments()) {
            return std::nullopt;
        }
        const AckeeStr raw{name.data(), name.size()};
        std::string args(64, '\0');
        std::int64_t length = api().console_command_next(context().host, raw, args.data(), args.size());
        if (length > static_cast<std::int64_t>(args.size())) {
            // Not taken when it did not fit: again with room.
            args.resize(static_cast<std::size_t>(length));
            length = api().console_command_next(context().host, raw, args.data(), args.size());
        }
        if (length < 0) {
            return std::nullopt;
        }
        args.resize(std::min(static_cast<std::size_t>(length), args.size()));
        return args;
    }
    /// Prints a line in the console and the log.
    void console_print(std::string_view line) {
        if (has_instruments()) {
            api().console_print(context().host, AckeeStr{line.data(), line.size()});
        }
    }

    // ----- ABI 1.51: servers -------------------------------------------------------------------
    //
    // Replication groups, dormancy, spectators, network replays and anti-cheat (Phases 88c, 88d
    // and 88e). Which fields go to whom is a property's flags (`ackee::owner_only` and friends).
    // On an older host nothing is grouped, put to sleep, recorded or played, as the Rust SDK.

    /// Whether the host has ABI 1.51's server calls.
    [[nodiscard]] bool has_servers() const { return api().abi_minor >= ACKEE_SERVERS_MINOR; }
    /// Puts a replicated entity in replication groups (a mask of up to 64): it then goes only to
    /// clients that see one of them, and to its owner. 0 takes it out of every group. False for an
    /// entity that is not live and replicated.
    bool net_set_groups(Entity entity, std::uint64_t groups) {
        return has_servers() && api().net_set_groups(context().host, entity.raw(), groups);
    }
    /// The entity's replication groups; 0 for none.
    [[nodiscard]] std::uint64_t net_groups(Entity entity) const {
        return has_servers() ? api().net_groups(context().host, entity.raw()) : 0;
    }
    /// The groups a joined client sees (server only).
    bool net_set_client_groups(std::uint32_t client, std::uint64_t groups) {
        return has_servers() && api().net_set_client_groups(context().host, client, groups);
    }
    /// Puts a replicated entity to sleep or wakes it.
    bool net_set_dormant(Entity entity, bool dormant) {
        return has_servers() && api().net_set_dormant(context().host, entity.raw(), dormant);
    }
    /// Sends a sleeping entity's values as they are now, then sleeps again; false when it is not
    /// asleep.
    bool net_flush_dormancy(Entity entity) {
        return has_servers() && api().net_flush_dormancy(context().host, entity.raw());
    }
    /// Lets every entity through to a joined client, a spectator (server only).
    bool net_set_spectator(std::uint32_t client, bool on) {
        return has_servers() && api().net_set_spectator(context().host, client, on);
    }
    /// Starts recording this server's session: `keyframe_ticks` between whole snapshots (0 for
    /// the default), keeping the last `window_ticks` (0 for everything).
    bool net_record_start(std::uint32_t keyframe_ticks = 0, std::uint32_t window_ticks = 0) {
        return has_servers() && api().net_record_start(context().host, keyframe_ticks, window_ticks);
    }
    /// Writes the recording to `path` under the save directory: the window, recording on, when
    /// one is kept; otherwise everything, and recording stops.
    bool net_record_save(std::string_view path) {
        return has_servers() && api().net_record_save(context().host, path.data(), path.size());
    }
    /// Plays the recording at `path` under the save directory in this world, from its first tick.
    bool net_replay_start(std::string_view path) {
        return has_servers() && api().net_replay_start(context().host, path.data(), path.size());
    }
    /// Moves the playing replay to `tick`; false with none playing.
    bool net_replay_seek(std::uint64_t tick) { return has_servers() && api().net_replay_seek(context().host, tick); }
    /// Ticks played per tick of real time: 1 is real time, 0 pauses.
    void net_replay_set_speed(float speed) {
        if (has_servers()) {
            api().net_replay_set_speed(context().host, speed);
        }
    }
    /// Ends the replay and the session it plays through.
    void net_replay_stop() {
        if (has_servers()) {
            api().net_replay_stop(context().host);
        }
    }
    /// Where the playing replay is; empty with none playing.
    [[nodiscard]] std::optional<ReplayState> net_replay_state() const {
        if (!has_servers()) {
            return std::nullopt;
        }
        AckeeReplayState raw{};
        if (!api().net_replay_state(context().host, &raw)) {
            return std::nullopt;
        }
        return ReplayState{raw.tick, raw.first, raw.last, raw.keyframes, raw.finished};
    }
    /// What the anti-cheat service last found wrong with this machine; empty for nothing.
    [[nodiscard]] std::optional<std::string> net_anti_cheat_violation() const {
        if (!has_servers()) {
            return std::nullopt;
        }
        std::string why(64, '\0');
        std::size_t length = api().net_anti_cheat_violation(context().host, why.data(), why.size());
        if (length > why.size()) {
            why.resize(length);
            length = std::min(length, api().net_anti_cheat_violation(context().host, why.data(), why.size()));
        }
        why.resize(length);
        if (why.empty()) {
            return std::nullopt;
        }
        return why;
    }

    // ----- ABI 1.51: game rules ----------------------------------------------------------------
    //
    // State graphs, abilities, gameplay cameras, the match and its players, values a scene change
    // keeps, and typed records (Phases 87a-87e). A client passes `predicted = true` to
    // `activate_ability` for an activation it guesses at: the server's state confirms it or takes
    // it back, as the engine's own predictions are; a server passes false. On an older host every
    // call answers false, empty, 0 or `AbilityBlocked::Refused`, as the Rust SDK.

    /// Whether the host has ABI 1.51's game rules calls.
    [[nodiscard]] bool has_game_rules() const { return api().abi_minor >= ACKEE_GAME_RULES_MINOR; }
    /// Gives `entity` the state graph at `path` and starts it, replacing any machine it ran; it
    /// takes its first step on the next fixed step. False for a dead entity.
    bool start_state_machine(Entity entity, std::string_view path) {
        return has_game_rules() && api().state_machine_start(context().host, entity.raw(), path.data(), path.size());
    }
    /// Queues an event for `entity`'s machine's next step; false without a machine.
    bool send_state_event(Entity entity, std::string_view event) {
        return has_game_rules() && api().state_machine_send(context().host, entity.raw(), event.data(), event.size());
    }
    /// The state `entity`'s machine is in; empty without one and before its first step.
    [[nodiscard]] std::optional<std::string> current_state(Entity entity) const {
        if (!has_game_rules()) {
            return std::nullopt;
        }
        std::string state(64, '\0');
        std::size_t length = api().state_machine_state(context().host, entity.raw(), state.data(), state.size());
        if (length > state.size()) {
            state.resize(length);
            length = std::min(length, api().state_machine_state(context().host, entity.raw(), state.data(), state.size()));
        }
        state.resize(length);
        if (state.empty()) {
            return std::nullopt;
        }
        return state;
    }
    /// Grants `entity` the ability at `path`; false when it had it, for an ability that does not
    /// load and a dead entity.
    bool grant_ability(Entity entity, std::string_view path) {
        return has_game_rules() && api().ability_grant(context().host, entity.raw(), path.data(), path.size());
    }
    /// Takes an ability away, cancelling it if it runs; false when it was not granted.
    bool revoke_ability(Entity entity, std::string_view path) {
        return has_game_rules() && api().ability_revoke(context().host, entity.raw(), path.data(), path.size());
    }
    /// Activates `entity`'s ability: the activation's id, or why not.
    AbilityActivation activate_ability(Entity entity, std::string_view path, bool predicted = false) {
        if (!has_game_rules()) {
            return {};
        }
        std::uint64_t id = 0;
        const std::int32_t code =
            api().ability_activate(context().host, entity.raw(), path.data(), path.size(), predicted, &id);
        if (code == ACKEE_ABILITY_OK) {
            return AbilityActivation{id, AbilityBlocked::Refused};
        }
        switch (code) {
        case ACKEE_ABILITY_NOT_GRANTED:
        case ACKEE_ABILITY_ACTIVE:
        case ACKEE_ABILITY_MISSING_TAGS:
        case ACKEE_ABILITY_BLOCKED_BY_TAGS:
        case ACKEE_ABILITY_ON_COOLDOWN:
        case ACKEE_ABILITY_CANNOT_AFFORD:
        case ACKEE_ABILITY_MISSING_EFFECT:
            return AbilityActivation{0, static_cast<AbilityBlocked>(code)};
        default:
            return AbilityActivation{0, AbilityBlocked::Refused};
        }
    }
    /// Ends the running activation of an ability, cancelled; false when none ran.
    bool cancel_ability(Entity entity, std::string_view path) {
        return has_game_rules() && api().ability_cancel(context().host, entity.raw(), path.data(), path.size());
    }
    /// Whether `entity`'s ability is running.
    [[nodiscard]] bool ability_active(Entity entity, std::string_view path) const {
        return has_game_rules() && api().ability_active(context().host, entity.raw(), path.data(), path.size());
    }
    /// Sends a gameplay event to `entity`'s abilities; false for an entity without abilities.
    bool send_ability_event(Entity entity, std::string_view event) {
        return has_game_rules() && api().ability_event(context().host, entity.raw(), event.data(), event.size());
    }
    /// Finishes the external task `name` of `entity`'s activations on it: how many were.
    std::uint32_t finish_ability_task(Entity entity, std::string_view name, bool succeeded) {
        return has_game_rules()
                   ? api().ability_finish_task(context().host, entity.raw(), name.data(), name.size(), succeeded)
                   : 0;
    }
    /// Takes the oldest cue `entity`'s abilities played that this has not taken. The engine keeps
    /// the last 256 cues of every entity together, so read them each tick.
    std::optional<AbilityCue> next_ability_cue(Entity entity) {
        if (!has_game_rules()) {
            return std::nullopt;
        }
        std::string text(64, '\0');
        for (;;) {
            AckeeCue raw{};
            const std::int64_t length =
                api().ability_cue_next(context().host, entity.raw(), &raw, text.data(), text.size());
            if (length < 0) {
                return std::nullopt;
            }
            if (static_cast<std::size_t>(length) > text.size()) {
                text.resize(static_cast<std::size_t>(length));
                continue;
            }
            const std::size_t split = std::min<std::size_t>(raw.ability_length, static_cast<std::size_t>(length));
            return AbilityCue{text.substr(0, split), raw.serial,
                              text.substr(split, static_cast<std::size_t>(length) - split), raw.predicted};
        }
    }
    /// Shows `rig`'s view on `camera` from now on, blending from what was shown over `seconds`
    /// (0 cuts). Starts the director the other camera calls need. False for an entity without a rig.
    bool set_view_target(Entity camera, Entity rig, float seconds, CameraBlend blend = CameraBlend::Linear) {
        return has_game_rules() && api().camera_view_target(context().host, camera.raw(), rig.raw(), seconds,
                                                            static_cast<std::uint32_t>(blend));
    }
    /// Shakes the directed camera, `scale` times as hard; false without a director.
    bool shake_camera(const CameraShake& shake, float scale = 1.0f) {
        if (!has_game_rules()) {
            return false;
        }
        AckeeShake raw{};
        raw.struct_size = sizeof(AckeeShake);
        raw.duration = shake.duration;
        raw.frequency = shake.frequency;
        raw.position = AckeeVec3{shake.position.x, shake.position.y, shake.position.z};
        raw.rotation = AckeeVec3{shake.rotation.x, shake.rotation.y, shake.rotation.z};
        raw.blend_out = shake.blend_out;
        raw.seed = shake.seed;
        return api().camera_shake(context().host, &raw, scale);
    }
    /// Lays a modifier over the directed camera's view: its id; empty without a director.
    std::optional<std::uint64_t> add_camera_modifier(const CameraModifier& modifier) {
        if (!has_game_rules()) {
            return std::nullopt;
        }
        AckeeCameraModifier raw{};
        raw.struct_size = sizeof(AckeeCameraModifier);
        raw.fov = modifier.fov;
        raw.offset = AckeeVec3{modifier.offset.x, modifier.offset.y, modifier.offset.z};
        raw.duration = modifier.duration;
        raw.blend_in = modifier.blend_in;
        raw.blend_out = modifier.blend_out;
        const std::uint64_t id = api().camera_modifier_add(context().host, &raw);
        if (id == 0) {
            return std::nullopt;
        }
        return id;
    }
    /// Blends a modifier out; false when it was not there.
    bool remove_camera_modifier(std::uint64_t id) {
        return has_game_rules() && api().camera_modifier_remove(context().host, id);
    }
    /// Turns a rig by degrees, as its look axes would; false for an entity without a loaded rig.
    bool turn_camera_rig(Entity rig, float yaw, float pitch) {
        return has_game_rules() && api().camera_rig_turn(context().host, rig.raw(), yaw, pitch);
    }
    /// A player joins the match, onto the smallest team: their id; empty without a match.
    std::optional<std::uint32_t> join_match(std::string_view name) {
        if (!has_game_rules()) {
            return std::nullopt;
        }
        const std::uint32_t id = api().rules_join(context().host, name.data(), name.size());
        if (id == ACKEE_RULES_NO_PLAYER) {
            return std::nullopt;
        }
        return id;
    }
    /// A player of the match; empty for no such player and no match.
    [[nodiscard]] std::optional<MatchPlayer> match_player(std::uint32_t id) const {
        if (!has_game_rules()) {
            return std::nullopt;
        }
        std::string name(64, '\0');
        std::string team(64, '\0');
        for (;;) {
            AckeePlayerState raw{};
            raw.struct_size = sizeof(AckeePlayerState);
            if (!api().rules_player(context().host, id, &raw, name.data(), name.size(), team.data(), team.size())) {
                return std::nullopt;
            }
            if (raw.name_length > name.size() || raw.team_length > team.size()) {
                name.resize(std::max<std::size_t>(raw.name_length, name.size()));
                team.resize(std::max<std::size_t>(raw.team_length, team.size()));
                continue;
            }
            MatchPlayer player;
            player.id = raw.id;
            player.name = name.substr(0, raw.name_length);
            if (raw.has_team) {
                player.team = team.substr(0, raw.team_length);
            }
            player.score = raw.score;
            player.kills = raw.kills;
            player.deaths = raw.deaths;
            player.alive = raw.alive;
            player.respawn_in = raw.respawn_in;
            return player;
        }
    }
    /// Points for a player (negative takes them away); false for no such player, no match and a
    /// match not playing.
    bool add_score(std::uint32_t player, std::int32_t points) {
        return has_game_rules() && api().rules_score(context().host, player, points);
    }
    /// A player was killed, by another player or by nothing; their pawn is let go of. False for no
    /// such player, one already dead and no match.
    bool player_killed(std::uint32_t victim, std::optional<std::uint32_t> by = std::nullopt) {
        return has_game_rules() &&
               api().rules_killed(context().host, victim, by ? static_cast<std::int64_t>(*by) : -1);
    }
    /// The match's phase; empty without a match.
    [[nodiscard]] std::optional<MatchPhase> match_phase() const {
        if (!has_game_rules()) {
            return std::nullopt;
        }
        const std::uint32_t phase = api().rules_phase(context().host);
        if (phase < ACKEE_MATCH_WAITING || phase > ACKEE_MATCH_ENDED) {
            return std::nullopt;
        }
        return static_cast<MatchPhase>(phase);
    }
    /// A player possesses `pawn`, letting go of any pawn they had; false for a dead entity.
    bool possess(std::uint32_t player, Entity pawn) {
        return has_game_rules() && api().pawn_possess(context().host, player, pawn.raw());
    }
    /// The pawn a player possesses.
    [[nodiscard]] std::optional<Entity> pawn_of(std::uint32_t player) const {
        if (!has_game_rules()) {
            return std::nullopt;
        }
        const AckeeEntity pawn = api().pawn_of(context().host, player);
        if (pawn.index == 0 && pawn.generation == 0) {
            return std::nullopt;
        }
        return Entity{pawn};
    }
    /// Keeps a named value across scene changes; false for a float that is not finite.
    bool persist(std::string_view name, const PersistValue& value) {
        if (!has_game_rules()) {
            return false;
        }
        AckeePersistValue raw{};
        std::string_view text;
        if (const bool* b = std::get_if<bool>(&value)) {
            raw.kind = ACKEE_PERSIST_BOOL;
            raw.boolean = *b;
        } else if (const std::int64_t* i = std::get_if<std::int64_t>(&value)) {
            raw.kind = ACKEE_PERSIST_INT;
            raw.integer = *i;
        } else if (const double* f = std::get_if<double>(&value)) {
            raw.kind = ACKEE_PERSIST_FLOAT;
            raw.number = *f;
        } else {
            raw.kind = ACKEE_PERSIST_TEXT;
            text = std::get<std::string>(value);
        }
        return api().persist_set(context().host, name.data(), name.size(), &raw, text.data(), text.size());
    }
    /// Forgets a kept value; false when it was not kept.
    bool forget_persisted(std::string_view name) {
        const AckeePersistValue raw{};
        return has_game_rules() && api().persist_set(context().host, name.data(), name.size(), &raw, nullptr, 0);
    }
    /// A value kept across scene changes.
    [[nodiscard]] std::optional<PersistValue> persisted(std::string_view name) const {
        if (!has_game_rules()) {
            return std::nullopt;
        }
        std::string text(64, '\0');
        for (;;) {
            AckeePersistValue raw{};
            const std::int64_t length =
                api().persist_get(context().host, name.data(), name.size(), &raw, text.data(), text.size());
            if (length < 0) {
                return std::nullopt;
            }
            if (static_cast<std::size_t>(length) > text.size()) {
                text.resize(static_cast<std::size_t>(length));
                continue;
            }
            switch (raw.kind) {
            case ACKEE_PERSIST_BOOL:
                return PersistValue{raw.boolean};
            case ACKEE_PERSIST_INT:
                return PersistValue{std::int64_t{raw.integer}};
            case ACKEE_PERSIST_FLOAT:
                return PersistValue{raw.number};
            case ACKEE_PERSIST_TEXT:
                return PersistValue{text.substr(0, static_cast<std::size_t>(length))};
            default:
                return std::nullopt;
            }
        }
    }
    /// Saves a record of the schema at `schema` to the save slot `slot`, on the engine's worker:
    /// every field the schema has, of its type, in any order. False for a schema that does not
    /// load and a record it refuses.
    bool save_record(std::string_view schema, std::string_view slot, std::span<const RecordField> fields) {
        if (!has_game_rules()) {
            return false;
        }
        std::string text;
        std::vector<AckeeRecordField> raw;
        raw.reserve(fields.size());
        const auto put = [&text](std::string_view piece, std::uint32_t& start, std::uint32_t& length) {
            start = static_cast<std::uint32_t>(text.size());
            length = static_cast<std::uint32_t>(piece.size());
            text += piece;
        };
        for (const RecordField& field : fields) {
            AckeeRecordField out{};
            put(field.name, out.name_start, out.name_length);
            if (const bool* b = std::get_if<bool>(&field.value)) {
                out.type_ = ACKEE_RECORD_BOOL;
                out.boolean = *b;
            } else if (const std::int64_t* i = std::get_if<std::int64_t>(&field.value)) {
                out.type_ = ACKEE_RECORD_INT;
                out.integer = *i;
            } else if (const double* f = std::get_if<double>(&field.value)) {
                out.type_ = ACKEE_RECORD_FLOAT;
                out.number = *f;
            } else if (const std::string* t = std::get_if<std::string>(&field.value)) {
                out.type_ = ACKEE_RECORD_TEXT;
                put(*t, out.text_start, out.text_length);
            } else {
                std::string joined;
                bool first = true;
                for (const std::string& item : std::get<std::vector<std::string>>(field.value)) {
                    if (!first) {
                        joined += '\n';
                    }
                    first = false;
                    joined += item;
                }
                out.type_ = ACKEE_RECORD_TEXT_LIST;
                put(joined, out.text_start, out.text_length);
            }
            raw.push_back(out);
        }
        return api().record_save(context().host, schema.data(), schema.size(), slot.data(), slot.size(), raw.data(),
                                 static_cast<std::uint32_t>(raw.size()), text.data(), text.size());
    }
    /// `save_record` with the fields written in place: `{{"coins", std::int64_t{42}}, ...}`.
    bool save_record(std::string_view schema, std::string_view slot, std::initializer_list<RecordField> fields) {
        return save_record(schema, slot, std::span<const RecordField>(fields.begin(), fields.size()));
    }
    /// Reads the record in `slot`, migrated to the schema's version (a save still being written is
    /// waited for). Empty for a schema that does not load, a missing or damaged record, one of
    /// another kind or newer than the schema.
    [[nodiscard]] std::optional<Record> load_record(std::string_view schema, std::string_view slot) const {
        if (!has_game_rules()) {
            return std::nullopt;
        }
        std::vector<AckeeRecordField> raw(16);
        std::string text(256, '\0');
        for (;;) {
            std::size_t text_length = 0;
            std::uint32_t written_at = 0;
            const std::int32_t count = api().record_load(
                context().host, schema.data(), schema.size(), slot.data(), slot.size(), raw.data(),
                static_cast<std::uint32_t>(raw.size()), text.data(), text.size(), &text_length, &written_at);
            if (count < 0) {
                return std::nullopt;
            }
            if (static_cast<std::size_t>(count) > raw.size() || text_length > text.size()) {
                raw.resize(std::max<std::size_t>(static_cast<std::size_t>(count), raw.size()));
                text.resize(std::max(text_length, text.size()));
                continue;
            }
            const std::string_view all(text.data(), text_length);
            const auto range = [&all](std::uint32_t start, std::uint32_t length) -> std::optional<std::string> {
                if (start > all.size() || length > all.size() - start) {
                    return std::nullopt;
                }
                return std::string(all.substr(start, length));
            };
            Record record;
            record.written_at = written_at;
            for (std::size_t i = 0; i < static_cast<std::size_t>(count); ++i) {
                const AckeeRecordField& field = raw[i];
                std::optional<std::string> name = range(field.name_start, field.name_length);
                if (!name) {
                    return std::nullopt;
                }
                RecordValue value;
                switch (field.type_) {
                case ACKEE_RECORD_BOOL:
                    value = field.boolean;
                    break;
                case ACKEE_RECORD_INT:
                    value = std::int64_t{field.integer};
                    break;
                case ACKEE_RECORD_FLOAT:
                    value = field.number;
                    break;
                case ACKEE_RECORD_TEXT: {
                    std::optional<std::string> t = range(field.text_start, field.text_length);
                    if (!t) {
                        return std::nullopt;
                    }
                    value = std::move(*t);
                    break;
                }
                case ACKEE_RECORD_TEXT_LIST: {
                    std::optional<std::string> t = range(field.text_start, field.text_length);
                    if (!t) {
                        return std::nullopt;
                    }
                    std::vector<std::string> items;
                    if (!t->empty()) {
                        std::size_t from = 0;
                        for (;;) {
                            const std::size_t at = t->find('\n', from);
                            items.push_back(t->substr(from, at == std::string::npos ? std::string::npos : at - from));
                            if (at == std::string::npos) {
                                break;
                            }
                            from = at + 1;
                        }
                    }
                    value = std::move(items);
                    break;
                }
                default:
                    return std::nullopt;
                }
                record.fields.emplace_back(std::move(*name), std::move(value));
            }
            return record;
        }
    }

    // ----- ABI 1.51: the mix desk --------------------------------------------------------------
    //
    // Control buses, any sound on the beat, a positional sound's shape, the project's attenuation
    // curves, headphones and middleware (Phase 83). Each change applies at the end of the frame
    // with the loops, in order. False, empty or a dead sound on an older host, as the Rust SDK.

    /// Whether the host has the ABI 1.51 mix desk calls.
    [[nodiscard]] bool has_mix_desk() const { return api().abi_minor >= ACKEE_MIX_DESK_MINOR; }
    /// Sets the value control bus `name` (`source = "value"`) at the end of the frame. False for a
    /// name that is no value control bus and a value that is not finite.
    bool set_control(std::string_view name, float value) {
        return has_mix_desk() && api().audio_control_set(context().host, AckeeStr{name.data(), name.size()}, value);
    }
    /// Opens (`on`) or closes the envelope control bus `name`'s gate at the end of the frame. False
    /// for a name that is no envelope control bus.
    bool gate_control(std::string_view name, bool on) {
        return has_mix_desk() && api().audio_control_gate(context().host, AckeeStr{name.data(), name.size()}, on);
    }
    /// The control bus `name`'s value now (a set or a gate asked for this frame shows from the
    /// next); empty for a name no control bus has.
    [[nodiscard]] std::optional<float> control(std::string_view name) const {
        if (!has_mix_desk()) {
            return std::nullopt;
        }
        const float value = api().audio_control_get(context().host, AckeeStr{name.data(), name.size()});
        if (std::isnan(value)) {
            return std::nullopt;
        }
        return value;
    }
    /// Plays the sound at `path` once on `bus` at `volume`, starting on the music's next beat or
    /// bar (`at`), at once with no music; a dead sound when it was refused.
    Sound play_on_beat(Bus bus, std::string_view path, float volume = 1.0f, Quantize at = Quantize::Beat) {
        if (!has_mix_desk()) {
            return Sound{};
        }
        return Sound{api().sound_play_quantized(context().host, static_cast<std::uint32_t>(bus),
                                                AckeeStr{path.data(), path.size()}, volume,
                                                static_cast<std::uint32_t>(at))};
    }
    /// Gives a positional sound a shape at the end of the frame (`SoundShape::point()` makes it a
    /// point again). False for a dead sound and a value that is not finite.
    bool set_sound_shape(Sound sound, const SoundShape& shape) {
        if (!has_mix_desk()) {
            return false;
        }
        const AckeeSoundShape raw = shape.to_abi();
        return api().sound_shape_set(context().host, sound.handle, &raw);
    }
    /// The rolloff that falls as the project's attenuation curve `name` draws
    /// (`[[audio.attenuation]]`); empty for a name no curve has.
    [[nodiscard]] std::optional<Rolloff> find_audio_curve(std::string_view name) const {
        if (!has_mix_desk()) {
            return std::nullopt;
        }
        const std::int32_t curve = api().audio_curve_find(context().host, AckeeStr{name.data(), name.size()});
        if (curve < 0 || curve > 255) {
            return std::nullopt;
        }
        return rolloff_curve(static_cast<std::uint8_t>(curve));
    }
    /// Binaural sound for headphones on or off, kept in the player's settings; positional sounds
    /// started from the end of the frame are heard through it.
    void set_headphones(bool on) {
        if (has_mix_desk()) {
            api().audio_hrtf_set(context().host, on);
        }
    }
    /// Whether sound is binaural (the player's setting, else the project's).
    [[nodiscard]] bool headphones() const { return has_mix_desk() && api().audio_hrtf_get(context().host); }
    /// Posts the middleware event `event` at the end of the frame, on `on` (an entity the engine
    /// then places as a middleware object every frame) or on no object. The engine's number for
    /// it, to stop it with; empty without middleware and for an entity that is not alive. Not in
    /// the game report.
    std::optional<std::uint32_t> post_middleware_event(std::string_view event,
                                                       std::optional<Entity> on = std::nullopt) {
        if (!has_mix_desk()) {
            return std::nullopt;
        }
        const AckeeEntity object = on ? on->raw() : AckeeEntity{0, 0};
        const std::uint32_t id =
            api().audio_middleware_post(context().host, AckeeStr{event.data(), event.size()}, object);
        if (id == 0) {
            return std::nullopt;
        }
        return id;
    }
    /// Stops a posted middleware event, fading over `fade` seconds.
    void stop_middleware_event(std::uint32_t playing, float fade = 0.0f) {
        if (has_mix_desk()) {
            api().audio_middleware_stop(context().host, playing, fade);
        }
    }
    /// Sets the middleware parameter (FMOD) or RTPC (Wwise) `name` on `on`, or globally, at the end
    /// of the frame.
    void set_middleware_parameter(std::string_view name, float value, std::optional<Entity> on = std::nullopt) {
        if (has_mix_desk()) {
            const AckeeEntity object = on ? on->raw() : AckeeEntity{0, 0};
            api().audio_middleware_parameter(context().host, AckeeStr{name.data(), name.size()}, value, object);
        }
    }

    // ----- ABI 1.51: splines -------------------------------------------------------------------
    //
    // The curve of an entity's `spline` section at run time (Phase 78b), in the world through the
    // entity's transform: distances are world metres along it. Empty on an older host, as the
    // Rust SDK.

    /// Whether the host has the ABI 1.51 spline calls.
    [[nodiscard]] bool has_splines() const { return api().abi_minor >= ACKEE_SPLINES_MINOR; }
    /// The frame `distance` metres along `entity`'s spline (clamped to its ends, or wrapped round a
    /// closed one), in the world; empty for an entity without a spline and a distance that is not
    /// finite.
    [[nodiscard]] std::optional<SplineFrame> spline_at(Entity entity, float distance) const {
        if (!has_splines()) {
            return std::nullopt;
        }
        AckeeSplineFrame out{};
        if (!api().spline_sample(context().host, entity.raw(), distance, &out)) {
            return std::nullopt;
        }
        const auto v = [](AckeeVec3 a) { return Vec3{a.x, a.y, a.z}; };
        return SplineFrame{v(out.position), v(out.forward), v(out.right), v(out.up)};
    }
    /// `entity`'s spline's length in world metres; empty for an entity without one.
    [[nodiscard]] std::optional<float> spline_length(Entity entity) const {
        if (!has_splines()) {
            return std::nullopt;
        }
        const float length = api().spline_length(context().host, entity.raw());
        if (!(length >= 0.0f)) {
            return std::nullopt;
        }
        return length;
    }
    /// How far along `entity`'s spline (world metres from its start) the point of it nearest
    /// `point` is; empty for an entity without one.
    [[nodiscard]] std::optional<float> spline_nearest(Entity entity, Vec3 point) const {
        if (!has_splines()) {
            return std::nullopt;
        }
        const float distance =
            api().spline_nearest(context().host, entity.raw(), AckeeVec3{point.x, point.y, point.z});
        if (!(distance >= 0.0f)) {
            return std::nullopt;
        }
        return distance;
    }

    // ----- ABI 1.51: animators -----------------------------------------------------------------
    //
    // Phase 80 from gameplay: a clip's float curves, notify states that are open, linked layers,
    // warping root motion onto a target, the first motion-matching node's choice, and whether an
    // entity can play a clip. Notify states themselves are clip events (`animation_events`).
    // Empty or false on an older host, as the Rust SDK.

    /// Whether the host has the ABI 1.51 animators' calls.
    [[nodiscard]] bool has_animators() const { return api().abi_minor >= ACKEE_ANIMATORS_MINOR; }
    /// The float curve `name`'s value as of `entity`'s graph's last tick (the playing clips' mean
    /// by weight); empty for an entity with no graph and a curve no playing clip carries.
    [[nodiscard]] std::optional<float> animation_curve(Entity entity, std::string_view name) const {
        if (!has_animators()) {
            return std::nullopt;
        }
        float value = 0.0f;
        if (!api().animation_curve(context().host, entity.raw(), name.data(), name.size(), &value)) {
            return std::nullopt;
        }
        return value;
    }
    /// Whether the notify state `state` is open on `entity`'s graph now (begun, not ended).
    [[nodiscard]] bool animation_notify_active(Entity entity, std::string_view state) const {
        return has_animators() &&
               api().animation_notify_active(context().host, entity.raw(), state.data(), state.size());
    }
    /// Links one of the character file's `layers` from the graph's next tick (the last linked
    /// wins); false for no graph and a layer the file has not got.
    bool link_animation_layer(Entity entity, std::string_view layer) {
        return has_animators() &&
               api().animation_link_layer(context().host, entity.raw(), layer.data(), layer.size()) == ACKEE_OK;
    }
    /// Unlinks a linked layer; false for no graph and a layer that is not linked.
    bool unlink_animation_layer(Entity entity, std::string_view layer) {
        return has_animators() &&
               api().animation_unlink_layer(context().host, entity.raw(), layer.data(), layer.size()) == ACKEE_OK;
    }
    /// Warps `entity`'s root motion onto `position` (its transform's space) over the next
    /// `seconds`, so it arrives there as the time runs out; setting `name` again moves the target.
    /// False for no graph, root motion off, an empty name, values not finite and `seconds` not
    /// above zero.
    bool set_warp_target(Entity entity, std::string_view name, Vec3 position, float seconds) {
        return has_animators() &&
               api().animation_warp_target(context().host, entity.raw(), name.data(), name.size(),
                                           AckeeVec3{position.x, position.y, position.z}, seconds) == ACKEE_OK;
    }
    /// Stops the warp `name`; false for no graph and a name that is not set.
    bool clear_warp(Entity entity, std::string_view name) {
        return has_animators() &&
               api().animation_clear_warp(context().host, entity.raw(), name.data(), name.size()) == ACKEE_OK;
    }
    /// What `entity`'s graph's first motion-matching node chose on its last tick. The first ask
    /// starts writing the entity's ticks down, so it answers from the next tick; empty for no
    /// graph, no motion-matching node, and until then.
    std::optional<MatchState> motion_match_state(Entity entity) {
        if (!has_animators()) {
            return std::nullopt;
        }
        AckeeMatchState raw{};
        std::string clip(64, '\0');
        if (!api().animation_match_state(context().host, entity.raw(), &raw, clip.data(), clip.size())) {
            return std::nullopt;
        }
        if (raw.clip_length > clip.size()) {
            clip.resize(raw.clip_length);
            if (!api().animation_match_state(context().host, entity.raw(), &raw, clip.data(), clip.size())) {
                return std::nullopt;
            }
        }
        clip.resize(std::min<std::size_t>(raw.clip_length, clip.size()));
        return MatchState{std::move(clip), raw.time, raw.cost, raw.searched, raw.switched};
    }
    /// Whether `entity` can play the clip `clip` (`play_animation` would take it); false for an
    /// entity with no animator.
    [[nodiscard]] bool has_clip(Entity entity, std::string_view clip) const {
        return has_animators() &&
               api().animation_has_clip(context().host, entity.raw(), AckeeStr{clip.data(), clip.size()});
    }

    // ----- ABI 1.51: procedural volumes ---------------------------------------------------------
    //
    // Runtime procedural volumes (Phases 79c and 79d): the cells a volume holds, the cells to hold
    // instead of those round the streaming sources, the instances near a point, an instance's
    // point key and removing an instance for good. Empty or false for an entity that is not a
    // runtime volume and on an older host, as the Rust SDK.

    /// Whether the host has the ABI 1.51 procedural calls.
    [[nodiscard]] bool has_procedural() const { return api().abi_minor >= ACKEE_PROCEDURAL_MINOR; }
    /// The cells the runtime volume `volume` holds now, in cell order.
    [[nodiscard]] std::vector<ProceduralCell> procedural_cells(Entity volume) const {
        std::vector<ProceduralCell> out;
        if (!has_procedural()) {
            return out;
        }
        std::vector<AckeeProceduralCell> raw(16);
        for (;;) {
            const std::uint32_t count = api().procedural_cells(context().host, volume.raw(), raw.data(),
                                                               static_cast<std::uint32_t>(raw.size()));
            if (count <= raw.size()) {
                raw.resize(count);
                break;
            }
            raw.resize(count);
        }
        out.reserve(raw.size());
        for (const AckeeProceduralCell& c : raw) {
            out.push_back(ProceduralCell{CellXZ{c.cell.x, c.cell.z}, c.hash});
        }
        return out;
    }
    /// Gives the runtime volume the cells to hold, in the order to make them, in place of the
    /// cells round the streaming sources (from the end of the frame).
    bool request_procedural_cells(Entity volume, std::span<const CellXZ> cells) {
        if (!has_procedural()) {
            return false;
        }
        std::vector<AckeeCellXZ> raw;
        raw.reserve(cells.size());
        for (const CellXZ& c : cells) {
            raw.push_back(AckeeCellXZ{c.x, c.z});
        }
        return api().procedural_request_cells(context().host, volume.raw(), raw.data(),
                                              static_cast<std::uint32_t>(raw.size()));
    }
    bool request_procedural_cells(Entity volume, std::initializer_list<CellXZ> cells) {
        return request_procedural_cells(volume, std::span<const CellXZ>(cells.begin(), cells.size()));
    }
    /// Hands the runtime volume back to the streaming sources.
    bool follow_streaming_sources(Entity volume) {
        return has_procedural() && api().procedural_follow_sources(context().host, volume.raw());
    }
    /// The instances the runtime volume has spawned within `radius` metres of `center`, nearest
    /// first.
    [[nodiscard]] std::vector<Entity> procedural_near(Entity volume, Vec3 center, float radius) const {
        std::vector<Entity> out;
        if (!has_procedural()) {
            return out;
        }
        std::vector<AckeeEntity> raw(32);
        const AckeeVec3 at{center.x, center.y, center.z};
        for (;;) {
            const std::uint32_t count = api().procedural_instances_near(
                context().host, volume.raw(), at, radius, raw.data(), static_cast<std::uint32_t>(raw.size()));
            if (count <= raw.size()) {
                raw.resize(count);
                break;
            }
            raw.resize(count);
        }
        out.reserve(raw.size());
        for (const AckeeEntity& e : raw) {
            out.emplace_back(e);
        }
        return out;
    }
    /// The key of the point a generated instance stands on (the `#<key>` of its name); empty for
    /// an entity that is not one.
    [[nodiscard]] std::optional<std::uint64_t> procedural_key(Entity entity) const {
        if (!has_procedural()) {
            return std::nullopt;
        }
        const std::uint64_t key = api().procedural_point_key(context().host, entity.raw());
        if (key == 0) {
            return std::nullopt;
        }
        return key;
    }
    /// Removes the instance `key` from the runtime volume for good (the cell made again leaves it
    /// out); the instance is despawned at the end of the frame if its cell is held.
    bool procedural_remove(Entity volume, std::uint64_t key) {
        return has_procedural() && api().procedural_remove(context().host, volume.raw(), key);
    }

    // ----- ABI 1.51: spawning with values -------------------------------------------------------
    //
    // A prefab whose gameplay components' fields are set from the start (Phase 91): a spawned
    // prefab's components are added at the end of the frame, so `set_field` straight after
    // `spawn_prefab` finds nothing to set. The null entity on an older host.

    /// Whether the host has `spawn_prefab_with`.
    [[nodiscard]] bool has_spawn_with() const { return api().abi_minor >= ACKEE_SPAWN_WITH_MINOR; }
    /// Spawns a prefab as `spawn_prefab` does, with each override set on its gameplay components
    /// as they are added, before any of them ticks. The null entity (nothing spawned) for a type
    /// or field the host does not know and a value of the wrong type.
    Entity spawn_prefab_with(std::string_view path, const Transform& transform, std::span<const FieldOverride> fields) {
        if (!has_spawn_with()) {
            return Entity{};
        }
        const AckeeTransform raw = transform.to_abi();
        std::vector<AckeeStr> names;
        std::vector<AckeeValue> values;
        names.reserve(fields.size() * 2);
        values.reserve(fields.size());
        for (const FieldOverride& f : fields) {
            names.push_back(AckeeStr{f.component.data(), f.component.size()});
            names.push_back(AckeeStr{f.field.data(), f.field.size()});
            values.push_back(f.value);
        }
        return Entity{api().prefab_spawn_with(context().host, path.data(), path.size(), &raw, names.data(),
                                              static_cast<std::uint32_t>(fields.size()), values.data(),
                                              static_cast<std::uint32_t>(values.size()))};
    }
    Entity spawn_prefab_with(std::string_view path, const Transform& transform, std::initializer_list<FieldOverride> fields) {
        return spawn_prefab_with(path, transform, std::span<const FieldOverride>(fields.begin(), fields.size()));
    }

    // ----- ABI 1.51: cinematics ----------------------------------------------------------------
    //
    // Pausing, seeking and binding the sequences `play_sequence` starts (the same handles), one
    // shot alone, the fade, cinematic rigs and the take recorder (Phase 81), all on the fixed
    // tick. False, empty or 0 on an older host, as the Rust SDK.

    /// Whether the host has the ABI 1.51 cinematics calls.
    [[nodiscard]] bool has_cinematics() const { return api().abi_minor >= ACKEE_CINEMATICS_MINOR; }
    /// Holds a playing sequence where it is (`paused`), or lets it go on: held, its moments and
    /// tracks stop moving and its fade, takes' poses and cameras stay. Paused before its first
    /// tick, it does not start until let go. False for a sequence not playing.
    bool pause_sequence(SequenceHandle sequence, bool paused) {
        return has_cinematics() && api().sequence_pause(context().host, sequence.handle, paused);
    }
    /// Jumps a playing sequence to `seconds`: on its next tick its tracks are written at that time
    /// and only the moments exactly at it happen, none of those skipped over; then it goes on from
    /// there (paused, it stays there). A time past its end ends it. False for a sequence not
    /// playing and a time that is not finite or below 0.
    bool seek_sequence(SequenceHandle sequence, float seconds) {
        return has_cinematics() && api().sequence_seek(context().host, sequence.handle, seconds);
    }
    /// Before the sequence's first tick, plays every track naming `path` (and the paths under it,
    /// found under `e`) on `e` instead. False once it has started, for a path none of its tracks
    /// names and a dead entity.
    bool bind_sequence(SequenceHandle sequence, std::string_view path, Entity e) {
        return has_cinematics() &&
               api().sequence_bind(context().host, sequence.handle, AckeeStr{path.data(), path.size()}, e.raw());
    }
    /// Plays the shot `shot` of the `*.sequence.ron` at `path` alone: from the shot's start on the
    /// next fixed tick, stopped at its end. An empty handle for a sequence that does not load and a
    /// shot it has not got.
    SequenceHandle play_shot(std::string_view path, std::string_view shot) {
        if (!has_cinematics()) {
            return SequenceHandle{};
        }
        return SequenceHandle{api().sequence_play_shot(context().host, AckeeStr{path.data(), path.size()},
                                                       AckeeStr{shot.data(), shot.size()})};
    }
    /// How far a sequence's fade covers the frame now, 0 (clear) to 1; 0 without one.
    [[nodiscard]] float screen_fade() const {
        return has_cinematics() ? api().sequence_fade(context().host) : 0.0f;
    }
    /// Sets a keyable number of the cinematic rig on `camera`, as a sequence's track keys it; the
    /// camera moves on the next fixed step. False for an entity with no rig and a value that is
    /// not finite.
    bool set_cine_camera(Entity camera, CineControl control, float value) {
        return has_cinematics() &&
               api().cine_camera_set(context().host, camera.raw(), static_cast<std::uint32_t>(control), value);
    }
    /// A keyable number of the cinematic rig on `camera`; empty for an entity with no rig.
    [[nodiscard]] std::optional<float> cine_camera(Entity camera, CineControl control) const {
        if (!has_cinematics()) {
            return std::nullopt;
        }
        const float value = api().cine_camera_get(context().host, camera.raw(), static_cast<std::uint32_t>(control));
        if (std::isnan(value)) {
            return std::nullopt;
        }
        return value;
    }
    /// Aims the rig on `camera` at the entity at the path `target` from the next fixed step, its
    /// aim closing most of the gap in `lag` seconds; an empty `target` stops it aiming. False for
    /// an entity with no rig and a lag that is not finite or below 0.
    bool cine_look_at(Entity camera, std::string_view target, float lag = 0.0f) {
        return has_cinematics() &&
               api().cine_camera_look_at(context().host, camera.raw(), AckeeStr{target.data(), target.size()}, lag);
    }
    /// Focuses the rig on `camera`'s lens on the entity at the path `target`, `offset` metres
    /// further, closing most of the gap in `lag` seconds; an empty `target` stops it focusing.
    /// False for an entity with no rig and an offset or a lag that is not finite (or a lag below 0).
    bool cine_focus_on(Entity camera, std::string_view target, float offset = 0.0f, float lag = 0.0f) {
        return has_cinematics() && api().cine_camera_focus_on(context().host, camera.raw(),
                                                              AckeeStr{target.data(), target.size()}, offset, lag);
    }
    /// Starts recording a take of the entities at the paths `targets` (none: every named top-level
    /// entity): their transforms and the camera, at the end of every fixed tick. False while a take
    /// records.
    bool record_take(std::span<const std::string_view> targets) {
        if (!has_cinematics()) {
            return false;
        }
        std::vector<AckeeStr> raw;
        raw.reserve(targets.size());
        for (std::string_view t : targets) {
            raw.push_back(AckeeStr{t.data(), t.size()});
        }
        return api().take_record_start(context().host, raw.data(), raw.size());
    }
    bool record_take(std::initializer_list<std::string_view> targets) {
        return record_take(std::span<const std::string_view>(targets.begin(), targets.size()));
    }
    /// Stops the take and writes it to `path` under the save directory as a sequence (relative,
    /// without `..`, ending in `.sequence.ron`). False with no take recording and for such a path
    /// (which leaves it recording).
    bool stop_take(std::string_view path) {
        return has_cinematics() && api().take_record_stop(context().host, AckeeStr{path.data(), path.size()});
    }

    // ----- ABI 1.51: ui designer ---------------------------------------------------------------
    //
    // Text assets, which `ackee::layout::Ui::load` reads a layout with and `reload_if_changed`
    // reloads it with, and layouts the engine holds itself, by handle, on a stack of screens of
    // its own (what graphs draw with), laid out and drawn with the Rust SDK's layout code and
    // widget kit, so they draw what this SDK's `Ui` draws (Phase 82). False, empty or nothing on
    // an older host, as the Rust SDK.

    /// Whether the host has the ABI 1.51 UI designer calls.
    [[nodiscard]] bool has_ui_designer() const { return api().abi_minor >= ACKEE_UI_DESIGNER_MINOR; }
    /// The UTF-8 text asset at `path` (relative to the asset directory; from a mounted pack or the
    /// disk). Empty for a file that is not there, a path that is absolute or goes up, and a file
    /// that is not UTF-8.
    [[nodiscard]] std::optional<std::string> read_asset_text(std::string_view path) const {
        if (!has_ui_designer()) {
            return std::nullopt;
        }
        std::string text(4096, '\0');
        // A file that grows between the asking and the reading is read again, a few times.
        for (int attempt = 0; attempt < 4; ++attempt) {
            const std::size_t length =
                api().asset_read_text(context().host, path.data(), path.size(), text.data(), text.size());
            if (length == ACKEE_ASSET_MISSING) {
                return std::nullopt;
            }
            if (length <= text.size()) {
                text.resize(length);
                return text;
            }
            text.resize(length);
        }
        return std::nullopt;
    }
    /// A number that changes whenever the asset at `path` changes (1 the first time it is asked of,
    /// one more each time it is found changed): what `Ui::reload_if_changed` watches. Empty for a
    /// file that is not there.
    [[nodiscard]] std::optional<std::uint64_t> asset_generation(std::string_view path) const {
        if (!has_ui_designer()) {
            return std::nullopt;
        }
        const std::uint64_t generation = api().asset_generation(context().host, path.data(), path.size());
        if (generation == 0) {
            return std::nullopt;
        }
        return generation;
    }
    /// Opens the `*.ui.ron` layout at `path` as one the engine holds and draws (reloaded in place
    /// when its file changes). An empty handle when the file does not read or is not a layout.
    LayoutHandle open_layout(std::string_view path) {
        if (!has_ui_designer()) {
            return LayoutHandle{};
        }
        return LayoutHandle{api().ui_layout_open(context().host, path.data(), path.size())};
    }
    /// Closes a layout the engine holds, taking it off the stack of screens if it is on it.
    bool close_layout(LayoutHandle layout) {
        return has_ui_designer() && api().ui_layout_close(context().host, layout.handle);
    }
    /// Sets a value the layout reads to a number. False for a layout not open and an empty name.
    bool set_layout_number(LayoutHandle layout, std::string_view name, double value) {
        return has_ui_designer() &&
               api().ui_layout_set_number(context().host, layout.handle, AckeeStr{name.data(), name.size()}, value);
    }
    /// Sets a value the layout reads to text.
    bool set_layout_text(LayoutHandle layout, std::string_view name, std::string_view value) {
        return has_ui_designer() && api().ui_layout_set_text(context().host, layout.handle,
                                                             AckeeStr{name.data(), name.size()},
                                                             AckeeStr{value.data(), value.size()});
    }
    /// Sets a value the layout reads to a bool.
    bool set_layout_bool(LayoutHandle layout, std::string_view name, bool value) {
        return has_ui_designer() &&
               api().ui_layout_set_bool(context().host, layout.handle, AckeeStr{name.data(), name.size()}, value);
    }
    /// A value of the layout as a number (a bool is 1 or 0; text and a value not set are 0). Empty
    /// for a layout not open.
    [[nodiscard]] std::optional<double> layout_number(LayoutHandle layout, std::string_view name) const {
        if (!has_ui_designer()) {
            return std::nullopt;
        }
        const double value =
            api().ui_layout_get_number(context().host, layout.handle, AckeeStr{name.data(), name.size()});
        if (std::isnan(value)) {
            return std::nullopt;
        }
        return value;
    }
    /// A value of the layout as text (a text field's); empty for one that is not text.
    [[nodiscard]] std::string layout_text(LayoutHandle layout, std::string_view name) const {
        if (!has_ui_designer()) {
            return {};
        }
        const AckeeStr key{name.data(), name.size()};
        std::string text(64, '\0');
        std::size_t length = api().ui_layout_get_text(context().host, layout.handle, key, text.data(), text.size());
        if (length > text.size()) {
            text.resize(length);
            length = std::min(length,
                              api().ui_layout_get_text(context().host, layout.handle, key, text.data(), text.size()));
        }
        text.resize(length);
        return text;
    }
    /// Draws the layout with its theme `theme` (the base styles for an empty or unknown name).
    bool set_layout_theme(LayoutHandle layout, std::string_view theme) {
        return has_ui_designer() &&
               api().ui_layout_set_theme(context().host, layout.handle, AckeeStr{theme.data(), theme.size()});
    }
    /// Starts one of the layout's animations. False for an animation it has not got.
    bool play_layout_animation(LayoutHandle layout, std::string_view animation) {
        return has_ui_designer() &&
               api().ui_layout_play(context().host, layout.handle, AckeeStr{animation.data(), animation.size()});
    }
    /// Tweens the layout to one of its states. False for a state it has not got.
    bool go_to_layout_state(LayoutHandle layout, std::string_view state) {
        return has_ui_designer() &&
               api().ui_layout_go_to(context().host, layout.handle, AckeeStr{state.data(), state.size()});
    }
    /// Draws the layout this frame as `ackee::layout::Ui::draw` does, with the engine's input,
    /// after reloading its file if it changed and moving its animations on by the frame's time
    /// (once a frame). Whether the player asked to go back.
    bool draw_layout(LayoutHandle layout) {
        return has_ui_designer() && api().ui_layout_draw(context().host, layout.handle);
    }
    /// Whether the node with the id `id` was used in the layout's last draw.
    [[nodiscard]] bool layout_fired(LayoutHandle layout, std::string_view id) const {
        return has_ui_designer() &&
               api().ui_layout_fired(context().host, layout.handle, AckeeStr{id.data(), id.size()});
    }
    /// Opens a layout the engine holds as the screen `name` on top of the engine's stack of
    /// screens. False for a layout not open, one already on the stack and an empty name.
    bool push_screen(LayoutHandle layout, std::string_view name) {
        return has_ui_designer() &&
               api().ui_screen_push(context().host, layout.handle, AckeeStr{name.data(), name.size()});
    }
    /// Closes the engine's top screen (its layout stays open). False with no screen.
    bool pop_screen() { return has_ui_designer() && api().ui_screen_pop(context().host); }
    /// The name of the engine's top screen; empty with no screen.
    [[nodiscard]] std::optional<std::string> top_screen() const {
        if (!has_ui_designer()) {
            return std::nullopt;
        }
        std::string name(64, '\0');
        std::size_t length = api().ui_screen_top(context().host, name.data(), name.size());
        if (length > name.size()) {
            name.resize(length);
            length = std::min(length, api().ui_screen_top(context().host, name.data(), name.size()));
        }
        name.resize(length);
        if (name.empty()) {
            return std::nullopt;
        }
        return name;
    }
    /// Draws the engine's stack of screens as `ackee::layout::Screens::draw` does. Whether back
    /// closed the top screen.
    bool draw_screens() { return has_ui_designer() && api().ui_screens_draw(context().host); }

    // ----- ABI 1.51: low latency --------------------------------------------------------------
    //
    // The window's low latency mode (ADR 0126), NVIDIA Reflex where the machine has it: which
    // technology it would run on and why there is none, the mode asked for (kept on any machine
    // with a renderer and acted on where a technology is available; the graphics settings call it
    // `low_latency` by name) and the latency figures. None, false or off on an older host, as the
    // Rust SDK.

    /// Whether the host has the ABI 1.51 low latency calls.
    [[nodiscard]] bool has_low_latency() const { return api().abi_minor >= ACKEE_LOW_LATENCY_MINOR; }
    /// The technology the window's low latency mode would run on; empty where it has none (a GPU
    /// or a driver without one, a game without a window: `low_latency_reason` says which) and for
    /// a technology newer than this SDK.
    [[nodiscard]] std::optional<LatencyTechnology> low_latency_technology() const {
        if (!has_low_latency()) {
            return std::nullopt;
        }
        switch (api().low_latency_technology(context().host)) {
        case ACKEE_LATENCY_TECH_NVIDIA_REFLEX:
            return LatencyTechnology::NvidiaReflex;
        default:
            return std::nullopt;
        }
    }
    /// Why the window has no low latency mode, for a menu to show beside the greyed setting; empty
    /// where a technology is available.
    [[nodiscard]] std::optional<std::string> low_latency_reason() const {
        if (!has_low_latency()) {
            return std::nullopt;
        }
        std::string out(64, '\0');
        std::size_t length = api().low_latency_reason(context().host, out.data(), out.size());
        if (length > out.size()) {
            out.resize(length);
            length = std::min(length, api().low_latency_reason(context().host, out.data(), out.size()));
        }
        out.resize(length);
        if (out.empty()) {
            return std::nullopt;
        }
        return out;
    }
    /// Asks for a low latency mode. It is kept on any machine with a renderer and acted on where a
    /// technology is available, from the next frame. False without a renderer and for a value that
    /// is not a mode.
    bool set_low_latency(LowLatencyMode mode) {
        return has_low_latency() && api().low_latency_set(context().host, static_cast<std::uint32_t>(mode));
    }
    /// The low latency mode asked for; off without a renderer.
    [[nodiscard]] LowLatencyMode low_latency() const {
        if (!has_low_latency()) {
            return LowLatencyMode::Off;
        }
        switch (api().low_latency_get(context().host)) {
        case ACKEE_LOW_LATENCY_ON:
            return LowLatencyMode::On;
        case ACKEE_LOW_LATENCY_BOOST:
            return LowLatencyMode::Boost;
        default:
            return LowLatencyMode::Off;
        }
    }
    /// The latest latency figures; empty before the first frame was presented and without a
    /// renderer.
    [[nodiscard]] std::optional<LatencyReport> latency_report() const {
        if (!has_low_latency()) {
            return std::nullopt;
        }
        AckeeLatencyReport raw{};
        raw.struct_size = sizeof(AckeeLatencyReport);
        if (!api().latency_report(context().host, &raw)) {
            return std::nullopt;
        }
        LatencyReport report;
        report.frame = raw.frame;
        report.input_to_present_ms = raw.input_to_present_ms;
        if (raw.driver_frames != 0) {
            report.driver = DriverLatency{raw.driver_frames,    raw.driver_total_ms, raw.driver_game_ms,
                                          raw.driver_render_ms, raw.simulation_ms,   raw.render_submit_ms,
                                          raw.present_ms,       raw.driver_ms,       raw.os_render_queue_ms,
                                          raw.gpu_render_ms};
        }
        return report;
    }

    // ----- ABI 1.49: what the phases since 1.44 left for a call -------------------------------
    //
    // Host migration switched from gameplay, why the store is off, deleting a save, the sky's
    // image and night, the equalisers, the lens drops, an action's bindings, widgets for a screen
    // reader, a world canvas's depth test, a crowd's bands, impostors and an entity's particles.
    // Each answers false, none, empty or zero, and does nothing, on an older host: as the Rust SDK.

    /// Whether the host switches host migration from gameplay.
    [[nodiscard]] bool has_host_migration() const { return api().abi_minor >= ACKEE_HOST_MIGRATION_MINOR; }
    /// Switches host migration for the relay sessions joined from now on, and for the running relay
    /// client session where it can come back. The setting is kept either way; whether a running
    /// session took it.
    bool net_set_host_migration(bool on) {
        return has_host_migration() && api().net_set_host_migration(context().host, on);
    }
    /// Whether host migration is on for relay sessions.
    [[nodiscard]] bool net_host_migration() const {
        return has_host_migration() && api().net_host_migration(context().host);
    }

    /// Whether the host says why the store is off.
    [[nodiscard]] bool has_services_reason() const { return api().abi_minor >= ACKEE_SERVICES_REASON_MINOR; }
    /// Why the store's services (Steam, or any other) are off, for a menu to show; none when they
    /// are on.
    [[nodiscard]] std::optional<std::string> platform_services_reason() const {
        if (!has_services_reason()) {
            return std::nullopt;
        }
        std::string out(64, '\0');
        std::size_t length = api().platform_services_reason(context().host, out.data(), out.size());
        if (length > out.size()) {
            out.resize(length);
            length = std::min(length, api().platform_services_reason(context().host, out.data(), out.size()));
        }
        out.resize(length);
        if (out.empty()) {
            return std::nullopt;
        }
        return out;
    }

    /// Whether the host deletes save slots.
    [[nodiscard]] bool has_save_delete() const { return api().abi_minor >= ACKEE_SAVE_DELETE_MINOR; }
    /// Deletes a save slot, its backup and its copy in the store's cloud storage, at once. Whether
    /// there was anything to delete.
    bool delete_save(std::string_view slot) {
        return has_save_delete() && api().save_delete(context().host, slot.data(), slot.size());
    }

    /// Whether the host has the sky image's weight and the night.
    [[nodiscard]] bool has_sky_night() const { return api().abi_minor >= ACKEE_SKY_NIGHT_MINOR; }
    /// How much of the scene's sky image shows under the computed sky, 0 to 1, from the end of the
    /// frame (a render volume may still override it).
    void sky_image_weight(float weight) {
        if (has_sky_night()) {
            api().sky_image_weight(context().host, weight);
        }
    }
    /// The night over the computed sky, from the end of the frame: the Milky Way's brightness (0 to
    /// 4, 0 for none) and whether the moon is lit by its phase rather than drawn flat.
    void sky_night(float milky_way, bool moon_phase) {
        if (has_sky_night()) {
            api().sky_night_set(context().host, milky_way, moon_phase);
        }
    }

    /// Whether the host has the equalisers.
    [[nodiscard]] bool has_eq() const { return api().abi_minor >= ACKEE_EQ_MINOR; }
    /// Eases one band of `bus`'s equaliser to `freq_hz` (20 to 20,000), `gain_db` (-24 to 24) and
    /// `q` (0.1 to 10) over `seconds`; the bus's filters stay as they are. False for a bus there
    /// isn't and a value that is not finite.
    bool set_bus_eq(Bus bus, EqBand band, float freq_hz, float gain_db, float q, float seconds = 0.0f) {
        return has_eq() && api().audio_bus_eq_set(context().host, static_cast<std::uint32_t>(bus),
                                                  static_cast<std::uint32_t>(band), freq_hz, gain_db, q,
                                                  seconds) == ACKEE_OK;
    }
    /// The same for a loop's or a container's voice, under whatever occlusion does to it.
    bool set_sound_eq(Sound sound, EqBand band, float freq_hz, float gain_db, float q, float seconds = 0.0f) {
        return has_eq() && api().sound_eq_set(context().host, sound.handle, static_cast<std::uint32_t>(band),
                                              freq_hz, gain_db, q, seconds) == ACKEE_OK;
    }

    /// Whether the host switches the lens drops from gameplay.
    [[nodiscard]] bool has_lens_drops() const { return api().abi_minor >= ACKEE_LENS_DROPS_MINOR; }
    /// Lets the weather's drops run down the camera's lens, or stops them.
    void set_lens_drops(bool enabled) {
        if (has_lens_drops()) {
            api().weather_lens_drops_set(context().host, enabled);
        }
    }
    /// Whether the lens drops are on.
    [[nodiscard]] bool lens_drops() const { return has_lens_drops() && api().weather_lens_drops_get(context().host); }

    /// Whether the host reads and sets an action's bindings.
    [[nodiscard]] bool has_input_bindings() const { return api().abi_minor >= ACKEE_BINDINGS_MINOR; }
    /// An action's bindings as the player has them -- their own, or the input map's -- in a context
    /// (`""` for the map's own actions). Empty for an action there isn't.
    [[nodiscard]] std::vector<InputBinding> input_bindings(std::string_view context_name,
                                                           std::string_view action) const {
        std::vector<InputBinding> out;
        if (!has_input_bindings()) {
            return out;
        }
        const auto call = [&](AckeeBinding* buffer, std::uint32_t capacity) {
            return api().input_bindings_get(context().host, context_name.data(), context_name.size(),
                                            action.data(), action.size(), buffer, capacity);
        };
        const std::uint32_t count = call(nullptr, 0);
        std::vector<AckeeBinding> raw(count);
        raw.resize(std::min(call(raw.data(), count), count));
        for (const AckeeBinding& binding : raw) {
            if (const std::optional<InputBinding> known = InputBinding::from_raw(binding)) {
                out.push_back(*known);
            }
        }
        return out;
    }
    /// Gives an action the player's own bindings, saved with their others for their next run (none
    /// unbinds it). False for an empty action and a binding the host refuses (`other_key()`, a
    /// threshold not between 0 and 1).
    bool set_input_bindings(std::string_view context_name, std::string_view action,
                            std::span<const InputBinding> bindings) {
        if (!has_input_bindings()) {
            return false;
        }
        std::vector<AckeeBinding> raw;
        raw.reserve(bindings.size());
        for (const InputBinding& binding : bindings) {
            raw.push_back(binding.raw());
        }
        return api().input_bindings_set(context().host, context_name.data(), context_name.size(), action.data(),
                                        action.size(), raw.data(), static_cast<std::uint32_t>(raw.size()));
    }

    /// Whether the host hears about widgets for a screen reader and sets a world canvas's depth test.
    [[nodiscard]] bool has_accessible() const { return api().abi_minor >= ACKEE_ACCESSIBLE_MINOR; }
    /// Tells a screen reader about a widget drawn this frame: its role, the label it reads and
    /// whether it has the focus. The widget kit does this for every widget it draws.
    void ui_accessible(AccessRole role, std::string_view label, bool focused) {
        if (has_accessible()) {
            api().ui_accessible(context().host, static_cast<std::uint32_t>(role), label.data(), label.size(),
                                focused);
        }
    }
    /// Whether an entity's world canvas is hidden by what is in front of it (`true`) or drawn over
    /// the scene. False for an entity without one.
    bool set_world_canvas_depth_test(Entity canvas, bool depth_test) {
        return has_accessible() && api().ui_world_canvas_depth_test(context().host, canvas.raw(), depth_test);
    }

    /// Whether the host sets and reads a crowd's distance bands.
    [[nodiscard]] bool has_crowd_bands() const { return api().abi_minor >= ACKEE_CROWD_BANDS_MINOR; }
    /// A crowd's distance bands; a crowd whose scene gave none answers `FLT_MAX` for both (every
    /// member plays every frame at any distance). None for an entity that is not a crowd.
    [[nodiscard]] std::optional<CrowdBands> crowd_bands(Entity crowd) const {
        AckeeCrowdBands out{};
        if (!has_crowd_bands() || !api().crowd_bands_get(context().host, crowd.raw(), &out)) {
            return std::nullopt;
        }
        return CrowdBands{out.near_distance, out.mid_distance, out.cull_distance};
    }
    /// Sets a crowd's distance bands. False for an entity that is not a crowd, and bands that are
    /// not finite or not in order.
    bool set_crowd_bands(Entity crowd, CrowdBands bands) {
        const AckeeCrowdBands raw{bands.near_distance, bands.mid_distance, bands.cull_distance};
        return has_crowd_bands() && api().crowd_bands_set(context().host, crowd.raw(), &raw);
    }

    /// Whether the host sets and clears impostors.
    [[nodiscard]] bool has_impostors() const { return api().abi_minor >= ACKEE_IMPOSTOR_MINOR; }
    /// Draws an entity's model as an impostor past a distance, baked from the model when the
    /// renderer next can; one it had is replaced. False for a dead entity, and an impostor whose
    /// numbers are not finite or whose frames or resolution are 0.
    bool set_impostor(Entity entity, Impostor impostor) {
        const AckeeImpostor raw{impostor.distance,   impostor.fade,
                                impostor.frames,     impostor.resolution,
                                impostor.hemisphere ? 1u : 0u, impostor.shadows ? 1u : 0u};
        return has_impostors() && api().impostor_set(context().host, entity.raw(), &raw);
    }
    /// Draws an entity's model whole again at every distance. False when it had no impostor.
    bool clear_impostor(Entity entity) { return has_impostors() && api().impostor_clear(context().host, entity.raw()); }

    /// Whether the host counts and hashes an entity's particles.
    [[nodiscard]] bool has_particle_state() const { return api().abi_minor >= ACKEE_PARTICLE_STATE_MINOR; }
    /// How many particles an entity's emitter and its sub-emitters have alive.
    [[nodiscard]] std::uint32_t particle_count(Entity entity) const {
        return has_particle_state() ? api().particle_count(context().host, entity.raw()) : 0;
    }
    /// A hash of an entity's particles, as the game report hashes an emitter's, for comparing two
    /// runs; 0 for an entity without an emitter.
    [[nodiscard]] std::uint64_t particle_state_hash(Entity entity) const {
        return has_particle_state() ? api().particle_state_hash(context().host, entity.raw()) : 0;
    }

    // ----- ABI 1.48: crowd agents --------------------------------------------------------------
    //
    // A crowd with a `walk` section steps its members as agents, each walking to a goal round the
    // blocked ground and the other agents. An agent is named by its id, which is its own until it
    // is removed; a freed id is reused, lowest first, by the next agent added, and a removed
    // agent's member stays standing where it was. Places are relative to the crowd's entity and
    // on its ground: the y given is ignored and the y read back is 0. On an older host no entity
    // is a walking crowd: as the Rust SDK.

    /// Whether the host has the ABI 1.48 calls.
    [[nodiscard]] bool has_crowd_agents() const { return api().abi_minor >= ACKEE_CROWD_AGENTS_MINOR; }
    /// How many agents a walking crowd has; 0 for an entity that is not one.
    [[nodiscard]] std::uint32_t crowd_agent_count(Entity crowd) const {
        return has_crowd_agents() ? api().crowd_agent_count(context().host, crowd.raw()) : 0;
    }
    /// How many of a walking crowd's agents have arrived at their goals.
    [[nodiscard]] std::uint32_t crowd_arrived_count(Entity crowd) const {
        return has_crowd_agents() ? api().crowd_arrived_count(context().host, crowd.raw()) : 0;
    }
    /// Adds an agent at `at` walking to `goal`; its id. None for an entity that is not a walking
    /// crowd.
    std::optional<std::uint32_t> add_crowd_agent(Entity crowd, Vec3 at, Vec3 goal) {
        if (!has_crowd_agents()) {
            return std::nullopt;
        }
        const AckeeVec3 raw_at{at.x, at.y, at.z};
        const AckeeVec3 raw_goal{goal.x, goal.y, goal.z};
        const std::uint32_t agent = api().crowd_agent_add(context().host, crowd.raw(), &raw_at, &raw_goal);
        if (agent == ACKEE_NO_CROWD_AGENT) {
            return std::nullopt;
        }
        return agent;
    }
    /// Removes an agent. False for an id that is not one of the crowd's agents.
    bool remove_crowd_agent(Entity crowd, std::uint32_t agent) {
        return has_crowd_agents() && api().crowd_agent_remove(context().host, crowd.raw(), agent);
    }
    /// Sends an agent to a new goal; it walks again even if it had arrived. False for an id that is
    /// not one of the crowd's agents.
    bool set_crowd_agent_goal(Entity crowd, std::uint32_t agent, Vec3 goal) {
        const AckeeVec3 raw{goal.x, goal.y, goal.z};
        return has_crowd_agents() && api().crowd_agent_set_goal(context().host, crowd.raw(), agent, &raw);
    }
    /// An agent of a walking crowd.
    [[nodiscard]] std::optional<CrowdAgent> crowd_agent(Entity crowd, std::uint32_t agent) const {
        AckeeCrowdAgent out{};
        if (!has_crowd_agents() || !api().crowd_agent(context().host, crowd.raw(), agent, &out)) {
            return std::nullopt;
        }
        return CrowdAgent{Vec3{out.position.x, out.position.y, out.position.z},
                          Vec3{out.velocity.x, out.velocity.y, out.velocity.z},
                          Vec3{out.goal.x, out.goal.y, out.goal.z}, out.arrived != 0, out.band};
    }

    // ----- ABI 1.47: required components and observers ---------------------------------------
    //
    // A component can bring the components it needs, and a component's function can observe what
    // happens to entities. Components are named as gameplay names them elsewhere: a module's
    // component (`module.Type`, or a short name only one module uses), or an engine component by
    // its name (`Transform`, `PointLight`). An observer's function takes one `ackee::Entity`, the
    // one the trigger happened to; the engine calls it at the start of its next update or fixed
    // update after the trigger, in the order the triggers happened and, for one trigger, in the
    // order the observers were added. Additions, changes and events are seen at the end of the
    // stage they happen in, and removals at once, but every call waits for that next update: by
    // the time a removal's observer runs, the component, or the whole entity if it was
    // despawned, is gone, so the observer cannot read it. A changed observer is not called for
    // its own writes. On an older host nothing can be required or observed: as the Rust SDK.

    /// Whether the host has the ABI 1.47 calls.
    [[nodiscard]] bool has_reactivity() const { return api().abi_minor >= ACKEE_REACTIVITY_MINOR; }
    /// From now on, whenever `component` is added to an entity that lacks `required`, a `required`
    /// with its defaults is added too, at once. False for a name the engine does not know, an engine
    /// component it cannot add with its defaults, and a component requiring itself.
    bool require_component(std::string_view component, std::string_view required) {
        return has_reactivity()
            && api().component_require(context().host, component.data(), component.size(), required.data(),
                                       required.size());
    }
    /// Calls the function `function` of the component `component` on `observer` with the entity a
    /// trigger happens to, each time it happens: `kind` says what is watched, `subject` the component
    /// (added, changed, removed) or the event. The function must take one `ackee::Entity`. The
    /// observer's id, for `stop_observing`; none when refused: a dead `observer` or one without the
    /// component, a function that does not take one entity, or an unknown component or empty event
    /// to watch. The observer also ends when its entity is despawned.
    std::optional<std::uint32_t> observe(Entity observer, std::string_view component, std::string_view function,
                                         Observe kind, std::string_view subject) {
        if (!has_reactivity()) {
            return std::nullopt;
        }
        const std::uint32_t id =
            api().observer_add(context().host, observer.raw(), component.data(), component.size(), function.data(),
                               function.size(), static_cast<std::uint32_t>(kind), subject.data(), subject.size());
        if (id == 0) {
            return std::nullopt;
        }
        return id;
    }
    /// Ends an observer; calls it has already queued are dropped. False for an id that is not an
    /// observer.
    bool stop_observing(std::uint32_t id) { return has_reactivity() && api().observer_remove(context().host, id); }
    /// Triggers the event `event` on `e`, for the observers of `Observe::event` with that name at the
    /// end of the stage. False for a dead entity or an empty name.
    bool trigger_event(Entity e, std::string_view event) {
        return has_reactivity() && api().event_trigger(context().host, e.raw(), event.data(), event.size());
    }
    /// Whether the host has the ABI 1.58 triggers and events with data (ADR 0158).
    [[nodiscard]] bool has_triggers() const { return api().abi_minor >= ACKEE_TRIGGERS_MINOR; }
    /// Raises the event `event` with `data` (plain data, copied) on `e`, or on the whole world for
    /// the null entity: systems with `ackee::on_event(event)` run when their stage next does, and
    /// observers of it on the entity at the end of the stage. False for an empty name, a dead
    /// entity, more than `ACKEE_EVENT_MAX_DATA` bytes, and on an older host.
    template <class T>
    bool send_event(Entity e, std::string_view event, const T& data) {
        static_assert(std::is_trivially_copyable_v<T>, "an event carries plain data");
        return has_triggers() && api().event_send(context().host, e.raw(), event.data(), event.size(),
                                                  reinterpret_cast<const std::uint8_t*>(&data),
                                                  static_cast<std::uint32_t>(sizeof(T)));
    }
    bool send_event(Entity e, std::string_view event) {
        return has_triggers() &&
               api().event_send(context().host, e.raw(), event.data(), event.size(), nullptr, 0);
    }

    // ----- ABI 1.46: full-body IK -------------------------------------------------------------
    //
    // A humanoid with a rig can have its whole body reach for targets. The effectors are `hips`,
    // `head`, `left_hand`, `right_hand`, `left_foot` and `right_foot`; their targets are in world
    // space and converted into the character's space every fixed tick. The body is solved on the
    // fixed tick after the animation graph and after the rig's limb targets, look-ats and feet, so
    // an effector's joint ends where it says. On an older host no entity has a full body to solve:
    // as the Rust SDK.

    /// Whether the host has the ABI 1.46 calls.
    [[nodiscard]] bool has_full_body() const { return api().abi_minor >= ACKEE_FULL_BODY_MINOR; }
    /// Pulls an effector towards a world-space position, and towards a rotation where one is given
    /// (none keeps the joint's own). `weight` is how much of the way there it goes; zero releases
    /// it. False for an entity whose skeleton is not a humanoid with a rig and an effector that is
    /// not one of the six.
    bool set_effector(Entity e, std::string_view effector, Vec3 position, std::optional<Quat> rotation,
                      float weight) {
        if (!has_full_body()) {
            return false;
        }
        const AckeeVec3 raw_position{position.x, position.y, position.z};
        const AckeeQuat raw_rotation =
            rotation ? AckeeQuat{rotation->x, rotation->y, rotation->z, rotation->w} : AckeeQuat{};
        return api().fbik_set_effector(context().host, e.raw(), effector.data(), effector.size(), &raw_position,
                                       rotation ? &raw_rotation : nullptr, weight);
    }
    /// Holds an effector's joint where the animation puts it, by `weight`, while the rest of the
    /// body reaches.
    bool pin_effector(Entity e, std::string_view effector, float weight) {
        return has_full_body()
            && api().fbik_pin_effector(context().host, e.raw(), effector.data(), effector.size(), weight);
    }
    /// Releases an effector, so the animation alone decides where its joint is again.
    bool clear_effector(Entity e, std::string_view effector) {
        return has_full_body() && api().fbik_clear_effector(context().host, e.raw(), effector.data(), effector.size());
    }
    /// How stiff a joint is, 0 to 1, and how far it may turn from the animation, in degrees (180 is
    /// no limit). False for a joint the solver does not know.
    bool set_ik_joint(Entity e, std::string_view joint, float stiffness, float max_degrees) {
        return has_full_body()
            && api().fbik_set_joint(context().host, e.raw(), joint.data(), joint.size(), stiffness, max_degrees);
    }
    /// How much of the gap a hand cannot reach the body closes by moving the hips (`body_pull`) and
    /// by leaning the spine (`lean`), each 0 to 1.
    bool set_ik_body(Entity e, float body_pull, float lean) {
        return has_full_body() && api().fbik_set_body(context().host, e.raw(), body_pull, lean);
    }
    /// How far an effector ended from its target at the last solve, in metres; none before it has
    /// been solved.
    [[nodiscard]] std::optional<float> effector_error(Entity e, std::string_view effector) const {
        float error = 0.0f;
        if (!has_full_body()
            || !api().fbik_effector_error(context().host, e.raw(), effector.data(), effector.size(), &error)) {
            return std::nullopt;
        }
        return error;
    }

    // ----- ABI 1.45: synths -------------------------------------------------------------------
    //
    // A synth is a `*.synth.ron` graph the engine plays on the audio thread, named by the
    // handle its play call returns; its parameters and triggers by the names its graph gives
    // them. On an older host nothing plays: as the Rust SDK.

    /// Whether the host has the ABI 1.45 calls.
    [[nodiscard]] bool has_synths() const { return api().abi_minor >= ACKEE_SYNTH_MINOR; }
    /// Starts a synth heard everywhere at once.
    std::optional<SynthHandle> play_synth(std::string_view path, float volume) {
        if (!has_synths()) {
            return std::nullopt;
        }
        const std::uint32_t synth = api().synth_play(context().host, path.data(), path.size(), volume);
        if (synth == 0) {
            return std::nullopt;
        }
        return SynthHandle{synth};
    }
    /// Starts a synth heard from a point in the world.
    std::optional<SynthHandle> play_synth_at(std::string_view path, Vec3 position, float volume) {
        if (!has_synths()) {
            return std::nullopt;
        }
        const AckeeVec3 at{position.x, position.y, position.z};
        const std::uint32_t synth = api().synth_play_at(context().host, path.data(), path.size(), &at, volume);
        if (synth == 0) {
            return std::nullopt;
        }
        return SynthHandle{synth};
    }
    /// Sets a parameter by name.
    bool set_synth_parameter(SynthHandle synth, std::string_view parameter, float value) {
        return has_synths()
            && api().synth_set(context().host, synth.handle, parameter.data(), parameter.size(), value);
    }
    /// A parameter as gameplay last set it (its default before that).
    [[nodiscard]] std::optional<float> synth_parameter(SynthHandle synth, std::string_view parameter) const {
        float value = 0.0f;
        if (!has_synths() || !api().synth_get(context().host, synth.handle, parameter.data(), parameter.size(), &value)) {
            return std::nullopt;
        }
        return value;
    }
    /// Fires a trigger by name.
    bool fire_synth_trigger(SynthHandle synth, std::string_view trigger) {
        return has_synths() && api().synth_trigger(context().host, synth.handle, trigger.data(), trigger.size());
    }
    /// Moves where a synth is heard from.
    bool set_synth_position(SynthHandle synth, Vec3 position) {
        const AckeeVec3 at{position.x, position.y, position.z};
        return has_synths() && api().synth_set_position(context().host, synth.handle, &at);
    }
    /// Fades a synth out over `seconds` and ends it.
    bool stop_synth(SynthHandle synth, float seconds) {
        return has_synths() && api().synth_stop(context().host, synth.handle, seconds);
    }
    /// Whether a synth is playing: started and not stopped.
    [[nodiscard]] bool synth_playing(SynthHandle synth) const {
        return has_synths() && api().synth_playing(context().host, synth.handle);
    }

    // ----- ABI 1.44: crowds and post effects ------------------------------------------------
    //
    // A crowd is one entity drawing many members of a baked mesh in one draw, each playing a
    // clip of its own; members play on by the fixed step. Post effects are the game's own
    // full-screen shaders, named by their files' stems, their parameters by the names their
    // `*.post.ron` gives them. On an older host no entity is a crowd and no effect is there: as
    // the Rust SDK.

    /// Whether the host has the ABI 1.44 calls.
    [[nodiscard]] bool has_render_extras() const { return api().abi_minor >= ACKEE_RENDER_EXTRAS_MINOR; }
    /// A member as the ABI carries it.
    static AckeeVatMember raw_member(const CrowdMember& m) {
        return AckeeVatMember{AckeeVec3{m.position.x, m.position.y, m.position.z}, m.yaw, m.scale, m.clip, m.time,
                              m.speed};
    }
    /// How many members a crowd has; 0 for an entity that is not one.
    [[nodiscard]] std::uint32_t crowd_member_count(Entity crowd) const {
        return has_render_extras() ? api().vat_member_count(context().host, crowd.raw()) : 0;
    }
    /// A member of a crowd.
    [[nodiscard]] std::optional<CrowdMember> crowd_member(Entity crowd, std::uint32_t member) const {
        AckeeVatMember out{};
        if (!has_render_extras() || !api().vat_member(context().host, crowd.raw(), member, &out)) {
            return std::nullopt;
        }
        return CrowdMember{Vec3{out.position.x, out.position.y, out.position.z}, out.yaw, out.scale, out.clip,
                           out.time, out.speed};
    }
    /// Replaces a member. False for a member past the end or a clip the crowd does not have.
    bool set_crowd_member(Entity crowd, std::uint32_t member, const CrowdMember& value) {
        const AckeeVatMember raw = raw_member(value);
        return has_render_extras() && api().vat_set_member(context().host, crowd.raw(), member, &raw);
    }
    /// Adds a member; its index.
    std::optional<std::uint32_t> add_crowd_member(Entity crowd, const CrowdMember& value) {
        if (!has_render_extras()) {
            return std::nullopt;
        }
        const AckeeVatMember raw = raw_member(value);
        const std::uint32_t index = api().vat_add_member(context().host, crowd.raw(), &raw);
        if (index == ACKEE_NO_MEMBER) {
            return std::nullopt;
        }
        return index;
    }
    /// Plays a clip by name on a member, from `time` seconds at `speed` times its rate.
    bool play_crowd_clip(Entity crowd, std::uint32_t member, std::string_view clip, float time, float speed) {
        return has_render_extras()
            && api().vat_play(context().host, crowd.raw(), member, clip.data(), clip.size(), time, speed);
    }
    /// Sets a post effect's parameter from the next frame on.
    bool set_post_effect_parameter(std::string_view effect, std::string_view parameter,
                                   const std::array<float, 4>& value) {
        return has_render_extras()
            && api().post_effect_set(context().host, effect.data(), effect.size(), parameter.data(),
                                     parameter.size(), value[0], value[1], value[2], value[3]);
    }
    /// A post effect's parameter.
    [[nodiscard]] std::optional<std::array<float, 4>> post_effect_parameter(std::string_view effect,
                                                                           std::string_view parameter) const {
        std::array<float, 4> value{};
        if (!has_render_extras()
            || !api().post_effect_get(context().host, effect.data(), effect.size(), parameter.data(),
                                      parameter.size(), value.data())) {
            return std::nullopt;
        }
        return value;
    }
    /// Turns a post effect on or off.
    bool enable_post_effect(std::string_view effect, bool enabled) {
        return has_render_extras() && api().post_effect_enable(context().host, effect.data(), effect.size(), enabled);
    }

    // ----- ABI 1.43: destruction and soft bodies ---------------------------------------------
    //
    // A destructible stands as one body until blows break the connections between the pieces
    // its fracture asset made; the pieces still joined then fall away, thrown from the blow,
    // while an anchored wall keeps its bottom. Name one by any of its entities. A networked
    // client's blows break nothing: the server decides. A soft body squashes and springs back.
    // On an older host nothing breaks and nothing is soft: as the Rust SDK.

    /// Whether the host has the ABI 1.43 calls.
    [[nodiscard]] bool has_destruction() const { return api().abi_minor >= ACKEE_DESTRUCTION_MINOR; }
    /// Damages every destructible within `radius` metres of `point` by up to `amount`, less with
    /// distance: an explosion. Returns how many connections broke.
    std::uint32_t destruction_damage_at(Vec3 point, float radius, float amount) {
        return has_destruction() ? api().destruction_damage_at(context().host, AckeeVec3{point.x, point.y, point.z},
                                                                radius, amount)
                                 : 0;
    }
    /// The same, for one destructible.
    std::uint32_t destructible_damage(Entity e, Vec3 point, float radius, float amount) {
        return has_destruction() ? api().destructible_damage(context().host, e.raw(),
                                                              AckeeVec3{point.x, point.y, point.z}, radius, amount)
                                 : 0;
    }
    /// Breaks every connection still holding.
    std::uint32_t destructible_shatter(Entity e) {
        return has_destruction() ? api().destructible_shatter(context().host, e.raw()) : 0;
    }
    /// How broken a destructible is.
    [[nodiscard]] std::optional<DestructibleState> destructible_state(Entity e) const {
        if (!has_destruction()) {
            return std::nullopt;
        }
        AckeeDestructibleState out{};
        if (!api().destructible_state(context().host, e.raw(), &out)) {
            return std::nullopt;
        }
        return DestructibleState{out.pieces, out.pieces_off, out.connections, out.broken};
    }
    /// The hash of a destructible's pieces and connections, to the bit; 0 for an entity that is
    /// not one.
    [[nodiscard]] std::uint64_t destructible_hash(Entity e) const {
        return has_destruction() ? api().destructible_hash(context().host, e.raw()) : 0;
    }
    /// Pushes a soft body: the particles within `radius` of `point` share `impulse`.
    bool soft_body_impulse(Entity e, Vec3 point, float radius, Vec3 impulse) {
        return has_destruction() && api().soft_body_impulse(context().host, e.raw(),
                                                           AckeeVec3{point.x, point.y, point.z}, radius,
                                                           AckeeVec3{impulse.x, impulse.y, impulse.z});
    }
    /// A soft body's volume now over its volume at rest.
    [[nodiscard]] std::optional<float> soft_body_volume(Entity e) const {
        if (!has_destruction()) {
            return std::nullopt;
        }
        const float ratio = api().soft_body_volume(context().host, e.raw());
        if (ratio < 0.0f) {
            return std::nullopt;
        }
        return ratio;
    }
    /// How much a soft body's edges and volume give (0 is rigid).
    bool soft_body_set_compliance(Entity e, float edge, float volume) {
        return has_destruction() && api().soft_body_set_compliance(context().host, e.raw(), edge, volume);
    }

    // ----- ABI 1.42: staying connected ------------------------------------------------------
    //
    // Voice chat in networked play: this machine's microphone sent while the player talks, while
    // push-to-talk is held, or never, forwarded by the server and played from where the speaker
    // stands when a range is set. Muting a player stops the server sending them here. And what
    // happened to the connections this frame: clients dropping and rejoining their seats, a
    // listen server's host leaving and another machine taking over. Players are named by client
    // id, the listen server's own player by 0. On an older host nobody talks and nothing happens
    // to connections: as the Rust SDK.

    /// Whether the host has the ABI 1.42 calls.
    [[nodiscard]] bool has_staying_connected() const {
        return api().abi_minor >= ACKEE_STAYING_CONNECTED_MINOR;
    }
    /// When this machine's microphone sends.
    void voice_set_mode(TalkMode mode) {
        if (has_staying_connected()) {
            api().voice_set_mode(context().host, static_cast<std::uint32_t>(mode));
        }
    }
    /// Holds or lets go of push-to-talk.
    void voice_set_push_to_talk(bool held) {
        if (has_staying_connected()) {
            api().voice_set_push_to_talk(context().host, held);
        }
    }
    /// Mutes this machine's microphone: nothing is sent.
    void voice_set_muted(bool muted) {
        if (has_staying_connected()) {
            api().voice_set_muted(context().host, muted);
        }
    }
    /// Mutes or unmutes another player here: the server stops sending their voice.
    void voice_mute_player(std::uint32_t client, bool muted) {
        if (has_staying_connected()) {
            api().voice_mute_player(context().host, client, muted);
        }
    }
    /// Another player's volume here, 0 to 2.
    void voice_set_volume(std::uint32_t client, float volume) {
        if (has_staying_connected()) {
            api().voice_set_volume(context().host, client, volume);
        }
    }
    /// Proximity voice: players heard only within `metres` of their character; none, everyone
    /// everywhere at full volume.
    void voice_set_range(std::optional<float> metres) {
        if (has_staying_connected()) {
            api().voice_set_range(context().host, metres.value_or(0.0F));
        }
    }
    /// Whether a player was heard in the last quarter of a second.
    [[nodiscard]] bool voice_talking(std::uint32_t client) const {
        return has_staying_connected() && api().voice_talking(context().host, client);
    }
    /// Whether this machine's microphone is sending.
    [[nodiscard]] bool voice_sending() const {
        return has_staying_connected() && api().voice_sending(context().host);
    }
    /// What happened to the connections this frame.
    [[nodiscard]] std::vector<ConnectionEvent> connection_events() const {
        std::vector<ConnectionEvent> events;
        if (!has_staying_connected()) {
            return events;
        }
        std::array<AckeeConnectionEvent, 16> raw{};
        const std::uint32_t count =
            api().net_connection_events(context().host, raw.data(), static_cast<std::uint32_t>(raw.size()));
        for (std::uint32_t i = 0; i < count && i < raw.size(); ++i) {
            if (raw[i].kind >= ACKEE_CONNECTION_AWAY && raw[i].kind <= ACKEE_CONNECTION_BECAME_HOST) {
                events.push_back(ConnectionEvent{static_cast<ConnectionEvent::Kind>(raw[i].kind), raw[i].client,
                                                 raw[i].new_client});
            }
        }
        return events;
    }
    /// On a client: whether it lost the server and is trying to get back.
    [[nodiscard]] bool net_reconnecting() const {
        return has_staying_connected() && api().net_reconnecting(context().host);
    }

    // ----- ABI 1.41: local players and the pads' extras ------------------------------------
    //
    // Up to four people at one machine, each on their own device, each reading their own actions
    // through their own copy of the input map and bindings; and a pad's motion sensors, adaptive
    // triggers and haptics where it has them. Players are numbered from 0. On an older host
    // nobody joins and pads have no extras: as the Rust SDK.

    /// Whether the host has the ABI 1.41 calls.
    [[nodiscard]] bool has_local_players() const { return api().abi_minor >= ACKEE_LOCAL_PLAYERS_MINOR; }
    /// Lets devices nobody has join by pressing South or Start on a pad, or Enter, or stops them.
    void set_players_joining(bool on) {
        if (has_local_players()) {
            api().players_set_joining(context().host, on);
        }
    }
    /// How many local players have joined.
    [[nodiscard]] std::uint32_t player_count() const {
        return has_local_players() ? api().player_count(context().host) : 0;
    }
    /// A local player's device.
    [[nodiscard]] std::optional<PlayerInfo> player_info(std::uint32_t player) const {
        if (!has_local_players()) {
            return std::nullopt;
        }
        AckeePlayerInfo out{};
        if (!api().player_info(context().host, player, &out)) {
            return std::nullopt;
        }
        PlayerInfo info;
        if (out.pad != 0) {
            info.pad = Pad::slot(out.pad - 1);
        }
        if (out.family >= ACKEE_PAD_FAMILY_GENERIC && out.family <= ACKEE_PAD_FAMILY_STEAM) {
            info.family = static_cast<PadFamily>(out.family);
        }
        info.lost = out.lost;
        return info;
    }
    /// Removes a player; those after them move down one.
    bool remove_player(std::uint32_t player) {
        return has_local_players() && api().player_remove(context().host, player);
    }
    /// What happened to the players this frame.
    [[nodiscard]] std::vector<PlayerEvent> player_events() const {
        std::vector<PlayerEvent> events;
        if (!has_local_players()) {
            return events;
        }
        std::array<AckeePlayerEvent, 16> raw{};
        const std::uint32_t count =
            api().player_events(context().host, raw.data(), static_cast<std::uint32_t>(raw.size()));
        for (std::uint32_t i = 0; i < count && i < raw.size(); ++i) {
            if (raw[i].kind >= ACKEE_PLAYER_JOINED && raw[i].kind <= ACKEE_PLAYER_LEFT) {
                events.push_back(PlayerEvent{static_cast<PlayerEvent::Kind>(raw[i].kind), raw[i].player});
            }
        }
        return events;
    }
    /// Is the action held on the player's device?
    [[nodiscard]] bool player_action_down(std::uint32_t player, std::string_view action) const {
        return has_local_players() && api().player_action_down(context().host, player, action.data(), action.size());
    }
    /// Was it pressed on the player's device this frame?
    [[nodiscard]] bool player_action_pressed(std::uint32_t player, std::string_view action) const {
        return has_local_players() &&
               api().player_action_pressed(context().host, player, action.data(), action.size());
    }
    /// An axis on the player's device, -1 to 1.
    [[nodiscard]] float player_axis(std::uint32_t player, std::string_view axis) const {
        return has_local_players() ? api().player_axis(context().host, player, axis.data(), axis.size()) : 0.0f;
    }
    /// A context's two-axis input on the player's device.
    [[nodiscard]] Vec2 player_vector(std::uint32_t player, std::string_view name) const {
        AckeeVec2 out{};
        if (has_local_players()) {
            api().player_vector(context().host, player, name.data(), name.size(), &out);
        }
        return Vec2{out.x, out.y};
    }
    /// Pushes one of the player's own input contexts.
    bool player_push_context(std::uint32_t player, std::string_view name) {
        return has_local_players() && api().player_context_push(context().host, player, name.data(), name.size());
    }
    /// Pops one of the player's own input contexts.
    bool player_pop_context(std::uint32_t player, std::string_view name) {
        return has_local_players() && api().player_context_pop(context().host, player, name.data(), name.size());
    }
    /// Rebinds one of the player's actions (`context_name` empty for the map's own) to what their
    /// device pressed this frame, kept in their own bindings file.
    bool player_rebind(std::uint32_t player, std::string_view context_name, std::string_view action) {
        return has_local_players() && api().player_rebind(context().host, player, context_name.data(),
                                                          context_name.size(), action.data(), action.size());
    }
    /// Rumbles the player's pad. False for a keyboard player or a lost pad.
    bool player_rumble(std::uint32_t player, float strong, float weak, float seconds) {
        return has_local_players() && api().player_rumble(context().host, player, strong, weak, seconds);
    }
    /// What a pad has beyond buttons, sticks and rumble.
    [[nodiscard]] PadCapabilities pad_capabilities(Pad pad = Pad::player()) const {
        if (!has_local_players()) {
            return {};
        }
        const std::uint32_t bits = api().pad_capabilities(context().host, pad.raw());
        return PadCapabilities{(bits & ACKEE_PAD_CAP_MOTION) != 0, (bits & ACKEE_PAD_CAP_ADAPTIVE_TRIGGERS) != 0,
                               (bits & ACKEE_PAD_CAP_HD_HAPTICS) != 0};
    }
    /// A pad's motion sensors this frame.
    [[nodiscard]] std::optional<PadMotion> pad_motion(Pad pad = Pad::player()) const {
        if (!has_local_players()) {
            return std::nullopt;
        }
        AckeePadMotion out{};
        if (!api().pad_motion(context().host, pad.raw(), &out)) {
            return std::nullopt;
        }
        return PadMotion{Vec3{out.gyro.x, out.gyro.y, out.gyro.z}, Vec3{out.accel.x, out.accel.y, out.accel.z}};
    }
    /// Sets how a pad's left or right trigger pushes back. False, and nothing changed, for a pad
    /// without adaptive triggers.
    bool set_trigger_effect(Pad pad, bool right, const TriggerEffect& effect) {
        const AckeeTriggerEffect raw{static_cast<std::uint32_t>(effect.kind), effect.start, effect.end,
                                     effect.strength, effect.frequency};
        return has_local_players() && api().pad_trigger_effect(context().host, pad.raw(), right, &raw);
    }
    /// A short haptic pulse. False, and nothing done, for a pad without HD haptics.
    bool haptic_pulse(Pad pad, bool right, float strength, float seconds) {
        return has_local_players() && api().pad_haptic(context().host, pad.raw(), right, strength, seconds);
    }
    /// Whether the game runs on a Steam Deck.
    [[nodiscard]] bool on_steam_deck() const { return has_local_players() && api().steam_deck(context().host); }
    /// Whether the host says which pads Steam Input reads (ABI 1.53).
    [[nodiscard]] bool has_pad_steam_input() const { return api().abi_minor >= ACKEE_STEAM_INPUT_MINOR; }
    /// Whether Steam Input reads the pad: its buttons and sticks reach the game only as the input
    /// map's actions, as the player bound them in Steam, so a game shows Steam's glyphs for it and
    /// leaves its bindings to Steam. Known from the frame the pad connects; the player's pad
    /// without one named. False for a pad the engine reads itself, for no such pad, without Steam
    /// Input and on a host older than 1.53: as the Rust SDK.
    [[nodiscard]] bool pad_steam_input(Pad pad = Pad::player()) const {
        return has_pad_steam_input() && api().pad_steam_input(context().host, pad.raw());
    }

    // ----- ABI 1.40: UI and accessibility ---------------------------------------------------
    //
    // Rounded rectangles, borders, gradients, nine-slices, turned quads and rich text; strings
    // in the run's locale; captions; and canvases in the world. On an older host the rounded
    // rectangle and gradients draw as plain rectangles (a gradient in its first colour), rich
    // text as plain text, the other draws nothing, a key answers with itself, the locale is
    // `en`, no caption shows and there are no world canvases: as the Rust SDK.

    /// Whether the host has the ABI 1.40 calls.
    [[nodiscard]] bool has_ui_v2() const { return api().abi_minor >= ACKEE_UI_MINOR; }
    /// A rectangle with corners rounded to `radius` UI units.
    void ui_rounded_rect(Rect rect, float radius, Color color) {
        if (!has_ui_v2()) {
            return ui_rect(rect, color);
        }
        const AckeeRect r = rect.to_abi();
        const AckeeColor c = color.to_abi();
        api().ui_rounded_rect(context().host, &r, radius, &c);
    }
    /// A rectangle's outline `width` thick, inside its edge, corners rounded to `radius`.
    void ui_border(Rect rect, float width, float radius, Color color) {
        if (has_ui_v2()) {
            const AckeeRect r = rect.to_abi();
            const AckeeColor c = color.to_abi();
            api().ui_border(context().host, &r, width, radius, &c);
        }
    }
    /// A rectangle filled from `from` to `to` along `angle` radians (0 left to right).
    void ui_linear_gradient(Rect rect, float angle, Color from, Color to) {
        if (!has_ui_v2()) {
            return ui_rect(rect, from);
        }
        const AckeeRect r = rect.to_abi();
        const AckeeColor a = from.to_abi();
        const AckeeColor b = to.to_abi();
        api().ui_linear_gradient(context().host, &r, angle, &a, &b);
    }
    /// The ellipse in a rectangle, `inner` at its centre and `outer` at its edge.
    void ui_radial_gradient(Rect rect, Color inner, Color outer) {
        if (!has_ui_v2()) {
            return ui_rect(rect, inner);
        }
        const AckeeRect r = rect.to_abi();
        const AckeeColor a = inner.to_abi();
        const AckeeColor b = outer.to_abi();
        api().ui_radial_gradient(context().host, &r, &a, &b);
    }
    /// An image as a nine-slice: `slice` its borders as fractions of the image (left, top,
    /// right, bottom in x, y, width, height), drawn `borders` UI units wide.
    void ui_nine_slice(Rect rect, std::string_view path, Rect slice, Rect borders, Color color = Color::white()) {
        if (has_ui_v2()) {
            const AckeeRect r = rect.to_abi();
            const AckeeRect s = slice.to_abi();
            const AckeeRect b = borders.to_abi();
            const AckeeColor c = color.to_abi();
            api().ui_nine_slice(context().host, &r, path.data(), path.size(), &s, &b, &c);
        }
    }
    /// A quad `size` big about `center`, turned `rotation` radians clockwise: solid with an
    /// empty `path`, else showing the `uv` rectangle (0 to 1) of the image.
    void ui_quad(Vec2 center, Vec2 size, float rotation, Color color, std::string_view path = {},
                 Rect uv = Rect{0.0F, 0.0F, 1.0F, 1.0F}) {
        if (has_ui_v2()) {
            const AckeeVec2 at{center.x, center.y};
            const AckeeVec2 extent{size.x, size.y};
            const AckeeColor c = color.to_abi();
            const AckeeRect u = uv.to_abi();
            api().ui_quad(context().host, &at, &extent, rotation, &c, path.data(), path.size(), &u);
        }
    }
    /// Text with inline spans: `[color=#rrggbb]`, `[b]` (in `bold`), `[size=N]`, `[img=path]`
    /// and `[icon=Action]`; `[[` is a bracket.
    void ui_rich_text(Vec2 position, float size, std::string_view text, Color color = Color::white(),
                      Align align = Align::Left, Font font = Font{}, Font bold = Font{}) {
        if (!has_ui_v2()) {
            return ui_text(position, size, text, color, align);
        }
        const AckeeVec2 at{position.x, position.y};
        const AckeeColor c = color.to_abi();
        api().ui_rich_text(context().host, &at, size, &c, static_cast<std::uint32_t>(align), font.id, bold.id,
                           text.data(), text.size());
    }
    /// The string `key` in the run's locale, `{name}` filled from `args`; a plural entry picks
    /// its form from the argument named `count`. A key no table has answers with itself.
    [[nodiscard]] std::string text(std::string_view key,
                                   std::initializer_list<std::pair<std::string_view, std::string_view>> args = {}) const {
        if (!has_ui_v2()) {
            return std::string(key);
        }
        std::vector<AckeeStr> pairs;
        pairs.reserve(args.size() * 2);
        for (const auto& [name, value] : args) {
            pairs.push_back(AckeeStr{name.data(), name.size()});
            pairs.push_back(AckeeStr{value.data(), value.size()});
        }
        std::string out(64, '\0');
        std::size_t length = api().text_get(context().host, key.data(), key.size(), pairs.data(), args.size(),
                                            out.data(), out.size());
        if (length > out.size()) {
            out.resize(length);
            length = std::min(length, api().text_get(context().host, key.data(), key.size(), pairs.data(),
                                                     args.size(), out.data(), out.size()));
        }
        out.resize(length);
        return out;
    }
    /// The string `key` for `count` of something: `text` with `count` its argument.
    [[nodiscard]] std::string text_count(std::string_view key, std::int64_t count) const {
        const std::string number = std::to_string(count);
        return text(key, {{"count", number}});
    }
    /// The run's locale, as `pt-BR`.
    [[nodiscard]] std::string locale() const {
        if (!has_ui_v2()) {
            return "en";
        }
        std::string out(16, '\0');
        std::size_t length = api().locale_get(context().host, out.data(), out.size());
        if (length > out.size()) {
            out.resize(length);
            length = std::min(length, api().locale_get(context().host, out.data(), out.size()));
        }
        out.resize(length);
        return out;
    }
    /// Shows a caption for `seconds`: `text` a string key or the line, `speaker` before it. False
    /// for an empty line or a time that isn't positive. A player with captions off sees none.
    bool show_caption(std::string_view speaker, std::string_view text, float seconds) {
        return has_ui_v2() &&
               api().caption_show(context().host, speaker.data(), speaker.size(), text.data(), text.size(), seconds);
    }
    /// Sends the `ui_*` draws that follow to the entity's world canvas, or back to the screen
    /// with a null entity. False when the entity has no world canvas.
    bool ui_world_target(Entity canvas) { return has_ui_v2() && api().ui_world_target(context().host, canvas.raw()); }
    /// Back to drawing on the screen.
    void ui_screen_target() {
        if (has_ui_v2()) {
            api().ui_world_target(context().host, AckeeEntity{});
        }
    }
    /// Draws on the entity's world canvas inside `draw`, then on the screen again. False, and
    /// nothing drawn, when the entity has no world canvas.
    template <typename F>
    bool ui_on_world(Entity canvas, F&& draw) {
        if (!ui_world_target(canvas)) {
            return false;
        }
        std::forward<F>(draw)();
        ui_screen_target();
        return true;
    }
    /// Where the mouse's ray from the active camera meets the entity's world canvas, in its UI
    /// units.
    [[nodiscard]] std::optional<Vec2> ui_world_hit(Entity canvas) const {
        if (!has_ui_v2()) {
            return std::nullopt;
        }
        AckeeVec2 out{};
        if (!api().ui_world_hit(context().host, canvas.raw(), &out)) {
            return std::nullopt;
        }
        return Vec2{out.x, out.y};
    }

    // ----- ABI 1.39: 2D ------------------------------------------------------------------------
    //
    // Bodies in the plane, rays and characters through the scene's 2D physics, tiles of a
    // tilemap, 2D skeletons and 2D lights. x right, y up; a tilemap's rows grow downward.

    /// Whether the host has the ABI 1.39 calls.
    [[nodiscard]] bool has_2d() const { return api().abi_minor >= ACKEE_TWO_D_MINOR; }
    /// A 2D body's velocity, or nothing when the entity has no 2D body.
    [[nodiscard]] std::optional<Velocity2d> body2d_velocity(Entity entity) const {
        if (!has_2d()) {
            return std::nullopt;
        }
        AckeeVec3 out{};
        if (!api().body2d_velocity(context().host, entity.raw(), &out)) {
            return std::nullopt;
        }
        return Velocity2d{{out.x, out.y}, out.z};
    }
    /// Sets a 2D body's velocity.
    bool set_body2d_velocity(Entity entity, Vec2 linear, float angular) {
        const AckeeVec3 velocity{linear.x, linear.y, angular};
        return has_2d() && api().body2d_set_velocity(context().host, entity.raw(), &velocity);
    }
    /// Pushes a 2D body by an impulse through its centre.
    bool body2d_impulse(Entity entity, Vec2 impulse) {
        return has_2d() && api().body2d_impulse(context().host, entity.raw(), impulse.x, impulse.y);
    }
    /// The first 2D collider a ray in the plane hits, skipping `exclude`'s body. A tilemap's
    /// outline answers with the tilemap's entity.
    [[nodiscard]] std::optional<RayHit> raycast_2d(Vec2 origin, Vec2 direction, float max_distance,
                                                   std::optional<Entity> exclude = std::nullopt) const {
        if (!has_2d()) {
            return std::nullopt;
        }
        AckeeRayHit out{};
        const AckeeEntity excluded = exclude ? exclude->raw() : AckeeEntity{};
        if (!api().raycast_2d(context().host, origin.x, origin.y, direction.x, direction.y, max_distance, excluded,
                              &out)) {
            return std::nullopt;
        }
        return RayHit{Entity{out.entity}, out.distance, {out.point.x, out.point.y, 0.0f},
                      {out.normal.x, out.normal.y, 0.0f}};
    }
    /// Moves a 2D character by this much against the world, sliding along what it meets.
    Move2d move_character_2d(Entity entity, Vec2 translation) {
        if (!has_2d()) {
            return {};
        }
        const std::uint32_t answer = api().character2d_move(context().host, entity.raw(), translation.x, translation.y);
        return Move2d{(answer & ACKEE_MOVE2D_MOVED) != 0, (answer & ACKEE_MOVE2D_GROUNDED) != 0};
    }
    /// The tile at a cell of a layer of the entity's tilemap; nothing when it is empty.
    [[nodiscard]] std::optional<std::uint32_t> tile(Entity entity, std::string_view layer, std::int32_t x,
                                                    std::int32_t y) const {
        if (!has_2d()) {
            return std::nullopt;
        }
        const std::uint32_t tile = api().tile_get(context().host, entity.raw(), layer.data(), layer.size(), x, y);
        if (tile == ACKEE_NO_TILE) {
            return std::nullopt;
        }
        return tile;
    }
    /// Sets a cell; nothing empties it and lets its terrain neighbours retile.
    bool set_tile(Entity entity, std::string_view layer, std::int32_t x, std::int32_t y,
                  std::optional<std::uint32_t> tile) {
        return has_2d() && api().tile_set(context().host, entity.raw(), layer.data(), layer.size(), x, y,
                                          tile ? *tile : ACKEE_NO_TILE);
    }
    /// Paints a cell with a terrain of the map's tile set, retiling it and its neighbours.
    bool paint_terrain(Entity entity, std::string_view layer, std::string_view terrain, std::int32_t x,
                       std::int32_t y) {
        return has_2d() && api().tile_paint_terrain(context().host, entity.raw(), layer.data(), layer.size(),
                                                    terrain.data(), terrain.size(), x, y);
    }
    /// Plays a clip of the entity's 2D skeleton from its start.
    bool play_skeleton_2d(Entity entity, std::string_view clip) {
        return has_2d() && api().skeleton2d_play(context().host, entity.raw(), clip.data(), clip.size());
    }
    /// Sets a 2D light's colour (linear RGB), intensity and radius.
    bool set_light_2d(Entity entity, Vec3 color, float intensity, float radius) {
        const AckeeVec3 c{color.x, color.y, color.z};
        return has_2d() && api().light2d_set(context().host, entity.raw(), &c, intensity, radius);
    }

    // ----- ABI 1.38: a floating origin ---------------------------------------------------------

    /// Whether the host has the ABI 1.38 calls.
    [[nodiscard]] bool has_world_origin() const { return api().abi_minor >= ACKEE_WORLD_ORIGIN_MINOR; }
    /// Where the world's origin is. An older host, or a world that never moved, is at zero.
    [[nodiscard]] WorldOrigin world_origin() const {
        WorldOrigin origin;
        if (!has_world_origin()) {
            return origin;
        }
        AckeeWorldOrigin out{};
        origin.floating = api().world_origin_get(context().host, &out);
        origin.x = out.x;
        origin.y = out.y;
        origin.z = out.z;
        origin.epoch = out.epoch;
        return origin;
    }
    /// Moves the world at the end of the frame so its origin is here (absolute metres, rounded
    /// to whole 4 m): before a teleport across a large world. False in networked play.
    bool rebase_world_origin(double x, double y, double z) {
        return has_world_origin() && api().world_origin_rebase(context().host, x, y, z);
    }

    // ----- ABI 1.37: gameplay frameworks ------------------------------------------------------
    //
    // Gameplay tags, attributes and the effects that change them, data tables, smart objects
    // and input contexts. The rules live in the engine, so every language reads the same
    // numbers.

    /// Whether the host has the ABI 1.37 calls.
    [[nodiscard]] bool has_gameplay_frameworks() const { return api().abi_minor >= ACKEE_GAMEPLAY_MINOR; }
    /// Gives an entity a gameplay tag (`Status.Burning`). Whether it was new.
    bool add_tag(Entity e, std::string_view tag) {
        return has_gameplay_frameworks() && api().tag_add(context().host, e.raw(), tag.data(), tag.size());
    }
    /// Takes a tag of the entity's own away. Whether it had it.
    bool remove_tag(Entity e, std::string_view tag) {
        return has_gameplay_frameworks() && api().tag_remove(context().host, e.raw(), tag.data(), tag.size());
    }
    /// Whether the entity carries `tag` or one under it (`Status` matches `Status.Burning`),
    /// its own or one its effects grant.
    [[nodiscard]] bool has_tag(Entity e, std::string_view tag) const {
        return has_gameplay_frameworks() && api().tag_has(context().host, e.raw(), tag.data(), tag.size());
    }
    /// An attribute's value now, with every modifier on it. Empty if the entity has no such
    /// attribute.
    [[nodiscard]] std::optional<float> attribute(Entity e, std::string_view name) const {
        float out = 0.0f;
        if (has_gameplay_frameworks() && api().attribute_get(context().host, e.raw(), name.data(), name.size(), &out)) {
            return out;
        }
        return std::nullopt;
    }
    /// An attribute's base, before modifiers.
    [[nodiscard]] std::optional<float> attribute_base(Entity e, std::string_view name) const {
        float out = 0.0f;
        if (has_gameplay_frameworks() && api().attribute_base(context().host, e.raw(), name.data(), name.size(), &out)) {
            return out;
        }
        return std::nullopt;
    }
    /// Sets an attribute's base, within its bounds.
    bool set_attribute_base(Entity e, std::string_view name, float value) {
        return has_gameplay_frameworks() &&
               api().attribute_set_base(context().host, e.raw(), name.data(), name.size(), value);
    }
    /// Applies the `*.effect.ron` at `path`; its id. `predicted` marks a client's guess that
    /// settle_effect keeps or rolls back.
    std::optional<std::uint64_t> apply_effect(Entity e, std::string_view path, bool predicted = false) {
        if (!has_gameplay_frameworks()) {
            return std::nullopt;
        }
        const std::uint64_t id = api().effect_apply(context().host, e.raw(), path.data(), path.size(), predicted);
        if (id == 0) {
            return std::nullopt;
        }
        return id;
    }
    /// Takes an effect away, and its modifiers.
    bool remove_effect(Entity e, std::uint64_t id) {
        return has_gameplay_frameworks() && api().effect_remove(context().host, e.raw(), id);
    }
    /// The server's word on a predicted effect: kept, or rolled back with what it did undone.
    bool settle_effect(Entity e, std::uint64_t id, bool accepted) {
        return has_gameplay_frameworks() && api().effect_settle(context().host, e.raw(), id, accepted);
    }
    /// One cell of the `*.table.ron` at `path`, by row key and column.
    [[nodiscard]] std::optional<TableCell> table_cell(std::string_view path, std::string_view key,
                                                      std::string_view column) const {
        if (!has_gameplay_frameworks()) {
            return std::nullopt;
        }
        const AckeeTableRef ref{path.data(), path.size(), key.data(), key.size(), column.data(), column.size()};
        AckeeTableCell out{};
        if (!api().table_get(context().host, &ref, &out)) {
            return std::nullopt;
        }
        TableCell cell;
        cell.kind = static_cast<CellKind>(out.kind);
        cell.whole = out.int_value;
        cell.number = out.float_value;
        if (cell.kind == CellKind::Text) {
            const std::uint32_t length = api().table_text(context().host, &ref, nullptr, 0);
            cell.text.resize(length);
            api().table_text(context().host, &ref, cell.text.data(), length);
        }
        return cell;
    }
    /// The table's row keys, in order.
    [[nodiscard]] std::vector<std::string> table_rows(std::string_view path) const {
        std::vector<std::string> keys;
        if (!has_gameplay_frameworks()) {
            return keys;
        }
        const std::uint32_t count = api().table_rows(context().host, path.data(), path.size());
        for (std::uint32_t i = 0; i < count; ++i) {
            const std::uint32_t length = api().table_row_key(context().host, path.data(), path.size(), i, nullptr, 0);
            std::string key(length, '\0');
            api().table_row_key(context().host, path.data(), path.size(), i, key.data(), length);
            keys.push_back(std::move(key));
        }
        return keys;
    }
    /// The free smart-object slots within `radius` of `near` whose tags match `query` (tags
    /// separated by commas; `?` before one of several, `!` before one that must be absent),
    /// nearest first.
    [[nodiscard]] std::vector<SmartSlot> find_smart_slots(std::string_view query, Vec3 near, float radius) const {
        std::vector<SmartSlot> result;
        if (!has_gameplay_frameworks()) {
            return result;
        }
        const AckeeVec3 at{near.x, near.y, near.z};
        const std::uint32_t count =
            api().smart_object_find(context().host, query.data(), query.size(), at, radius, nullptr, 0);
        std::vector<AckeeSmartSlot> raw(count);
        const std::uint32_t written =
            api().smart_object_find(context().host, query.data(), query.size(), at, radius, raw.data(), count);
        raw.resize(written < count ? written : count);
        for (const AckeeSmartSlot& s : raw) {
            result.push_back(SmartSlot{Entity{s.object}, s.slot, Vec3{s.position.x, s.position.y, s.position.z},
                                       s.yaw, s.distance});
        }
        return result;
    }
    /// Claims a slot for `user`. False if someone else has it.
    bool claim_slot(Entity object, std::uint32_t slot, Entity user) {
        return has_gameplay_frameworks() && api().smart_object_claim(context().host, object.raw(), slot, user.raw());
    }
    /// Lets a slot go, if `user` has it.
    bool release_slot(Entity object, std::uint32_t slot, Entity user) {
        return has_gameplay_frameworks() &&
               api().smart_object_release(context().host, object.raw(), slot, user.raw());
    }
    /// Makes an input context active (again, at the top of its priority).
    bool push_input_context(std::string_view name) {
        return has_gameplay_frameworks() && api().input_context_push(context().host, name.data(), name.size());
    }
    /// Makes an input context inactive.
    bool pop_input_context(std::string_view name) {
        return has_gameplay_frameworks() && api().input_context_pop(context().host, name.data(), name.size());
    }
    /// A context's two-axis input after its modifiers; zero when no active context has it.
    [[nodiscard]] Vec2 input_vector(std::string_view name) const {
        if (!has_gameplay_frameworks()) {
            return Vec2{};
        }
        const AckeeVec2 v = api().input_vector(context().host, name.data(), name.size());
        return Vec2{v.x, v.y};
    }
    /// Rebinds an action (`context` "" for the input map's own) to whatever was pressed this
    /// frame: the player's binding from then on, saved for their next run.
    bool rebind_action(std::string_view context_name, std::string_view action) {
        return has_gameplay_frameworks() && api().input_rebind(context().host, context_name.data(), context_name.size(),
                                                               action.data(), action.size());
    }
    /// Puts an action back to the input map's bindings.
    bool reset_binding(std::string_view context_name, std::string_view action) {
        return has_gameplay_frameworks() && api().input_rebind_reset(context().host, context_name.data(),
                                                                     context_name.size(), action.data(), action.size());
    }

    // ----- ABI 1.35: water ------------------------------------------------------------------
    //
    // The surface gameplay floats and swims on, computed on the CPU from position, time and
    // seed: the same on every machine.

    /// Whether the host has the ABI 1.35 calls.
    [[nodiscard]] bool has_water() const { return api().abi_minor >= ACKEE_WATER_MINOR; }
    /// The water's surface height over a point (its y is ignored), waves included.
    [[nodiscard]] std::optional<float> water_height_at(Vec3 at) const {
        float out = 0.0f;
        if (has_water() && api().water_height_at(context().host, at.x, at.z, &out)) {
            return out;
        }
        return std::nullopt;
    }
    /// How deep the water is over a point: its surface above the ground under it.
    [[nodiscard]] std::optional<float> water_depth_at(Vec3 at) const {
        float out = 0.0f;
        if (has_water() && api().water_depth_at(context().host, at.x, at.z, &out)) {
            return out;
        }
        return std::nullopt;
    }
    /// The water's velocity at its surface over a point: a river's flow and the waves' orbit.
    [[nodiscard]] std::optional<Vec3> water_flow_at(Vec3 at) const {
        AckeeVec3 out{};
        if (has_water() && api().water_flow_at(context().host, at.x, at.z, &out)) {
            return Vec3{out.x, out.y, out.z};
        }
        return std::nullopt;
    }
    /// Changes a floating body's water density (kg/m3) and drags. Whether it floats.
    bool set_buoyancy(Entity e, float density, float linear_drag, float angular_drag) {
        return has_water() && api().buoyancy_set(context().host, e.raw(), density, linear_drag, angular_drag);
    }
    /// Whether an entity is in the water: swimming, floating, or under the surface.
    [[nodiscard]] bool in_water(Entity e) const { return has_water() && api().in_water(context().host, e.raw()); }

    // ----- ABI 1.34: procedural terrain -----------------------------------------------------
    //
    // The biome under a point, and the points a terrain's runtime scatter layers place: the
    // same for a seed every run, wherever the player stands.

    /// Whether the host has the ABI 1.34 calls.
    [[nodiscard]] bool has_terrain_gen() const { return api().abi_minor >= ACKEE_TERRAIN_GEN_MINOR; }
    /// The biome under a world point (its y is ignored); none where no terrain with a biome map
    /// is under it.
    [[nodiscard]] std::optional<Biome> terrain_biome_at(Vec3 at) const {
        if (!has_terrain_gen()) {
            return std::nullopt;
        }
        std::string name(64, '\0');
        std::size_t length = 0;
        const std::int32_t index = api().terrain_biome_at(context().host, at.x, at.z, name.data(), name.size(), &length);
        if (index < 0) {
            return std::nullopt;
        }
        if (length > name.size()) {
            name.resize(length);
            api().terrain_biome_at(context().host, at.x, at.z, name.data(), name.size(), &length);
        }
        name.resize(length);
        return Biome{static_cast<std::uint32_t>(index), std::move(name)};
    }
    /// The points the runtime scatter layer `layer` places within `radius` metres of `at`
    /// (across the ground), nearest first.
    [[nodiscard]] std::vector<ScatterPoint> terrain_scatter_near(std::string_view layer, Vec3 at, float radius) const {
        std::vector<ScatterPoint> points;
        if (!has_terrain_gen()) {
            return points;
        }
        const AckeeVec3 center{at.x, at.y, at.z};
        const std::uint32_t count =
            api().terrain_scatter_near(context().host, layer.data(), layer.size(), center, radius, nullptr, 0);
        std::vector<AckeeScatterPoint> raw(count);
        const std::uint32_t written = api().terrain_scatter_near(context().host, layer.data(), layer.size(), center,
                                                                 radius, raw.data(), count);
        raw.resize(std::min(count, written));
        points.reserve(raw.size());
        for (const AckeeScatterPoint& p : raw) {
            points.push_back(ScatterPoint{Vec3{p.position.x, p.position.y, p.position.z}, p.yaw, p.scale});
        }
        return points;
    }

    // ----- ABI 1.33: the sky ----------------------------------------------------------------
    //
    // A sky is an image or a `*.sky.ron` under the asset directory; each call takes effect at
    // the end of the frame. An empty name is no sky.

    /// Whether the host has the ABI 1.33 calls.
    [[nodiscard]] bool has_sky() const { return api().abi_minor >= ACKEE_SKY_MINOR; }
    /// Swaps the sky at once. Whether the request was taken.
    bool sky_set(std::string_view sky) {
        return has_sky() && api().sky_set(context().host, sky.empty() ? nullptr : sky.data(), sky.size());
    }
    /// Crossfades to another sky over `seconds` (at once for 0).
    bool sky_blend(std::string_view sky, float seconds) {
        return has_sky() && api().sky_blend(context().host, sky.empty() ? nullptr : sky.data(), sky.size(), seconds);
    }
    /// Turns the sky and its lighting around +Y, in degrees.
    void sky_rotation(float degrees) {
        if (has_sky()) {
            api().sky_rotation(context().host, degrees);
        }
    }
    /// Scales the sky and its lighting by `ev` stops over the scene's `sky_intensity`.
    void sky_exposure(float ev) {
        if (has_sky()) {
            api().sky_exposure(context().host, ev);
        }
    }

    // ----- ABI 1.32: vehicles ---------------------------------------------------------------

    /// Whether the host has the ABI 1.32 calls.
    [[nodiscard]] bool has_vehicles() const { return api().abi_minor >= ACKEE_VEHICLE_MINOR; }
    /// Sets what `vehicle` is asked to do from the next physics step. Whether it is a vehicle.
    bool set_vehicle_input(Entity vehicle, const VehicleInput& input) {
        const AckeeVehicleInput raw{input.throttle, input.brake, input.steer, input.handbrake};
        return has_vehicles() && api().vehicle_set_input(context().host, vehicle.raw(), &raw);
    }
    /// `vehicle` as its last physics step left it.
    [[nodiscard]] std::optional<VehicleState> vehicle_state(Entity vehicle) const {
        AckeeVehicleState out{};
        if (!has_vehicles() || !api().vehicle_state(context().host, vehicle.raw(), &out)) {
            return std::nullopt;
        }
        return VehicleState{out.gear, out.rpm, out.speed, out.steer, out.wheel_count, out.wheels_on_ground};
    }
    /// One of `vehicle`'s wheels.
    [[nodiscard]] std::optional<VehicleWheel> vehicle_wheel(Entity vehicle, std::uint32_t wheel) const {
        AckeeVehicleWheel out{};
        out.rotation.w = 1.0f;
        if (!has_vehicles() || !api().vehicle_wheel(context().host, vehicle.raw(), wheel, &out)) {
            return std::nullopt;
        }
        VehicleWheel result;
        result.position = Vec3{out.position.x, out.position.y, out.position.z};
        result.rotation = Quat{out.rotation.x, out.rotation.y, out.rotation.z, out.rotation.w};
        result.suspension_length = out.suspension_length;
        result.slip = out.slip;
        result.load = out.load;
        result.contact = out.contact;
        result.sliding = out.sliding;
        return result;
    }

    // ----- ABI 1.31: blackboards, behaviour trees, perception and queries --------------------
    //
    // A key has one type: reading it as another, or a key the blackboard lacks, answers empty,
    // and such a write is refused. A tree's external tasks are gameplay's to finish.

    /// Whether the host has the ABI 1.31 calls.
    [[nodiscard]] bool has_agents() const { return api().abi_minor >= ACKEE_AGENTS_MINOR; }
    /// A bool key of `e`'s blackboard.
    [[nodiscard]] std::optional<bool> blackboard_bool(Entity e, std::string_view key) const {
        bool value = false;
        if (!has_agents() || !api().blackboard_get_bool(context().host, e.raw(), key.data(), key.size(), &value)) {
            return std::nullopt;
        }
        return value;
    }
    /// An int key.
    [[nodiscard]] std::optional<std::int32_t> blackboard_int(Entity e, std::string_view key) const {
        std::int32_t value = 0;
        if (!has_agents() || !api().blackboard_get_int(context().host, e.raw(), key.data(), key.size(), &value)) {
            return std::nullopt;
        }
        return value;
    }
    /// A float key.
    [[nodiscard]] std::optional<float> blackboard_float(Entity e, std::string_view key) const {
        float value = 0.0f;
        if (!has_agents() || !api().blackboard_get_float(context().host, e.raw(), key.data(), key.size(), &value)) {
            return std::nullopt;
        }
        return value;
    }
    /// A vector key.
    [[nodiscard]] std::optional<Vec3> blackboard_vector(Entity e, std::string_view key) const {
        AckeeVec3 value{};
        if (!has_agents() || !api().blackboard_get_vector(context().host, e.raw(), key.data(), key.size(), &value)) {
            return std::nullopt;
        }
        return Vec3{value.x, value.y, value.z};
    }
    /// An entity key; empty also when it holds no entity.
    [[nodiscard]] std::optional<Entity> blackboard_entity(Entity e, std::string_view key) const {
        AckeeEntity value{};
        if (!has_agents() || !api().blackboard_get_entity(context().host, e.raw(), key.data(), key.size(), &value) ||
            (value.index == 0 && value.generation == 0)) {
            return std::nullopt;
        }
        return Entity{value};
    }
    /// A name key.
    [[nodiscard]] std::optional<std::string> blackboard_name(Entity e, std::string_view key) const {
        std::size_t length = 0;
        if (!has_agents() ||
            !api().blackboard_get_name(context().host, e.raw(), key.data(), key.size(), nullptr, 0, &length)) {
            return std::nullopt;
        }
        std::string name(length, '\0');
        if (length > 0) {
            api().blackboard_get_name(context().host, e.raw(), key.data(), key.size(), name.data(), length, &length);
        }
        name.resize(std::min(name.size(), length));
        return name;
    }
    /// Writes a bool key.
    bool set_blackboard_bool(Entity e, std::string_view key, bool value) {
        return has_agents() && api().blackboard_set_bool(context().host, e.raw(), key.data(), key.size(), value);
    }
    /// Writes an int key.
    bool set_blackboard_int(Entity e, std::string_view key, std::int32_t value) {
        return has_agents() && api().blackboard_set_int(context().host, e.raw(), key.data(), key.size(), value);
    }
    /// Writes a float key.
    bool set_blackboard_float(Entity e, std::string_view key, float value) {
        return has_agents() && api().blackboard_set_float(context().host, e.raw(), key.data(), key.size(), value);
    }
    /// Writes a vector key.
    bool set_blackboard_vector(Entity e, std::string_view key, Vec3 value) {
        const AckeeVec3 raw{value.x, value.y, value.z};
        return has_agents() && api().blackboard_set_vector(context().host, e.raw(), key.data(), key.size(), &raw);
    }
    /// Writes an entity key; an empty one clears it.
    bool set_blackboard_entity(Entity e, std::string_view key, std::optional<Entity> value) {
        const AckeeEntity raw = value ? value->raw() : AckeeEntity{};
        return has_agents() && api().blackboard_set_entity(context().host, e.raw(), key.data(), key.size(), raw);
    }
    /// Writes a name key.
    bool set_blackboard_name(Entity e, std::string_view key, std::string_view value) {
        return has_agents() &&
               api().blackboard_set_name(context().host, e.raw(), key.data(), key.size(), value.data(), value.size());
    }
    /// Puts a key back to its type's zero. Whether the blackboard has it.
    bool clear_blackboard_key(Entity e, std::string_view key) {
        return has_agents() && api().blackboard_clear(context().host, e.raw(), key.data(), key.size());
    }
    /// Whether a key holds something other than its type's zero.
    [[nodiscard]] bool blackboard_is_set(Entity e, std::string_view key) const {
        return has_agents() && api().blackboard_is_set(context().host, e.raw(), key.data(), key.size());
    }
    /// Gives `e` a `*.behaviour.ron` tree to run from the next fixed step.
    bool start_behaviour(Entity e, std::string_view path) {
        return has_agents() && api().behaviour_start(context().host, e.raw(), path.data(), path.size());
    }
    /// Starts or stops `e`'s tree. Whether it has one.
    bool set_behaviour_running(Entity e, bool running) {
        return has_agents() && api().behaviour_set_running(context().host, e.raw(), running);
    }
    /// Whether `e`'s tree is running.
    [[nodiscard]] bool behaviour_running(Entity e) const {
        return has_agents() && api().behaviour_running(context().host, e.raw());
    }
    /// The external task `e`'s tree waits on.
    [[nodiscard]] std::optional<std::string> behaviour_task(Entity e) const {
        if (!has_agents()) {
            return std::nullopt;
        }
        const std::size_t length = api().behaviour_task(context().host, e.raw(), nullptr, 0);
        if (length == 0) {
            return std::nullopt;
        }
        std::string name(length, '\0');
        api().behaviour_task(context().host, e.raw(), name.data(), length);
        return name;
    }
    /// Finishes the external task `name` of `e`'s tree. Whether it was running.
    bool finish_behaviour_task(Entity e, std::string_view name, bool succeeded) {
        return has_agents() && api().behaviour_finish_task(context().host, e.raw(), name.data(), name.size(), succeeded);
    }
    /// Makes a noise agents hear within `loudness` metres, from `instigator` if anyone.
    void report_noise(Vec3 position, float loudness, std::optional<Entity> instigator = std::nullopt) {
        if (has_agents()) {
            const AckeeVec3 raw{position.x, position.y, position.z};
            api().perception_noise(context().host, &raw, loudness, instigator ? instigator->raw() : AckeeEntity{});
        }
    }
    /// Tells `victim`'s perception it was hurt, by `instigator` if anyone.
    void report_damage(Entity victim, std::optional<Entity> instigator, float amount) {
        if (has_agents()) {
            api().perception_damage(context().host, victim.raw(), instigator ? instigator->raw() : AckeeEntity{}, amount);
        }
    }
    /// The entity `agent` is most aware of.
    [[nodiscard]] std::optional<Entity> perception_target(Entity agent) const {
        if (!has_agents()) {
            return std::nullopt;
        }
        const AckeeEntity found = api().perception_target(context().host, agent.raw());
        if (found.index == 0 && found.generation == 0) {
            return std::nullopt;
        }
        return Entity{found};
    }
    /// How `agent` last sensed `source`.
    [[nodiscard]] std::optional<Sense> perception_sense(Entity agent, Entity source) const {
        if (!has_agents()) {
            return std::nullopt;
        }
        const std::uint32_t sense = api().perception_sense(context().host, agent.raw(), source.raw());
        if (sense == ACKEE_SENSE_NONE) {
            return std::nullopt;
        }
        return static_cast<Sense>(sense);
    }
    /// Forgets everything `agent` remembers. Whether it perceives.
    bool forget_perception(Entity agent) { return has_agents() && api().perception_forget(context().host, agent.raw()); }
    /// Runs the `*.query.ron` at `path` for `e`: the points that survived its filters, best
    /// first. Empty when it does not load.
    [[nodiscard]] std::optional<std::vector<QueryItem>> env_query(Entity e, std::string_view path) const {
        if (!has_agents()) {
            return std::nullopt;
        }
        std::uint32_t count = 0;
        if (!api().env_query(context().host, e.raw(), path.data(), path.size(), nullptr, 0, &count)) {
            return std::nullopt;
        }
        std::vector<AckeeQueryItem> raw(count);
        api().env_query(context().host, e.raw(), path.data(), path.size(), raw.data(), count, &count);
        raw.resize(std::min<std::size_t>(raw.size(), count));
        std::vector<QueryItem> items;
        items.reserve(raw.size());
        for (const AckeeQueryItem& item : raw) {
            items.push_back(QueryItem{Vec3{item.position.x, item.position.y, item.position.z}, item.score});
        }
        return items;
    }

    // ----- ABI 1.29: additive scenes and scene changes ----------------------------------------

    /// Whether the host has the ABI 1.29 calls.
    [[nodiscard]] bool has_streaming() const { return api().abi_minor >= ACKEE_STREAMING_MINOR; }
    /// Adds the scene at `path` (relative to the asset directory) at the end of the frame; an
    /// empty handle for an empty path or a world with no room for another.
    SceneHandle add_scene(std::string_view path) {
        if (!has_streaming()) {
            return SceneHandle{};
        }
        return SceneHandle{api().scene_add(context().host, path.data(), path.size())};
    }
    /// Takes an added scene's entities away at the end of the frame. Whether it was added.
    bool remove_scene(SceneHandle scene) {
        return has_streaming() && api().scene_remove(context().host, scene.handle);
    }
    /// Where an added scene is.
    [[nodiscard]] AddedScene added_scene(SceneHandle scene) const {
        if (!has_streaming()) {
            return AddedScene::None;
        }
        switch (api().scene_added_state(context().host, scene.handle)) {
        case ACKEE_SCENE_PENDING:
            return AddedScene::Pending;
        case ACKEE_SCENE_LOADED:
            return AddedScene::Loaded;
        default:
            return AddedScene::None;
        }
    }
    /// Changes the scene to the one at `path` once it has preloaded; until then this scene
    /// runs on. False for an empty path, while a change is in progress, and on an older host.
    bool change_scene(std::string_view path) {
        return has_streaming() && api().scene_change(context().host, path.data(), path.size()) == ACKEE_OK;
    }
    /// How far the scene change in progress got, 0 to 1, never going back; empty when none is
    /// in progress.
    [[nodiscard]] std::optional<float> scene_change_progress() const {
        if (!has_streaming()) {
            return std::nullopt;
        }
        float progress = api().scene_change_progress(context().host);
        if (progress < 0.0f) {
            return std::nullopt;
        }
        return progress;
    }

    // ----- ABI 1.20: the window's mode and the monitors -----------------------------------------
    //
    // What a game's display options are made of. Only the windowed player has a window: in a
    // headless run, a server or the editor's viewport, and on a host older than 1.20, the reads
    // answer nothing and the requests false. A request reaches the window at the end of the
    // frame, like `set_resolution`.

    [[nodiscard]] bool has_display_modes() const { return api().abi_minor >= ACKEE_DISPLAY_MINOR; }
    /// How the window covers the screen now; empty without a window.
    [[nodiscard]] std::optional<WindowState> window_mode() const {
        AckeeWindowMode out{};
        if (!has_display_modes() || !api().window_mode_get(context().host, &out) ||
            out.mode > ACKEE_WINDOW_FULLSCREEN) {
            return std::nullopt;
        }
        WindowState state;
        state.mode = static_cast<WindowMode>(out.mode);
        if (out.monitor != ACKEE_MONITOR_CURRENT) {
            state.monitor = out.monitor;
        }
        state.width = out.width;
        state.height = out.height;
        state.refresh_millihertz = out.refresh_millihertz;
        return state;
    }
    /// Asks for a window mode on a monitor (empty: the one the window is on). The windowed modes
    /// take `width` by `height` in physical pixels (0 by 0 keeps the window's size), no larger
    /// than the monitor; borderless fullscreen covers the monitor at the desktop's display mode;
    /// exclusive fullscreen switches to the display mode nearest the size (the desktop's at 0 by
    /// 0). False without a window, for a monitor not in `monitors()` and a size with one side
    /// zero.
    bool set_window_mode(WindowMode mode, std::optional<std::uint32_t> monitor = std::nullopt,
                         std::uint32_t width = 0, std::uint32_t height = 0) {
        if (!has_display_modes() || ((width == 0) != (height == 0))) {
            return false;
        }
        const AckeeWindowMode asked{static_cast<std::uint32_t>(mode), monitor.value_or(ACKEE_MONITOR_CURRENT),
                                    width, height, 0};
        return api().window_mode_set(context().host, &asked);
    }
    /// Asks for exclusive fullscreen at a display mode on a monitor (empty: the one the window
    /// is on), or the nearest the monitor has; borderless fullscreen where the platform refuses
    /// it.
    bool set_fullscreen_mode(std::optional<std::uint32_t> monitor, DisplayMode mode) {
        if (!has_display_modes() || mode.width == 0 || mode.height == 0) {
            return false;
        }
        const AckeeWindowMode asked{ACKEE_WINDOW_FULLSCREEN, monitor.value_or(ACKEE_MONITOR_CURRENT),
                                    mode.width, mode.height, mode.refresh_millihertz};
        return api().window_mode_set(context().host, &asked);
    }
    /// The monitors the window can be on, in the platform's order; empty without a window.
    [[nodiscard]] std::vector<Monitor> monitors() const {
        std::vector<Monitor> out;
        if (!has_display_modes()) {
            return out;
        }
        const std::uint32_t count = api().monitor_count(context().host);
        for (std::uint32_t index = 0; index < count; ++index) {
            AckeeMonitor raw{};
            std::size_t length = 0;
            if (!api().monitor_get(context().host, index, &raw, nullptr, 0, &length)) {
                continue;
            }
            Monitor monitor;
            monitor.index = index;
            monitor.name.resize(length);
            api().monitor_get(context().host, index, nullptr, monitor.name.data(), length, nullptr);
            monitor.x = raw.x;
            monitor.y = raw.y;
            monitor.width = raw.width;
            monitor.height = raw.height;
            monitor.refresh_millihertz = raw.refresh_millihertz;
            monitor.scale_factor = raw.scale_factor;
            monitor.primary = (raw.flags & ACKEE_MONITOR_PRIMARY) != 0;
            monitor.has_window = (raw.flags & ACKEE_MONITOR_HAS_WINDOW) != 0;
            out.push_back(std::move(monitor));
        }
        return out;
    }
    /// The display modes exclusive fullscreen can switch a monitor to: each size and refresh
    /// once, smallest first, each size's refresh rates slowest first. Empty for a monitor that is
    /// not there, and without a window.
    [[nodiscard]] std::vector<DisplayMode> display_modes(std::uint32_t monitor) const {
        std::vector<DisplayMode> out;
        if (!has_display_modes()) {
            return out;
        }
        const std::uint32_t count = api().display_mode_count(context().host, monitor);
        for (std::uint32_t index = 0; index < count; ++index) {
            AckeeDisplayMode raw{};
            if (api().display_mode_get(context().host, monitor, index, &raw)) {
                out.push_back(DisplayMode{raw.width, raw.height, raw.refresh_millihertz});
            }
        }
        return out;
    }

    // ----- ABI 1.21: consent ------------------------------------------------------------------
    //
    // What the player agreed to share, kept in their settings. A game that names a crash
    // service or a telemetry endpoint asks in its own screens and records the answer here;
    // nothing is sent until it is yes. On a host older than 1.21 every answer is unset and
    // every request false.

    [[nodiscard]] bool has_consent() const { return api().abi_minor >= ACKEE_CONSENT_MINOR; }
    /// What the player agreed to share of `kind`.
    [[nodiscard]] Consent consent(Sharing kind) const {
        if (!has_consent()) {
            return Consent::Unset;
        }
        switch (api().consent_get(context().host, static_cast<std::uint32_t>(kind))) {
        case ACKEE_CONSENT_GRANTED:
            return Consent::Granted;
        case ACKEE_CONSENT_REFUSED:
            return Consent::Refused;
        default:
            return Consent::Unset;
        }
    }
    /// Records the player's answer, acted on from the end of the frame. False on an older host,
    /// without player settings, or in a parallel tick.
    bool set_consent(Sharing kind, bool granted) {
        return has_consent() &&
               api().consent_set(context().host, static_cast<std::uint32_t>(kind), granted);
    }
    /// How many crash reports earlier runs left unsent.
    [[nodiscard]] std::uint32_t crash_reports_pending() const {
        return has_consent() ? api().crash_reports_pending(context().host) : 0;
    }

    // ----- ABI 1.22: positional sounds ------------------------------------------------------
    //
    // A sound at a point, or on a moving entity, heard from the active camera. A looping one is
    // changed and stopped with the loop calls. On a host older than 1.22 nothing plays and the
    // handle is zero.

    [[nodiscard]] bool has_spatial_sound() const { return api().abi_minor >= ACKEE_SPATIAL_SOUND_MINOR; }
    /// Plays a sound at `position`, heard from the active camera, and returns its handle (zero
    /// when it did not start). `path` is relative to the asset directory.
    Sound play_sound_at(std::string_view path, Vec3 position, float volume = 1.0f, Spatial spatial = {}) {
        if (!has_spatial_sound()) {
            return Sound{};
        }
        const AckeeVec3 raw_position{position.x, position.y, position.z};
        const AckeeSoundSpatial raw{spatial.min_distance, spatial.max_distance,
                                    static_cast<std::uint32_t>(spatial.rolloff),
                                    static_cast<std::uint32_t>(spatial.bus),
                                    spatial.looping ? ACKEE_SOUND_LOOP : 0u};
        return Sound{api().sound_play_at(context().host, path.data(), path.size(), &raw_position, volume, &raw)};
    }
    /// Makes a positional sound follow `e`: where the entity is at the end of every frame. False
    /// for an entity that is not alive, a handle that is zero, or an older host.
    bool attach_sound(Sound sound, Entity e) {
        return has_spatial_sound() && api().sound_attach(context().host, sound.handle, e.raw()) == ACKEE_OK;
    }

    // ----- ABI 1.22: fonts, wrapping, measuring, the clip -------------------------------------
    //
    // Text in a font of the game's own, kerned, broken at `\n` and wrapped at a width, with the
    // project's fallback fonts (`[ui] fonts`) and then Hack for what the font lacks; measured the
    // same way it is drawn; and a clip rectangle for a scrolling list. On a host older than 1.22
    // text draws in Hack unwrapped, measures as the monospace font and nothing is clipped.

    [[nodiscard]] bool has_fonts() const { return api().abi_minor >= ACKEE_FONTS_MINOR; }
    /// Loads a font file (TrueType or OpenType, relative to the asset directory); the same font
    /// for the same path, and the default when it cannot be loaded.
    Font ui_font(std::string_view path) {
        if (!has_fonts()) {
            return Font{};
        }
        return Font{api().ui_font(context().host, path.data(), path.size())};
    }
    /// Draws text this frame in `font`, broken at `\n` and wrapped at `max_width` UI units between
    /// words (no wrapping at zero). `position` is the top of the first line at the aligned edge;
    /// each line is aligned on its own and `size` apart.
    void ui_text_box(Font font, Vec2 position, float size, float max_width, std::string_view text,
                     Color color = Color::white(), Align align = Align::Left) {
        if (!has_fonts()) {
            ui_text(position, size, text, color, align);
            return;
        }
        const AckeeColor raw = color.to_abi();
        api().ui_text_box(context().host, font.id, position.x, position.y, size, max_width, &raw,
                          static_cast<std::uint32_t>(align), text.data(), text.size());
    }
    /// How big `ui_text_box` would draw `text`: the widest line, and `size` times the lines, in
    /// UI units.
    [[nodiscard]] Vec2 ui_measure_text(Font font, float size, std::string_view text, float max_width = 0.0f) const {
        if (!has_fonts()) {
            return Vec2{text_width(text, size), size};
        }
        AckeeVec2 out{};
        api().ui_measure_text(context().host, font.id, size, text.data(), text.size(), max_width, &out);
        return Vec2{out.x, out.y};
    }
    /// Clips every UI draw after this one this frame to `rect`, or stops clipping without one.
    void ui_set_clip(std::optional<Rect> rect) {
        if (!has_fonts()) {
            return;
        }
        if (rect) {
            const AckeeRect raw = rect->to_abi();
            api().ui_set_clip(context().host, &raw);
        } else {
            api().ui_set_clip(context().host, nullptr);
        }
    }

    // ----- ABI 1.22: typed text and key labels ------------------------------------------------
    //
    // What the player typed this frame (from the keyboard and the IME), the IME turned on while a
    // text field has focus, and a key named as the player's keyboard prints it. On a host older
    // than 1.22 nothing is typed and keys have their US names.

    [[nodiscard]] bool has_text_input() const { return api().abi_minor >= ACKEE_TEXT_INPUT_MINOR; }
    /// The text the player typed this frame. Control characters are not in it: Backspace and
    /// Enter are keys.
    [[nodiscard]] std::string input_text() const {
        if (!has_text_input()) {
            return {};
        }
        std::string text(64, '\0');
        std::size_t length = api().input_text(context().host, text.data(), text.size());
        if (length > text.size()) {
            text.resize(length);
            length = std::min(length, api().input_text(context().host, text.data(), text.size()));
        }
        text.resize(length);
        return text;
    }
    /// Turns the IME on while a text field has focus, and off again. It is off unless asked for,
    /// because an active Japanese or Chinese IME takes the keys a game moves with.
    void set_text_capture(bool on) {
        if (has_text_input()) {
            api().input_text_capture(context().host, on);
        }
    }
    /// What the player's keyboard prints on `key`: `Z` for `Key::W` on an AZERTY keyboard.
    [[nodiscard]] std::string key_label(Key key) const {
        const auto raw = static_cast<std::uint32_t>(key);
        if (!has_text_input()) {
            return detail::us_key_label(raw);
        }
        std::string text(64, '\0');
        std::size_t length = api().input_key_label(context().host, raw, text.data(), text.size());
        if (length > text.size()) {
            text.resize(length);
            length = std::min(length, api().input_key_label(context().host, raw, text.data(), text.size()));
        }
        text.resize(length);
        return text;
    }

    // ----- ABI 1.22: debug lines --------------------------------------------------------------
    //
    // A line in world space for this frame only, and the shapes built from it, with the Rust
    // SDK's arithmetic: a shape drawn from either language is the same lines to the bit. A
    // packaged game whose settings say `[debug] lines = false` drops them; a host older than 1.22
    // draws nothing.

    [[nodiscard]] bool has_debug_lines() const { return api().abi_minor >= ACKEE_DEBUG_LINE_MINOR; }
    /// Draws a line this frame, in linear RGBA: hidden behind the scene, or over it with `on_top`.
    void debug_line(Vec3 from, Vec3 to, Color color = Color::white(), bool on_top = false) {
        if (!has_debug_lines()) {
            return;
        }
        const AckeeVec3 raw_from{from.x, from.y, from.z};
        const AckeeVec3 raw_to{to.x, to.y, to.z};
        const AckeeColor raw_color = color.to_abi();
        api().debug_line(context().host, &raw_from, &raw_to, &raw_color, on_top);
    }
    /// A box: its twelve edges, around `center`, `half_extents` from it along its own axes, turned
    /// by `rotation`.
    void debug_box(Vec3 center, Vec3 half_extents, Quat rotation, Color color = Color::white(),
                   bool on_top = false) {
        std::array<Vec3, 8> corners{};
        for (std::size_t i = 0; i < 8; ++i) {
            const Vec3 local{(i & 1) == 0 ? -half_extents.x : half_extents.x,
                             (i & 2) == 0 ? -half_extents.y : half_extents.y,
                             (i & 4) == 0 ? -half_extents.z : half_extents.z};
            const Vec3 turned = detail::debug_rotate(rotation, local);
            corners[i] = Vec3{center.x + turned.x, center.y + turned.y, center.z + turned.z};
        }
        // Corners that differ in one bit share an edge.
        for (std::size_t i = 0; i < 8; ++i) {
            for (const std::size_t bit : {std::size_t{1}, std::size_t{2}, std::size_t{4}}) {
                if ((i & bit) == 0) {
                    debug_line(corners[i], corners[i | bit], color, on_top);
                }
            }
        }
    }
    /// A circle of 24 segments around `center` in the plane of the unit vectors `u` and `v`.
    void debug_circle(Vec3 center, Vec3 u, Vec3 v, float radius, Color color = Color::white(),
                      bool on_top = false) {
        const auto point = [&](std::size_t k) {
            const auto& [c, s] = detail::debug_circle[k % detail::debug_circle.size()];
            return detail::debug_add_scaled(detail::debug_add_scaled(center, u, c * radius), v, s * radius);
        };
        for (std::size_t k = 0; k < detail::debug_circle.size(); ++k) {
            debug_line(point(k), point(k + 1), color, on_top);
        }
    }
    /// A sphere: three circles around `center`, one in each of the world's planes.
    void debug_sphere(Vec3 center, float radius, Color color = Color::white(), bool on_top = false) {
        const Vec3 x{1.0f, 0.0f, 0.0f};
        const Vec3 y{0.0f, 1.0f, 0.0f};
        const Vec3 z{0.0f, 0.0f, 1.0f};
        debug_circle(center, x, y, radius, color, on_top);
        debug_circle(center, y, z, radius, color, on_top);
        debug_circle(center, z, x, radius, color, on_top);
    }
    /// A capsule from `a` to `b` (the centres of its two ends) of `radius`: a circle at each end,
    /// four lines along its sides, and the half circles that round its ends.
    void debug_capsule(Vec3 a, Vec3 b, float radius, Color color = Color::white(), bool on_top = false) {
        const Vec3 axis{b.x - a.x, b.y - a.y, b.z - a.z};
        const std::optional<Vec3> dir = detail::debug_normalized(axis);
        if (!dir) {
            debug_sphere(a, radius, color, on_top);
            return;
        }
        const auto [u, v] = detail::debug_perpendiculars(*dir);
        debug_circle(a, u, v, radius, color, on_top);
        debug_circle(b, u, v, radius, color, on_top);
        for (const Vec3 side : {u, v}) {
            for (const float sign : {1.0f, -1.0f}) {
                const float offset = sign * radius;
                debug_line(detail::debug_add_scaled(a, side, offset), detail::debug_add_scaled(b, side, offset),
                           color, on_top);
            }
        }
        // The rounded ends: half circles away from the middle, in both planes.
        const std::array<std::pair<Vec3, float>, 2> ends{{{b, 1.0f}, {a, -1.0f}}};
        for (const auto& [end, out] : ends) {
            for (const Vec3 side : {u, v}) {
                const auto point = [&](std::size_t k) {
                    const auto& [c, s] = detail::debug_circle[k];
                    const float along = out * s * radius;
                    return detail::debug_add_scaled(detail::debug_add_scaled(end, side, c * radius), *dir, along);
                };
                for (std::size_t k = 0; k < 12; ++k) {
                    debug_line(point(k), point(k + 1), color, on_top);
                }
            }
        }
    }
    /// An arrow from `from` to `to`: the line and a head of four strokes, a fifth of its length.
    void debug_arrow(Vec3 from, Vec3 to, Color color = Color::white(), bool on_top = false) {
        debug_line(from, to, color, on_top);
        const Vec3 shaft{to.x - from.x, to.y - from.y, to.z - from.z};
        const std::optional<Vec3> dir = detail::debug_normalized(shaft);
        if (!dir) {
            return;
        }
        const float xx = shaft.x * shaft.x;
        const float yy = shaft.y * shaft.y;
        const float zz = shaft.z * shaft.z;
        const float length = std::sqrt(xx + yy + zz);
        const float head = length * 0.2f;
        const auto [u, v] = detail::debug_perpendiculars(*dir);
        const Vec3 base = detail::debug_add_scaled(to, *dir, -head);
        const float spread = head * 0.5f;
        for (const Vec3 side : {u, v}) {
            for (const float sign : {1.0f, -1.0f}) {
                debug_line(to, detail::debug_add_scaled(base, side, sign * spread), color, on_top);
            }
        }
    }

    // ----- ABI 1.23: holding still and loading ahead ------------------------------------------
    //
    // `set_paused` stops the game's clock from the next frame on: `dt` is zero, no fixed ticks
    // run, and physics, animators, particles, weather, wind, hair and cloth hold still, while
    // `on_tick` goes on for the pause menu, which animates by `real_dt`. `set_time_scale` runs
    // the clock slower or faster; a fixed tick keeps its length. Both are refused in a network
    // session. `preload` decodes assets and what they name on the engine's I/O workers, so a
    // later spawn decodes nothing; `asset_state` and `preload_progress` say how far it got. The
    // Rust SDK's calls, answer for answer. On a host older than 1.23 the setters do nothing and
    // say so, the clock reads as running at scale 1, `real_dt` is 0 and nothing is preloaded.

    [[nodiscard]] bool has_time_control() const { return api().abi_minor >= ACKEE_TIME_CONTROL_MINOR; }
    /// Pauses (true) or unpauses the game's clock from the next frame on. False where the host
    /// refused: in a network session, in a parallel tick, or on an older host.
    bool set_paused(bool paused) {
        return has_time_control() && api().time_set_paused(context().host, paused) == ACKEE_OK;
    }
    /// Whether the game's clock is paused.
    [[nodiscard]] bool paused() const { return has_time_control() && api().time_paused(context().host); }
    /// Runs the game's clock at `scale` times real time from the next frame on: finite, in
    /// [0, 100]. False where the host refused; the scale is then as it was.
    bool set_time_scale(float scale) {
        return has_time_control() && api().time_set_scale(context().host, scale) == ACKEE_OK;
    }
    /// The game clock's scale: 1 is real time.
    [[nodiscard]] float time_scale() const {
        return has_time_control() ? api().time_scale(context().host) : 1.0f;
    }
    /// The real duration of the frame in seconds, whatever the pause and the scale say.
    [[nodiscard]] float real_dt() const {
        return has_time_control() ? api().time_real_delta(context().host) : 0.0f;
    }

    // ----- ABI 1.53: the wall clock -----------------------------------------------------------
    //
    // The date and time, for stamping a save and showing a clock. Every read in a frame gets
    // one answer. A run that takes no real time and a replay are given answers that repeat
    // (`Clock::simulated`). The Rust SDK's call, answer for answer; nothing on a host older
    // than 1.53.

    [[nodiscard]] bool has_clock() const { return api().abi_minor >= ACKEE_CLOCK_MINOR; }
    /// The date and time.
    [[nodiscard]] std::optional<Clock> clock() const {
        if (!has_clock()) {
            return std::nullopt;
        }
        AckeeClock raw{};
        if (!api().clock_now(context().host, &raw)) {
            return std::nullopt;
        }
        return Clock{raw.unix_seconds, raw.utc_offset_seconds, (raw.flags & ACKEE_CLOCK_SIMULATED) != 0};
    }

    // ----- ABI 1.54: runtime meshes (ADR 0154) -----------------------------------------------
    //
    // Geometry and materials made while the game runs, worn by ordinary entities. What a frame
    // makes or changes is uploaded at the end of it. The Rust SDK's calls, answer for answer;
    // nothing on a host older than 1.54.

    [[nodiscard]] bool has_runtime_meshes() const { return api().abi_minor >= ACKEE_RUNTIME_MESHES_MINOR; }
    /// Makes a mesh of `data`; `std::nullopt` for data the host refuses.
    std::optional<MeshHandle> create_mesh(const MeshData& data) {
        if (!has_runtime_meshes()) {
            return std::nullopt;
        }
        const RawMesh raw(data);
        const std::uint32_t id = api().mesh_create(context().host, raw.positions.data(), count(raw.positions),
            raw.normals.data(), count(raw.normals), raw.uvs.data(), count(raw.uvs), raw.colors.data(),
            count(raw.colors), data.indices.data(), count(data.indices), raw.submeshes.data(),
            count(raw.submeshes));
        if (id == 0) {
            return std::nullopt;
        }
        return MeshHandle{id};
    }
    /// Replaces `mesh`'s geometry; its entities draw the new one from the end of the frame.
    bool update_mesh(MeshHandle mesh, const MeshData& data) {
        if (!has_runtime_meshes()) {
            return false;
        }
        const RawMesh raw(data);
        return api().mesh_update(context().host, mesh.id, raw.positions.data(), count(raw.positions),
            raw.normals.data(), count(raw.normals), raw.uvs.data(), count(raw.uvs), raw.colors.data(),
            count(raw.colors), data.indices.data(), count(data.indices), raw.submeshes.data(),
            count(raw.submeshes));
    }
    /// Frees `mesh`; the entities wearing it stay, drawn with nothing.
    bool destroy_mesh(MeshHandle mesh) {
        return has_runtime_meshes() && api().mesh_destroy(context().host, mesh.id);
    }
    /// The material file `path`, the same reference each time it is asked for.
    std::optional<MaterialRef> material_asset(std::string_view path) {
        if (!has_runtime_meshes()) {
            return std::nullopt;
        }
        const std::uint32_t id = api().material_load(context().host, path.data(), path.size());
        if (id == 0) {
            return std::nullopt;
        }
        return MaterialRef{id};
    }
    /// Makes a material of `material`'s numbers (and texture).
    std::optional<MaterialRef> create_material(const RuntimeMaterial& material) {
        if (!has_runtime_meshes()) {
            return std::nullopt;
        }
        std::uint32_t flags = 0;
        if (material.double_sided) {
            flags |= ACKEE_MATERIAL_DOUBLE_SIDED;
        }
        if (!material.cast_shadows) {
            flags |= ACKEE_MATERIAL_NO_SHADOWS;
        }
        const AckeeMaterialDesc desc{static_cast<std::uint32_t>(sizeof(AckeeMaterialDesc)), flags,
            material.base_color.to_abi(), AckeeVec3{material.emissive.x, material.emissive.y, material.emissive.z},
            material.roughness, material.metallic, AckeeVec2{material.uv_scale.x, material.uv_scale.y}};
        const std::uint32_t id =
            api().material_create(context().host, &desc, material.texture.data(), material.texture.size());
        if (id == 0) {
            return std::nullopt;
        }
        return MaterialRef{id};
    }
    /// Frees `material`; its wearers draw with the default material.
    bool destroy_material(MaterialRef material) {
        return has_runtime_meshes() && api().material_destroy(context().host, material.id);
    }
    /// Spawns an entity at `transform` wearing `mesh`, submesh slot `i` in `materials[i]`.
    std::optional<Entity> spawn_mesh(MeshHandle mesh, std::span<const MaterialRef> materials,
                                     const Transform& transform, MeshFlags flags = MeshFlags::None) {
        if (!has_runtime_meshes()) {
            return std::nullopt;
        }
        const std::vector<std::uint32_t> ids = material_ids(materials);
        const AckeeTransform raw = transform.to_abi();
        const Entity entity{api().mesh_spawn(context().host, mesh.id, ids.data(), count(ids), &raw,
                                             static_cast<std::uint32_t>(flags))};
        if (entity == Entity{}) {
            return std::nullopt;
        }
        return entity;
    }
    /// Dresses `entity` in `mesh` (none: takes the runtime mesh it wears off).
    bool set_mesh_of(Entity entity, std::optional<MeshHandle> mesh, std::span<const MaterialRef> materials,
                     MeshFlags flags = MeshFlags::None) {
        if (!has_runtime_meshes()) {
            return false;
        }
        const std::vector<std::uint32_t> ids = material_ids(materials);
        return api().mesh_set_of(context().host, entity.raw(), mesh ? mesh->id : 0, ids.data(), count(ids),
                                 static_cast<std::uint32_t>(flags));
    }

    // ----- ABI 1.55: runtime terraforming (ADR 0155) -----------------------------------------
    //
    // The ground changed while the game runs: at once for `terrain_height_at`, at the end of
    // the frame for drawing, colliders and grass. Saved where the project sets `[game]
    // save_world_edits`; elsewhere a game does it again. The Rust SDK's calls, answer for answer; nothing on a host older than 1.55.

    [[nodiscard]] bool has_terraforming() const { return api().abi_minor >= ACKEE_TERRAFORM_MINOR; }
    /// Sculpts the ground in a circle; true when ground changed.
    bool terrain_sculpt(const Sculpt& sculpt) {
        if (!has_terraforming()) {
            return false;
        }
        const AckeeTerrainSculpt desc{static_cast<std::uint32_t>(sizeof(AckeeTerrainSculpt)),
            static_cast<std::uint32_t>(sculpt.tool), static_cast<std::uint32_t>(sculpt.clear),
            AckeeVec3{sculpt.center.x, sculpt.center.y, sculpt.center.z}, sculpt.radius, sculpt.hardness,
            sculpt.amount, sculpt.target_height, sculpt.noise_size, sculpt.seed};
        return api().terrain_sculpt(context().host, &desc);
    }
    /// Levels the ground along `points` (each one's `y` the height there) across `width`,
    /// easing back over `falloff` metres either side; true when ground changed.
    bool terrain_flatten_path(std::span<const Vec3> points, float width, float falloff,
                              TerrainClear clear = TerrainClear::None) {
        if (!has_terraforming() || points.empty()) {
            return false;
        }
        std::vector<AckeeVec3> raw;
        raw.reserve(points.size());
        for (const Vec3& p : points) {
            raw.push_back(AckeeVec3{p.x, p.y, p.z});
        }
        return api().terrain_flatten_path(context().host, raw.data(), count(raw), width, falloff,
                                          static_cast<std::uint32_t>(clear));
    }
    /// Paints splat layer `layer` (by name) in a circle; true when ground changed.
    bool terrain_paint(std::string_view layer, Vec3 center, float radius, float hardness, float amount) {
        if (!has_terraforming()) {
            return false;
        }
        return api().terrain_paint(context().host, layer.data(), layer.size(),
                                   AckeeVec3{center.x, center.y, center.z}, radius, hardness, amount);
    }

    // ----- ABI 1.60: holes, tunnels and the underground view (ADR 0160) ----------------------
    //
    // The Rust SDK's calls, answer for answer; nothing on a host older than 1.60.

    [[nodiscard]] bool has_tunnels() const { return api().abi_minor >= ACKEE_TUNNELS_MINOR; }
    /// Takes the ground away in a circle: not drawn, not collided with, no height there, its trees
    /// and grass gone. True when a cell changed.
    bool terrain_cut_holes(Vec3 center, float radius) {
        return has_tunnels() &&
               api().terrain_cut_holes(context().host, AckeeVec3{center.x, center.y, center.z}, radius);
    }
    /// Gives the ground back in a circle, at the height it had. True when a cell changed.
    bool terrain_fill_holes(Vec3 center, float radius) {
        return has_tunnels() &&
               api().terrain_fill_holes(context().host, AckeeVec3{center.x, center.y, center.z}, radius);
    }
    /// Whether a point is over a hole, with no ground of any terrain there.
    [[nodiscard]] bool terrain_is_hole_at(float x, float z) const {
        return has_tunnels() && api().terrain_is_hole_at(context().host, x, z);
    }
    /// Builds a tunnel along `points`, the middle of its floor, `2 * radius` wide and
    /// `1.5 * radius` tall, wherever the path runs into a hillside. `materials`: the lining's, the
    /// floor's and the outside's, concrete where there are fewer. None for a path no hill covers,
    /// one with fewer than 2 points or more than 4,096, and a stretch steeper than one in one.
    std::optional<Entity> terrain_tunnel_create(std::span<const Vec3> points, float radius,
                                                std::span<const MaterialRef> materials = {},
                                                bool collider = true) {
        if (!has_tunnels()) {
            return std::nullopt;
        }
        std::vector<AckeeVec3> raw;
        raw.reserve(points.size());
        for (const Vec3& p : points) {
            raw.push_back(AckeeVec3{p.x, p.y, p.z});
        }
        const std::vector<std::uint32_t> ids = material_ids(materials);
        const Entity entity{api().terrain_tunnel_create(
            context().host, raw.data(), count(raw), radius, ids.data(), count(ids),
            collider ? 0u : static_cast<std::uint32_t>(ACKEE_TUNNEL_NO_COLLIDER))};
        if (entity == Entity{}) {
            return std::nullopt;
        }
        return entity;
    }
    /// Removes a tunnel and fills the openings it cut; despawning its entity does the same.
    bool terrain_tunnel_remove(Entity tunnel) {
        return has_tunnels() && api().terrain_tunnel_remove(context().host, tunnel.raw());
    }
    /// How much of the terrain the camera sees through, 0 (none) to 1 (all of it).
    bool terrain_set_xray(float amount) {
        return has_tunnels() && api().terrain_set_xray(context().host, amount);
    }

    // ----- ABI 1.61: water poured, raised, drained and changed (ADR 0161) ---------------------
    //
    // The Rust SDK's calls, answer for answer; nothing on a host older than 1.61.

    [[nodiscard]] bool has_water_bodies() const { return api().abi_minor >= ACKEE_WATER_BODIES_MINOR; }
    /// Pours water onto a terrain at `point`, rising at `rate` metres a second (at once when 0) until
    /// it stands at the world height `level`, no higher than where it would run off into the sea. It
    /// finds its own outline and follows the ground when that changes. In water already poured, it
    /// sends that body to `level` and answers it. None where there is nothing to fill.
    std::optional<Entity> water_fill(Vec3 point, float level, float rate) {
        if (!has_water_bodies()) {
            return std::nullopt;
        }
        const Entity body{api().water_fill(context().host, AckeeVec3{point.x, point.y, point.z}, level, rate)};
        return body == Entity{} ? std::nullopt : std::optional{body};
    }
    /// Sends a body to another level; false for a river and an entity that is no water.
    bool water_set_level(Entity body, float level, float rate) {
        return has_water_bodies() && api().water_set_level(context().host, body.raw(), level, rate);
    }
    /// The level a body stands at now, without waves.
    [[nodiscard]] std::optional<float> water_level_of(Entity body) const {
        float out = 0.0f;
        if (has_water_bodies() && api().water_level_of(context().host, body.raw(), &out)) {
            return out;
        }
        return std::nullopt;
    }
    /// Changes what a body looks like: its colour, and the metres of it through which almost
    /// nothing is seen.
    bool water_set_look(Entity body, Color color, float clarity) {
        return has_water_bodies() &&
               api().water_set_look(context().host, body.raw(), AckeeColor{color.r, color.g, color.b, color.a},
                                    clarity);
    }
    /// Shows water pouring into a body, `width` metres wide from `point` along `direction` at
    /// `strength` metres a second. It adds no water. Up to 16 to a body.
    bool water_add_inflow(Entity body, Vec3 point, Vec3 direction, float strength, float width) {
        return has_water_bodies() &&
               api().water_add_inflow(context().host, body.raw(), AckeeVec3{point.x, point.y, point.z},
                                      AckeeVec3{direction.x, direction.y, direction.z}, strength, width);
    }
    /// Stops all that pours into a body. True when something did.
    bool water_clear_inflows(Entity body) {
        return has_water_bodies() && api().water_clear_inflows(context().host, body.raw());
    }
    /// Drains a body at `rate` metres a second and despawns it when it is dry, at once when 0.
    bool water_remove(Entity body, float rate) {
        return has_water_bodies() && api().water_remove(context().host, body.raw(), rate);
    }
    /// The body whose water is over a point.
    [[nodiscard]] std::optional<Entity> water_body_at(float x, float z) const {
        if (!has_water_bodies()) {
            return std::nullopt;
        }
        const Entity body{api().water_body_at(context().host, x, z)};
        return body == Entity{} ? std::nullopt : std::optional{body};
    }
    /// Keeps every ocean there is off a strip of ground `width` metres wide along `points`, or with
    /// `on` false lets it back.
    bool water_keep_out(std::span<const Vec3> points, float width, bool on) {
        if (!has_water_bodies()) {
            return false;
        }
        std::vector<AckeeVec3> raw;
        raw.reserve(points.size());
        for (const Vec3& p : points) {
            raw.push_back(AckeeVec3{p.x, p.y, p.z});
        }
        return api().water_keep_out(context().host, raw.data(), count(raw), width, on);
    }

    // ----- ABI 1.62: building on a large world (ADR 0162) -------------------------------------
    //
    // The Rust SDK's calls, answer for answer; nothing on a host older than 1.62.

    [[nodiscard]] bool has_world_building() const { return api().abi_minor >= ACKEE_WORLD_EDITING_MINOR; }
    /// Builds a road through `points`, a smooth curve, on the ground as it is or, with
    /// `level_ground`, on a bed it makes first. Near the ground its sides go down into it and
    /// higher ground beside it is held back by a wall; further up than `bridge_above` it is a deck
    /// on supports. None for fewer than 2 points or more than 4,096, a bend tighter than it is wide,
    /// a section that is not from left to right, and a path that leaves the world's bounds.
    std::optional<Entity> road_build(std::span<const RoadPoint> points, const RoadProfile& profile) {
        if (!has_world_building()) {
            return std::nullopt;
        }
        std::vector<AckeeRoadPoint> path;
        path.reserve(points.size());
        for (const RoadPoint& p : points) {
            path.push_back(AckeeRoadPoint{{p.position.x, p.position.y, p.position.z}, p.bank});
        }
        std::vector<AckeeRoadSectionPoint> section;
        section.reserve(profile.section.size());
        for (const RoadSectionPoint& p : profile.section) {
            section.push_back(AckeeRoadSectionPoint{p.offset, p.height, p.slot});
        }
        const std::vector<std::uint32_t> ids = material_ids(profile.materials);
        const AckeeRoadDesc desc{static_cast<std::uint32_t>(sizeof(AckeeRoadDesc)),
                                 road_flags(profile.collider, profile.level_ground),
                                 profile.structure,
                                 profile.deck,
                                 profile.bridge_above,
                                 profile.buried_below,
                                 profile.support_spacing,
                                 profile.support_width,
                                 profile.shoulder,
                                 profile.falloff};
        return built(api().road_build(context().host, path.data(), count(path), section.data(),
                                      count(section), ids.data(), count(ids), &desc));
    }
    /// Joins the nearest ends of 2 to 16 roads that stop short of each other, paving from the strips
    /// whose slot is `surface`. `materials`: the paving's, the edges' and the stop lines', which are
    /// `line` metres wide, none at 0.
    std::optional<Entity> road_junction_build(std::span<const Entity> roads,
                                              std::span<const MaterialRef> materials = {},
                                              std::uint32_t surface = 0, float line = 0.3f,
                                              bool level_ground = true) {
        if (!has_world_building()) {
            return std::nullopt;
        }
        std::vector<AckeeEntity> raw;
        raw.reserve(roads.size());
        for (const Entity& road : roads) {
            raw.push_back(road.raw());
        }
        const std::vector<std::uint32_t> ids = material_ids(materials);
        return built(api().road_junction_build(context().host, raw.data(), count(raw), ids.data(),
                                               count(ids), surface, line, road_flags(true, level_ground)));
    }
    /// Lays a heightmap image on the ground: a PNG, TIFF, EXR or RAW file among the assets.
    bool terrain_import_heightmap(std::string_view path, const HeightmapPlacement& at) {
        const AckeeHeightmapDesc desc{static_cast<std::uint32_t>(sizeof(AckeeHeightmapDesc)),
                                      static_cast<std::uint32_t>(at.clear),
                                      {at.center.x, at.center.y, at.center.z},
                                      {at.size.x, at.size.y},
                                      at.scale,
                                      at.sea_level,
                                      at.falloff,
                                      at.raw_width,
                                      at.raw_height,
                                      at.range_low,
                                      at.range_high};
        return has_world_building() &&
               api().terrain_import_heightmap(context().host, path.data(), path.size(), &desc);
    }
    /// Looks over ground to build on. It changes nothing. None for an area with no size or a value
    /// that is not finite.
    [[nodiscard]] std::optional<GroundReport> terrain_buildable(const GroundArea& area) const {
        const bool sound = std::isfinite(area.size.x) && std::isfinite(area.size.y) &&
                           area.size.x > 0.0f && area.size.y > 0.0f && std::isfinite(area.center.x) &&
                           std::isfinite(area.center.z) && std::isfinite(area.yaw) &&
                           std::isfinite(area.max_slope) && std::isfinite(area.clearance);
        if (!has_world_building() || !sound) {
            return std::nullopt;
        }
        AckeeGroundReport out{};
        out.flags = ACKEE_GROUND_OFF_TERRAIN;
        const AckeeGroundArea desc = raw_area(area);
        static_cast<void>(api().terrain_buildable(context().host, &desc, &out));
        const auto has = [&](std::uint32_t flag) { return (out.flags & flag) != 0; };
        GroundReport report;
        report.off_terrain = has(ACKEE_GROUND_OFF_TERRAIN);
        report.too_steep = has(ACKEE_GROUND_STEEP);
        report.under_water = has(ACKEE_GROUND_UNDER_WATER);
        report.over_hole = has(ACKEE_GROUND_HOLE);
        report.out_of_bounds = has(ACKEE_GROUND_OUT_OF_BOUNDS);
        report.blocked_by = built(out.blocked_by);
        report.lowest = out.lowest;
        report.highest = out.highest;
        report.mean = out.mean;
        report.slope = out.slope;
        return report;
    }
    /// Levels an area to the world height `height`, easing back to the ground round it over
    /// `falloff` metres. True when any ground changed.
    bool terrain_level_area(const GroundArea& area, float height, float falloff,
                            TerrainClear clear = TerrainClear::All) {
        const AckeeGroundArea desc = raw_area(area);
        return has_world_building() && api().terrain_level_area(context().host, &desc, height, falloff,
                                                               static_cast<std::uint32_t>(clear));
    }
    /// Gives the overlay `name` its grid. It is seen once `overlay_show` shows it.
    bool overlay_set(std::string_view name, const OverlayGrid& grid) {
        if (!has_world_building()) {
            return false;
        }
        const AckeeOverlayDesc desc{static_cast<std::uint32_t>(sizeof(AckeeOverlayDesc)),
                                    grid.smooth ? static_cast<std::uint32_t>(ACKEE_OVERLAY_SMOOTH) : 0u,
                                    grid.columns,
                                    grid.rows,
                                    {grid.origin.x, grid.origin.y, grid.origin.z},
                                    grid.cell,
                                    grid.low,
                                    grid.high,
                                    grid.bottom,
                                    grid.top};
        std::vector<AckeeColor> colors;
        colors.reserve(grid.colors.size());
        for (const Color& c : grid.colors) {
            colors.push_back(AckeeColor{c.r, c.g, c.b, c.a});
        }
        return api().overlay_set(context().host, name.data(), name.size(), &desc, grid.values.data(),
                                 static_cast<std::uint32_t>(grid.values.size()), colors.data(),
                                 count(colors));
    }
    /// Tints the world with one overlay, `opacity` 0 to 1, in place of the one shown before; an empty
    /// name shows none.
    bool overlay_show(std::string_view name, float opacity = 0.6f) {
        return has_world_building() &&
               api().overlay_show(context().host, name.data(), name.size(), opacity);
    }
    /// Forgets an overlay.
    bool overlay_remove(std::string_view name) {
        return has_world_building() && api().overlay_remove(context().host, name.data(), name.size());
    }
    /// Draws an overlay's scale on the screen this frame: its colours along `rect`, with what its two
    /// ends mean under them.
    void overlay_legend(Rect rect, std::span<const Color> colors, std::string_view low,
                        std::string_view high) {
        if (colors.empty()) {
            return;
        }
        if (colors.size() == 1) {
            ui_rect(rect, colors[0]);
        }
        const float width = rect.width / static_cast<float>(colors.size() > 1 ? colors.size() - 1 : 1);
        for (std::size_t i = 0; i + 1 < colors.size(); ++i) {
            Rect part = rect;
            part.x = rect.x + width * static_cast<float>(i);
            part.width = width;
            ui_linear_gradient(part, 0.0f, colors[i], colors[i + 1]);
        }
        const float size = rect.height > 12.0f ? rect.height : 12.0f;
        const float y = rect.y + rect.height + 4.0f;
        ui_text(Vec2{rect.x, y}, size, low, Color::white(), Align::Left);
        ui_text(Vec2{rect.x + rect.width, y}, size, high, Color::white(), Align::Right);
    }
    /// Says which part of the world gameplay may change, by the X and Z of two corners: terraforming
    /// stops at its edge, and a road, a tunnel or poured water outside it is refused. Call it again
    /// to let the world grow.
    bool world_set_bounds(Vec3 min, Vec3 max) {
        return has_world_building() &&
               api().world_set_bounds(context().host, AckeeVec3{min.x, min.y, min.z},
                                      AckeeVec3{max.x, max.y, max.z});
    }
    /// Lets gameplay change all of the world, as it starts.
    bool world_clear_bounds() { return world_set_bounds(Vec3{}, Vec3{}); }
    /// The world's bounds, the least corner and the most; none where it has none.
    [[nodiscard]] std::optional<std::pair<Vec3, Vec3>> world_bounds() const {
        AckeeVec3 min{};
        AckeeVec3 max{};
        if (!has_world_building() || !api().world_bounds(context().host, &min, &max)) {
            return std::nullopt;
        }
        return std::pair{Vec3{min.x, min.y, min.z}, Vec3{max.x, max.y, max.z}};
    }

    // ----- ABI 1.67: things built from parts, and liveries (ADR 0168) ---------------------------
    //
    // The Rust SDK's calls, answer for answer; nothing on a host older than 1.67.

    [[nodiscard]] bool has_assemblies() const { return api().abi_minor >= ACKEE_ASSEMBLY_MINOR; }
    /// Puts a new part from a `*.part.ron` at a place of an entity's assembly, in place of the one
    /// there. The first part's place is the empty name, and a part there makes an assembly of an
    /// entity that is none. What was on the old part stays where the new one has such a place for
    /// it.
    Fitted assembly_fit(Entity entity, std::string_view place, std::string_view part) {
        if (!has_assemblies()) {
            return Fitted::NoEntity;
        }
        return static_cast<Fitted>(
            api().assembly_fit(context().host, entity.raw(), place.data(), place.size(), part.data(),
                part.size()));
    }
    /// Takes a part off, with what is on it; all of them for the empty name. Whether there was one.
    bool assembly_take(Entity entity, std::string_view place) {
        return has_assemblies() && api().assembly_take(context().host, entity.raw(), place.data(),
            place.size());
    }
    /// How many places an entity's assembly has, taken and free.
    [[nodiscard]] std::uint32_t assembly_place_count(Entity entity) const {
        return has_assemblies() ? api().assembly_place_count(context().host, entity.raw()) : 0;
    }
    /// The name of a place, in the order of their names: those of the places it is under with `/`
    /// between, as in `engine/turbo`.
    [[nodiscard]] std::string assembly_place_name(Entity entity, std::uint32_t index) const {
        if (!has_assemblies()) {
            return {};
        }
        return all_text([&](char* out, std::size_t capacity) {
            return api().assembly_place_name(context().host, entity.raw(), index, out, capacity);
        });
    }
    /// The names of all the places of an assembly.
    [[nodiscard]] std::vector<std::string> assembly_places(Entity entity) const {
        std::vector<std::string> names;
        const std::uint32_t count = assembly_place_count(entity);
        for (std::uint32_t i = 0; i < count; ++i) {
            names.push_back(assembly_place_name(entity, i));
        }
        return names;
    }
    /// A place of an assembly and what is on it. `nullopt` where there is no such place.
    [[nodiscard]] std::optional<AssemblyPlace> assembly_place(Entity entity, std::string_view place) const {
        AckeeAssemblyPlace out{};
        if (!has_assemblies() || !api().assembly_place(context().host, entity.raw(), place.data(),
            place.size(), &out)) {
            return std::nullopt;
        }
        return AssemblyPlace{Entity(out.model), Vec3{out.position.x, out.position.y, out.position.z},
            Quat{out.rotation.x, out.rotation.y, out.rotation.z, out.rotation.w}, out.needed != 0,
            out.taken != 0, out.failed != 0, out.wear, out.mass};
    }
    /// The file, name or kind of the part at a place, or what the place takes, empty where there is
    /// none.
    [[nodiscard]] std::string assembly_place_text(Entity entity, std::string_view place,
        PlaceText field) const {
        if (!has_assemblies()) {
            return {};
        }
        return all_text([&](char* out, std::size_t capacity) {
            return api().assembly_place_text(context().host, entity.raw(), place.data(), place.size(),
                static_cast<std::uint32_t>(field), out, capacity);
        });
    }
    /// Sets how worn a part is, 0 to 1, and whether it has failed. Whether there is one.
    bool assembly_set_wear(Entity entity, std::string_view place, float wear, bool failed) {
        return has_assemblies() && api().assembly_set_wear(context().host, entity.raw(), place.data(),
            place.size(), wear, failed);
    }
    /// One of the numbers an assembly comes to, by its name. `nullopt` where it has none of it.
    [[nodiscard]] std::optional<AssemblyValue> assembly_value(Entity entity, std::string_view name) const {
        AckeeAssemblyValue out{};
        if (!has_assemblies() || !api().assembly_value(context().host, entity.raw(), name.data(),
            name.size(), &out)) {
            return std::nullopt;
        }
        return AssemblyValue{out.value, out.least, out.most, out.tunable != 0, out.tuned != 0};
    }
    /// How many numbers an assembly comes to.
    [[nodiscard]] std::uint32_t assembly_value_count(Entity entity) const {
        return has_assemblies() ? api().assembly_value_count(context().host, entity.raw()) : 0;
    }
    /// The name of one of an assembly's numbers, in the order of their names.
    [[nodiscard]] std::string assembly_value_name(Entity entity, std::uint32_t index) const {
        if (!has_assemblies()) {
            return {};
        }
        return all_text([&](char* out, std::size_t capacity) {
            return api().assembly_value_name(context().host, entity.raw(), index, out, capacity);
        });
    }
    /// The names of all the numbers an assembly comes to.
    [[nodiscard]] std::vector<std::string> assembly_values(Entity entity) const {
        std::vector<std::string> names;
        const std::uint32_t count = assembly_value_count(entity);
        for (std::uint32_t i = 0; i < count; ++i) {
            names.push_back(assembly_value_name(entity, i));
        }
        return names;
    }
    /// Tunes one of an assembly's numbers, within what its parts let it be. False where none of
    /// them does.
    bool assembly_tune(Entity entity, std::string_view name, float value) {
        return has_assemblies() && api().assembly_tune(context().host, entity.raw(), name.data(),
            name.size(), value);
    }
    /// Tunes one of an assembly's curves to points with rising x, within what its parts let it be.
    /// False where none of them does.
    bool assembly_tune_curve(Entity entity, std::string_view name, std::span<const Vec2> points) {
        std::vector<AckeeVec2> raw;
        raw.reserve(points.size());
        for (const Vec2& p : points) {
            raw.push_back(AckeeVec2{p.x, p.y});
        }
        return has_assemblies() && api().assembly_tune_curve(context().host, entity.raw(), name.data(),
            name.size(), raw.data(), static_cast<std::uint32_t>(raw.size()));
    }
    /// Gives a number or a curve back to the parts, or all of them for an empty name. Whether any
    /// was tuned.
    bool assembly_untune(Entity entity, std::string_view name) {
        return has_assemblies() && api().assembly_untune(context().host, entity.raw(), name.data(),
            name.size());
    }
    /// Holds an assembly against the limits in a `*.limits.ron` of the game's, or only against what
    /// it must be anyway for an empty path. What is wrong with it, each after its place; an error
    /// for no assembly and for limits that cannot be read.
    [[nodiscard]] ContentCheck assembly_validate(Entity entity, std::string_view limits = {}) const {
        if (!has_assemblies()) {
            return ContentCheck{{}, "this engine has no assemblies"};
        }
        return checked([&](char* out, std::size_t capacity) {
            return api().assembly_validate(context().host, entity.raw(), limits.data(), limits.size(), out,
                capacity);
        });
    }
    /// What an assembly would do, without a world: `count` points of a curve, 4096 at most, evenly
    /// from `from` to `to`. `what` is `engine.torque`, `engine.power`, `engine.boost`,
    /// `engine.knock` or `engine.fuel` by revolutions a minute; `vehicle.force`, `vehicle.drag`,
    /// `vehicle.down_front` or `vehicle.down_rear`, newtons by metres a second; or one of its own
    /// curves. None where it has none such.
    [[nodiscard]] std::vector<Vec2> assembly_sample(
        Entity entity, std::string_view what, const AssemblyInput& input, std::uint32_t count) const {
        if (!has_assemblies()) {
            return {};
        }
        const AckeeAssemblyInput raw{input.from, input.to, input.throttle, input.heat, input.air, input.gear};
        std::vector<AckeeVec2> points(std::min(count, std::uint32_t{ACKEE_ASSEMBLY_SAMPLES}));
        points.resize(api().assembly_sample(context().host, entity.raw(), what.data(), what.size(), &raw,
                                            points.data(), static_cast<std::uint32_t>(points.size())));
        std::vector<Vec2> out;
        out.reserve(points.size());
        for (const AckeeVec2& p : points) {
            out.push_back(Vec2{p.x, p.y});
        }
        return out;
    }
    /// An assembly as the text of a `*.assembly.ron`, or only what was tuned of it. Empty for none.
    [[nodiscard]] std::string assembly_export(Entity entity, bool tuning_only = false) const {
        if (!has_assemblies()) {
            return {};
        }
        return all_text([&](char* out, std::size_t capacity) {
            return api().assembly_export(context().host, entity.raw(),
                tuning_only ? ACKEE_ASSEMBLY_TUNING : ACKEE_ASSEMBLY_WHOLE, out, capacity);
        });
    }
    /// Builds on an entity what a text of `assembly_export` says. Tuning alone is given to what is
    /// on it. It is not held against any limits: `assembly_validate` is for that.
    bool assembly_import(Entity entity, std::string_view text) {
        return has_assemblies() && api().assembly_import(context().host, entity.raw(), text.data(),
            text.size());
    }
    /// Builds on an entity what a `*.assembly.ron` of the game's says. False, with the reason in
    /// the log, where the file cannot be used.
    bool assembly_load(Entity entity, std::string_view file) {
        return has_assemblies() && api().assembly_load(context().host, entity.raw(), file.data(),
            file.size());
    }
    /// Names what an assembly is: the same parts tuned the same give the same number, however worn
    /// they are. 0 for none.
    [[nodiscard]] std::uint64_t assembly_hash(Entity entity) const {
        return has_assemblies() ? api().assembly_hash(context().host, entity.raw()) : 0;
    }
    /// Paints an entity's mesh as a `*.livery.ron` of the game's says. False, with the reason in
    /// the log, where the file cannot be used.
    bool livery_load(Entity entity, std::string_view file) {
        return has_assemblies() && api().livery_load(context().host, entity.raw(), file.data(), file.size());
    }
    /// Sets what an entity's mesh is painted with under its layers.
    bool livery_set_paint(Entity entity, const Paint& paint) {
        const AckeePaint raw{abi_vec3(paint.color), paint.metallic, paint.roughness, paint.clearcoat};
        return has_assemblies() && api().livery_set_paint(context().host, entity.raw(), &raw);
    }
    /// Changes a layer of an entity's livery, or puts one over the others at the number after the
    /// last. `image` is a picture of the game's; a plain shape for an empty name.
    bool livery_layer_set(Entity entity, std::uint32_t index, const LiveryLayer& layer,
        std::string_view image = {}) {
        const AckeeLiveryLayer raw{abi_vec3(layer.at), abi_vec3(layer.rotation), abi_vec3(layer.size),
            layer.color.to_abi(), static_cast<std::uint32_t>(layer.way), layer.disc ? 1u : 0u};
        return has_assemblies() && api().livery_layer_set(context().host, entity.raw(), index, &raw,
            image.data(), image.size());
    }
    /// A layer of an entity's livery. `nullopt` where there is none.
    [[nodiscard]] std::optional<LiveryLayer> livery_layer(Entity entity, std::uint32_t index) const {
        AckeeLiveryLayer out{};
        if (!has_assemblies() || !api().livery_layer(context().host, entity.raw(), index, &out)) {
            return std::nullopt;
        }
        return LiveryLayer{Vec3{out.at.x, out.at.y, out.at.z}, Vec3{out.rotation.x, out.rotation.y,
            out.rotation.z}, Vec3{out.size.x, out.size.y, out.size.z}, Color{out.color.r, out.color.g,
            out.color.b, out.color.a}, static_cast<LayerWay>(out.way), out.disc != 0};
    }
    /// The picture of a layer.
    [[nodiscard]] std::string livery_layer_image(Entity entity, std::uint32_t index) const {
        if (!has_assemblies()) {
            return {};
        }
        return all_text([&](char* out, std::size_t capacity) {
            return api().livery_layer_image(context().host, entity.raw(), index, out, capacity);
        });
    }
    /// Takes a layer off. Whether there was one.
    bool livery_layer_remove(Entity entity, std::uint32_t index) {
        return has_assemblies() && api().livery_layer_remove(context().host, entity.raw(), index);
    }
    /// How many layers an entity's livery has.
    [[nodiscard]] std::uint32_t livery_layer_count(Entity entity) const {
        return has_assemblies() ? api().livery_layer_count(context().host, entity.raw()) : 0;
    }
    /// An entity's livery as the text of a `*.livery.ron`.
    [[nodiscard]] std::string livery_export(Entity entity) const {
        if (!has_assemblies()) {
            return {};
        }
        return all_text([&](char* out, std::size_t capacity) {
            return api().livery_export(context().host, entity.raw(), out, capacity);
        });
    }
    /// Paints an entity's mesh as a text of `livery_export` says.
    bool livery_import(Entity entity, std::string_view text) {
        return has_assemblies() && api().livery_import(context().host, entity.raw(), text.data(),
            text.size());
    }
    /// Gives an entity's mesh its own materials back. Whether it had a livery.
    bool livery_remove(Entity entity) {
        return has_assemblies() && api().livery_remove(context().host, entity.raw());
    }

    // ----- ABI 1.66: vehicle dynamics, driving lines, drivers and dents (ADR 0167) --------------
    //
    // The Rust SDK's calls, answer for answer; nothing on a host older than 1.66.

    [[nodiscard]] bool has_vehicle_dynamics() const { return api().abi_minor >= ACKEE_DYNAMICS_MINOR; }
    /// Sets what a vehicle is asked to do from the next physics step, clutch and gears too; it
    /// takes the place of `set_vehicle_input`. Whether it is a vehicle.
    bool vehicle_set_controls(Entity vehicle, const VehicleControls& controls) {
        const AckeeVehicleControls raw{controls.throttle, controls.brake, controls.steer,
                                       controls.handbrake, controls.clutch,
                                       controls.gear.value_or(ACKEE_GEAR_ANY)};
        return has_vehicle_dynamics() && api().vehicle_set_controls(context().host, vehicle.raw(), &raw);
    }
    /// Sets how many steps a vehicle with `dynamics` is solved in to each step of the physics: 1 to
    /// as many as make 1000 a second. Whether it is such a vehicle.
    bool vehicle_set_substeps(Entity vehicle, std::uint32_t substeps) {
        return has_vehicle_dynamics() && api().vehicle_set_substeps(context().host, vehicle.raw(), substeps);
    }
    /// Puts a new tyre from a `*.tyre.ron` on a wheel, or on all of them at `nullopt`; an ordinary
    /// one for an empty name. False, with the reason in the log, where the file cannot be used.
    bool vehicle_set_tyre(Entity vehicle, std::optional<std::uint32_t> wheel, std::string_view file) {
        return has_vehicle_dynamics() && api().vehicle_set_tyre(context().host, vehicle.raw(), wheel.value_or(ACKEE_ALL_WHEELS), file.data(), file.size());
    }
    /// A wheel's tyre and brake as the last physics step left them.
    [[nodiscard]] std::optional<VehicleTyre> vehicle_tyre(Entity vehicle, std::uint32_t wheel) const {
        AckeeVehicleTyre out{};
        if (!has_vehicle_dynamics() || !api().vehicle_tyre(context().host, vehicle.raw(), wheel, &out)) {
            return std::nullopt;
        }
        return VehicleTyre{out.tread, out.body, out.brake, out.pressure, out.cold_pressure, out.wear,
                           out.grip, out.load, out.along, out.across, out.slip, out.slip_angle, out.slide,
                           out.spin, out.harm};
    }
    /// Sets how warm, how worn and how hard blown up a wheel's tyre is, or all of them at
    /// `nullopt`.
    bool vehicle_tyre_set_condition(Entity vehicle, std::optional<std::uint32_t> wheel, const TyreCondition& condition) {
        const AckeeTyreCondition raw{condition.pressure, condition.tread, condition.body, condition.wear};
        return has_vehicle_dynamics() && api().vehicle_tyre_set_condition(context().host, vehicle.raw(), wheel.value_or(ACKEE_ALL_WHEELS), &raw);
    }
    /// The newton-metres that turn the steering wheel to the right, for whatever a player steers
    /// with. 0 for what is no vehicle with `dynamics`.
    [[nodiscard]] float vehicle_steering_force(Entity vehicle) const {
        return has_vehicle_dynamics() ? api().vehicle_steering_force(context().host, vehicle.raw()) : 0.0f;
    }
    /// Sets the angle of a wing or flap, by its number in the scene, in degrees and within its
    /// limits. Whether there is one.
    bool vehicle_set_aero_surface(Entity vehicle, std::uint32_t surface, float degrees) {
        return has_vehicle_dynamics() && api().vehicle_set_aero_surface(context().host, vehicle.raw(), surface, degrees);
    }
    /// Finds the quickest way along a route and gives it to an entity, which has the query term
    /// `DrivingLine` from then on. `points` are the middle of the route, the last joined to the
    /// first where `closed`. Whether they make one: two points or more, a little apart.
    bool driving_line_set(Entity entity, std::span<const RoutePoint> points, bool closed, const LinePace& pace = {}) {
        std::vector<AckeeRoutePoint> raw;
        raw.reserve(points.size());
        for (const RoutePoint& p : points) {
            raw.push_back(AckeeRoutePoint{abi_vec3(p.position), p.left, p.right, p.bank});
        }
        const AckeeLinePace how{pace.grip, pace.grip_by_speed, pace.accelerate, pace.brake, pace.top, pace.margin};
        return has_vehicle_dynamics() && api().driving_line_set(context().host, entity.raw(), raw.data(), static_cast<std::uint32_t>(raw.size()), closed, &how);
    }
    /// The place so many metres along an entity's driving line, round and round a closed one.
    [[nodiscard]] std::optional<LinePlace> driving_line_at(Entity line, float distance) const {
        AckeeLinePlace out{};
        if (!has_vehicle_dynamics() || !api().driving_line_at(context().host, line.raw(), distance, &out)) {
            return std::nullopt;
        }
        return LinePlace{Vec3{out.position.x, out.position.y, out.position.z}, Vec3{out.heading.x,
                         out.heading.y, out.heading.z}, out.distance, out.bend, out.speed, out.gains,
                         out.left, out.right};
    }
    /// How far along an entity's driving line a point is, and how far to its right. `near` is where
    /// it was last, so that a line that crosses itself is not mistaken.
    [[nodiscard]] std::optional<std::pair<float, float>> driving_line_nearest(Entity line, Vec3 point, std::optional<float> near = std::nullopt) const {
        AckeeLineNearest out{};
        if (!has_vehicle_dynamics() || !api().driving_line_nearest(context().host, line.raw(), abi_vec3(point), near.value_or(-1.0f), &out)) {
            return std::nullopt;
        }
        return std::pair{out.distance, out.offset};
    }
    /// Has somebody drive a vehicle along the driving line of `line` from the next physics step.
    /// The vehicle has the query term `DriverAgent` while they do. Whether both are there.
    bool driver_agent_set(Entity vehicle, Entity line, const DriverStyle& style = {}) {
        const AckeeDriverStyle raw{style.skill, style.aggression, style.mistakes, style.pace, style.seed};
        return has_vehicle_dynamics() && api().driver_agent_set(context().host, vehicle.raw(), line.raw(), &raw);
    }
    /// Takes the driver of a vehicle away, and lets go of the pedals. Whether it had one.
    bool driver_agent_remove(Entity vehicle) {
        return has_vehicle_dynamics() && api().driver_agent_remove(context().host, vehicle.raw());
    }
    /// Lets an entity be dented by what it hits; it has the query term `DeformableMesh` from then
    /// on. Its collider keeps its shape.
    bool deformable_set(Entity entity, const DeformableProfile& profile = {}) {
        const AckeeDeformableDesc raw{profile.harmless, profile.give, profile.radius, profile.deepest};
        return has_vehicle_dynamics() && api().deformable_set(context().host, entity.raw(), &raw);
    }
    /// Makes an entity below one that dents a part, which dents with it and comes off, or breaks.
    /// Whether it is below one.
    bool deformable_add_part(Entity entity, Entity part, const DeformPart& desc = {}) {
        const AckeeDeformPartDesc raw{desc.holds, desc.glass ? 1u : 0u, abi_vec3(desc.half_extents),
                                      desc.mass};
        return has_vehicle_dynamics() && api().deformable_add_part(context().host, entity.raw(), part.raw(), &raw);
    }
    /// Dents an entity at a place in the world, `push` metres its way, within `radius`.
    bool deform_dent(Entity entity, Vec3 at, Vec3 push, float radius) {
        return has_vehicle_dynamics() && api().deform_dent(context().host, entity.raw(), abi_vec3(at), abi_vec3(push), radius);
    }
    /// Takes an entity's dents out and puts back the parts that are still in the world. Whether it
    /// is one that dents.
    bool deform_repair(Entity entity) {
        return has_vehicle_dynamics() && api().deform_repair(context().host, entity.raw());
    }
    /// Takes a part off at once, as an impact would. Whether it was one that was on.
    bool deform_part_off(Entity part) {
        return has_vehicle_dynamics() && api().deform_part_off(context().host, part.raw());
    }

    // ----- ABI 1.65: networks of roads (ADR 0166) ----------------------------------------------
    //
    // The Rust SDK's calls, answer for answer; nothing on a host older than 1.65. What is asked of a
    // network is there whether its roads are built or not.

    [[nodiscard]] bool has_road_networks() const { return api().abi_minor >= ACKEE_ROAD_NETWORKS_MINOR; }
    /// Lays the network of roads in a `*.roads.ron` of the game's and answers its entity, which has
    /// the query term `RoadNetwork`; despawning it takes the network away. Its lanes are there at
    /// once. Its roads and junctions are built within `reach` metres of a streaming source, or all of
    /// them at 0. None where the file cannot be used, with the reason in the log.
    std::optional<Entity> road_network_load(std::string_view file, float reach = 0.0f) {
        if (!has_road_networks()) {
            return std::nullopt;
        }
        return built(api().road_network_load(context().host, file.data(), file.size(), reach));
    }
    /// A network's roads, in the file's order.
    [[nodiscard]] std::vector<NetworkRoad> road_network_roads(Entity network) const {
        if (!has_road_networks()) {
            return {};
        }
        const auto out = all_of<AckeeNetworkRoad>(256, [&](AckeeNetworkRoad* at, std::uint32_t room) {
            return api().road_network_roads(context().host, network.raw(), at, room);
        });
        std::vector<NetworkRoad> roads;
        roads.reserve(out.size());
        for (const AckeeNetworkRoad& r : out) {
            roads.push_back(NetworkRoad{r.id, r.from, r.to, r.map, r.length, r.width, built(r.road)});
        }
        return roads;
    }
    /// A network's nodes, in the file's order.
    [[nodiscard]] std::vector<NetworkNode> road_network_nodes(Entity network) const {
        if (!has_road_networks()) {
            return {};
        }
        const auto out = all_of<AckeeNetworkNode>(256, [&](AckeeNetworkNode* at, std::uint32_t room) {
            return api().road_network_nodes(context().host, network.raw(), at, room);
        });
        std::vector<NetworkNode> nodes;
        nodes.reserve(out.size());
        for (const AckeeNetworkNode& n : out) {
            nodes.push_back(NetworkNode{n.id, Vec3{n.position.x, n.position.y, n.position.z}, n.radius,
                                        n.roads, built(n.junction)});
        }
        return nodes;
    }
    /// The line of a road of a network, by the file's id, `offset` metres to the right of its middle
    /// on its surface, from its first node's end: what a map draws.
    [[nodiscard]] std::vector<Vec3> road_network_line(Entity network, std::uint32_t road,
                                                      float offset = 0.0f) const {
        if (!has_road_networks()) {
            return {};
        }
        const auto out = all_of<AckeeVec3>(128, [&](AckeeVec3* at, std::uint32_t room) {
            return api().road_network_line(context().host, network.raw(), road, offset, at, room);
        });
        std::vector<Vec3> line;
        line.reserve(out.size());
        for (const AckeeVec3& p : out) {
            line.push_back(Vec3{p.x, p.y, p.z});
        }
        return line;
    }
    /// The lanes of a road of a network, by the file's id: those from its first node to its second,
    /// then those back, each from the inside out.
    [[nodiscard]] std::vector<LaneId> road_network_lanes(Entity network, std::uint32_t road) const {
        if (!has_road_networks()) {
            return {};
        }
        return lane_ids(all_of<std::uint32_t>(16, [&](std::uint32_t* at, std::uint32_t room) {
            return api().road_network_lanes(context().host, network.raw(), road, at, room);
        }));
    }

    // ----- ABI 1.64: building tools and players' content (ADR 0165) ---------------------------
    //
    // The Rust SDK's calls, answer for answer; nothing on a host older than 1.64.

    [[nodiscard]] bool has_building() const { return api().abi_minor >= ACKEE_BUILDING_MINOR; }
    /// Where something would stand if it were put down where a ray meets a surface, and what stands
    /// against it. It puts nothing there. None where the ray meets nothing.
    [[nodiscard]] std::optional<Placement> place_cast(Vec3 origin, Vec3 direction,
                                                      const PlaceRules& rules = {}) const {
        if (!has_building()) {
            return std::nullopt;
        }
        const AckeePlaceRules raw{static_cast<std::uint32_t>(sizeof(AckeePlaceRules)),
                                  rules.align ? static_cast<std::uint32_t>(ACKEE_PLACE_ALIGN) : 0u,
                                  rules.exclude.raw(),
                                  rules.layers,
                                  rules.max_distance,
                                  abi_vec3(rules.grid),
                                  abi_vec3(rules.grid_origin),
                                  rules.yaw,
                                  rules.yaw_step,
                                  abi_vec3(rules.half_extents),
                                  rules.offset,
                                  rules.max_slope,
                                  rules.snap_radius,
                                  rules.snap_kinds};
        AckeePlacement out{};
        if (!api().place_cast(context().host, abi_vec3(origin), abi_vec3(direction), &raw, &out)) {
            return std::nullopt;
        }
        Placement placed;
        placed.transform = Transform::from_abi(out.transform);
        placed.normal = Vec3{out.normal.x, out.normal.y, out.normal.z};
        placed.slope = out.slope;
        placed.surface = Entity{out.surface};
        if ((out.flags & ACKEE_PLACED_ON_POINT) != 0) {
            placed.snapped = Entity{out.snapped};
            placed.snap_index = out.snap_index;
        }
        placed.on_grid = (out.flags & ACKEE_PLACED_ON_GRID) != 0;
        placed.blocked = (out.flags & ACKEE_PLACED_BLOCKED) != 0;
        placed.too_steep = (out.flags & ACKEE_PLACED_TOO_STEEP) != 0;
        placed.out_of_bounds = (out.flags & ACKEE_PLACED_OUT_OF_BOUNDS) != 0;
        return placed;
    }
    /// Gives an entity the points others snap to, in place of those it had; 64 at most.
    bool snap_points_set(Entity entity, std::span<const SnapPoint> points) {
        std::vector<AckeeSnapPoint> raw;
        raw.reserve(points.size());
        for (const SnapPoint& point : points) {
            raw.push_back(AckeeSnapPoint{abi_vec3(point.position), abi_vec3(point.direction), point.kinds});
        }
        return has_building() &&
               api().snap_points_set(context().host, entity.raw(), raw.data(), count(raw));
    }
    /// A smooth curve through points, as places `spacing` metres apart along it, its ends included; a
    /// closed one comes back to its first point without saying it again. What `road_build`,
    /// `lane_add` and the rest take. Nothing for fewer than 2 points apart.
    [[nodiscard]] std::vector<Vec3> curve_sample(std::span<const Vec3> points, float spacing,
                                                 bool closed = false) const {
        std::vector<AckeeVec3> raw;
        raw.reserve(points.size());
        for (const Vec3& p : points) {
            raw.push_back(abi_vec3(p));
        }
        const auto out = all_of<AckeeVec3>(256, [&](AckeeVec3* at, std::uint32_t room) {
            return api().curve_sample(context().host, raw.data(), count(raw), spacing, closed, at, room);
        });
        std::vector<Vec3> places;
        places.reserve(out.size());
        for (const AckeeVec3& p : out) {
            places.push_back(Vec3{p.x, p.y, p.z});
        }
        return places;
    }
    /// Places under a round brush on any surface, about `spacing` metres apart and spread by `seed`,
    /// each with the surface's entity and normal: where to paint, plant or put things. 4,096 at most.
    [[nodiscard]] std::vector<RayHit> surface_brush(Vec3 center, Vec3 normal, float radius, float spacing,
                                                    std::uint32_t seed = 0,
                                                    std::uint32_t layers = ACKEE_LAYERS_ALL) const {
        const auto out = all_of<AckeeRayHit>(256, [&](AckeeRayHit* at, std::uint32_t room) {
            return api().surface_brush(context().host, abi_vec3(center), abi_vec3(normal), radius,
                                       spacing, seed, layers, at, room);
        });
        std::vector<RayHit> hits;
        hits.reserve(out.size());
        for (const AckeeRayHit& hit : out) {
            hits.push_back(RayHit{Entity{hit.entity}, hit.distance,
                                  Vec3{hit.point.x, hit.point.y, hit.point.z},
                                  Vec3{hit.normal.x, hit.normal.y, hit.normal.z}});
        }
        return hits;
    }
    /// Makes an entity a gate, or changes the one it is. It notes each moving body that comes into
    /// its box, and raises `gate.Pass` with a `GatePass`.
    bool gate_set(Entity entity, const GateProfile& profile = {}) {
        const AckeeGateDesc desc{static_cast<std::uint32_t>(sizeof(AckeeGateDesc)),
                                 abi_vec3(profile.half_extents),
                                 profile.group,
                                 profile.order,
                                 profile.one_way ? static_cast<std::uint32_t>(ACKEE_GATE_ONE_WAY) : 0u,
                                 profile.layers};
        return has_building() && api().gate_set(context().host, entity.raw(), &desc);
    }
    /// Has an entity be a gate no more.
    bool gate_remove(Entity entity) {
        return has_building() && api().gate_remove(context().host, entity.raw());
    }
    /// How far an entity has come through a group of gates. None when it has passed none.
    [[nodiscard]] std::optional<GateProgress> gate_progress(Entity entity, std::uint32_t group = 0) const {
        AckeeGateProgress out{};
        if (!has_building() || !api().gate_progress(context().host, entity.raw(), group, &out)) {
            return std::nullopt;
        }
        const auto round = [&](float seconds) {
            return out.rounds > 0 ? std::optional{seconds} : std::nullopt;
        };
        return GateProgress{out.next,          out.passed,       out.rounds,
                            out.out_of_order,  out.round_started, out.last_seconds,
                            round(out.last_round), round(out.best_round)};
    }
    /// The entities that have passed gates of a group, the one that has come furthest first and the
    /// earlier first among equals.
    [[nodiscard]] std::vector<Entity> gate_standings(std::uint32_t group = 0) const {
        const auto out = all_of<AckeeEntity>(64, [&](AckeeEntity* at, std::uint32_t room) {
            return api().gate_standings(context().host, group, at, room);
        });
        std::vector<Entity> entities;
        entities.reserve(out.size());
        for (const AckeeEntity& entity : out) {
            entities.push_back(Entity{entity});
        }
        return entities;
    }
    /// Forgets an entity's passes through a group of gates, or everyone's for a null one. Whether
    /// there were any.
    bool gate_reset(Entity entity = {}, std::uint32_t group = 0) {
        return has_building() && api().gate_reset(context().host, entity.raw(), group);
    }
    /// Saves entities and what hangs from them as a package of the player's, in place of the one of
    /// that name: 1 to 64 of `a-z`, `0-9`, `-` and `_`, and not starting `workshop-`. Those made from
    /// a prefab are kept as that prefab with their changed properties. `data` is the game's own text
    /// to keep with it: roads, rules, a score to beat.
    bool content_save(std::string_view name, const ContentInfo& info, std::span<const Entity> entities,
                      std::string_view data = {}) {
        if (!has_building()) {
            return false;
        }
        const std::array<AckeeStr, 5> details{
            AckeeStr{info.title.data(), info.title.size()},
            AckeeStr{info.kind.data(), info.kind.size()},
            AckeeStr{info.version.data(), info.version.size()},
            AckeeStr{info.author.data(), info.author.size()},
            AckeeStr{info.description.data(), info.description.size()}};
        std::vector<AckeeEntity> raw;
        raw.reserve(entities.size());
        for (const Entity& entity : entities) {
            raw.push_back(entity.raw());
        }
        return api().content_save(context().host, name.data(), name.size(), details.data(),
                                  static_cast<std::uint32_t>(details.size()), data.data(), data.size(),
                                  raw.data(), count(raw));
    }
    /// The packages there are, the player's and those the Workshop installed.
    [[nodiscard]] std::vector<std::string> content_list() {
        std::vector<std::string> names;
        const std::uint32_t found = has_building() ? api().content_count(context().host) : 0u;
        for (std::uint32_t i = 0; i < found; ++i) {
            names.push_back(all_text([&](char* at, std::size_t room) {
                return api().content_name(context().host, i, at, room);
            }));
        }
        return names;
    }
    /// What a package says of itself. None when there is none, or it cannot be read.
    [[nodiscard]] std::optional<ContentInfo> content_info(std::string_view name) const {
        // A prefab it always names.
        if (content_field(name, ACKEE_CONTENT_PREFAB).empty()) {
            return std::nullopt;
        }
        return ContentInfo{content_field(name, ACKEE_CONTENT_TITLE), content_field(name, ACKEE_CONTENT_KIND),
                           content_field(name, ACKEE_CONTENT_VERSION),
                           content_field(name, ACKEE_CONTENT_AUTHOR),
                           content_field(name, ACKEE_CONTENT_DESCRIPTION)};
    }
    /// The text a package was saved with; empty for none.
    [[nodiscard]] std::string content_data(std::string_view name) const {
        return content_field(name, ACKEE_CONTENT_DATA);
    }
    /// 16 digits that are the same for the same files, to tell whether two players have the same. No
    /// proof against someone who sets out to make two alike.
    [[nodiscard]] std::string content_hash(std::string_view name) const {
        return content_field(name, ACKEE_CONTENT_HASH);
    }
    /// Everything wrong with a package by the rules in an asset of the game's, or only by what no
    /// package may do with an empty path.
    [[nodiscard]] ContentCheck content_validate(std::string_view name, std::string_view rules = {}) {
        if (!has_building()) {
            return ContentCheck{{}, "this engine has no packages"};
        }
        return checked([&](char* out, std::size_t capacity) {
            return api().content_validate(context().host, name.data(), name.size(), rules.data(),
                rules.size(),
                                          out, capacity);
        });
    }
    /// Checks a package and, where nothing is wrong, makes its files the game's. Answers the prefab to
    /// spawn.
    std::optional<std::string> content_use(std::string_view name, std::string_view rules = {}) {
        if (!has_building() || !api().content_use(context().host, name.data(), name.size(), rules.data(),
                                                  rules.size())) {
            return std::nullopt;
        }
        return content_field(name, ACKEE_CONTENT_PREFAB);
    }
    /// Takes a package's files away again. What was spawned from it stays.
    bool content_release(std::string_view name) {
        return has_building() && api().content_release(context().host, name.data(), name.size());
    }
    /// Deletes a package of the player's for good.
    bool content_delete(std::string_view name) {
        return has_building() && api().content_delete(context().host, name.data(), name.size());
    }
    /// Publishes a package of the player's to the store's Workshop, as a new item at 0 or a newer
    /// version of their own, with a note of what changed. Whether the store took it on:
    /// `workshop_status` says how it goes. Keep the item it ends with, to publish the next version.
    bool workshop_publish(std::string_view name, std::uint64_t item = 0,
                          Visibility visibility = Visibility::Public, std::string_view note = {}) {
        return has_building() && api().workshop_publish(context().host, name.data(), name.size(), item,
                                                        static_cast<std::uint32_t>(visibility),
                                                        note.data(), note.size());
    }
    /// How the last publishing goes. None without a Workshop.
    [[nodiscard]] std::optional<Publishing> workshop_status() const {
        AckeeWorkshopStatus out{};
        if (!has_building() || !api().workshop_status(context().host, &out)) {
            return std::nullopt;
        }
        return Publishing{out.state, out.item, out.bytes_sent, out.bytes};
    }
    /// Subscribes the player to an item, which the store then fetches and keeps up to date, or ends
    /// that.
    bool workshop_subscribe(std::uint64_t item, bool on = true) {
        return has_building() && api().workshop_subscribe(context().host, item, on);
    }
    /// The items the player subscribes to.
    [[nodiscard]] std::vector<WorkshopItem> workshop_items() const {
        const auto out = all_of<AckeeWorkshopItem>(64, [&](AckeeWorkshopItem* at, std::uint32_t room) {
            return api().workshop_items(context().host, at, room);
        });
        std::vector<WorkshopItem> items;
        items.reserve(out.size());
        for (const AckeeWorkshopItem& item : out) {
            items.push_back(WorkshopItem{item.item, (item.flags & ACKEE_WORKSHOP_INSTALLED) != 0,
                                         (item.flags & ACKEE_WORKSHOP_FETCHING) != 0});
        }
        return items;
    }
    /// Opens an item's page in the store's overlay, or the game's whole Workshop at 0, where the
    /// player finds, rates and reports items.
    bool workshop_open(std::uint64_t item = 0) {
        return has_building() && api().workshop_open(context().host, item);
    }

    // ----- ABI 1.63: lanes and the traffic on them (ADR 0164) ---------------------------------
    //
    // The Rust SDK's calls, answer for answer; nothing on a host older than 1.63.

    [[nodiscard]] bool has_traffic() const { return api().abi_minor >= ACKEE_TRAFFIC_MINOR; }
    /// Adds a one-way lane through `points`, in the order they are driven. None for fewer than 2
    /// points apart or more than 4,096, and no width, speed or kinds.
    std::optional<LaneId> lane_add(std::span<const Vec3> points, const LaneProfile& profile = {}) {
        if (!has_traffic()) {
            return std::nullopt;
        }
        std::vector<AckeeVec3> raw;
        raw.reserve(points.size());
        for (const Vec3& p : points) {
            raw.push_back(AckeeVec3{p.x, p.y, p.z});
        }
        const AckeeLaneDesc desc{static_cast<std::uint32_t>(sizeof(AckeeLaneDesc)), profile.kinds,
                                 profile.width, profile.speed, profile.priority};
        return some_lane(api().lane_add(context().host, raw.data(), count(raw), &desc));
    }
    /// Lays lanes along a road of `road_build` and answers them: first those that go the way the
    /// road was built, from its middle outwards, then those that come back. They go with the road.
    std::vector<LaneId> lanes_from_road(Entity road, const RoadLanes& lanes = {}) {
        if (!has_traffic()) {
            return {};
        }
        const AckeeRoadLanes desc{static_cast<std::uint32_t>(sizeof(AckeeRoadLanes)),
                                  lanes.keep_left ? static_cast<std::uint32_t>(ACKEE_LANES_KEEP_LEFT) : 0u,
                                  lanes.lane.kinds,
                                  lanes.forward,
                                  lanes.backward,
                                  lanes.lane.width,
                                  lanes.median,
                                  lanes.lane.speed,
                                  lanes.lane.priority};
        std::array<std::uint32_t, 16> out{};
        const std::uint32_t laid = api().lanes_from_road(context().host, road.raw(), &desc, out.data(),
                                                         static_cast<std::uint32_t>(out.size()));
        return lane_ids(std::span{out}.first(std::min<std::size_t>(laid, out.size())));
    }
    /// Connects the lanes that end at a junction of `road_junction_build` with those that leave it,
    /// none back into the road it came by, and answers how many ways were laid. They are driven at
    /// `speed`, and go with the junction.
    std::uint32_t lanes_join(Entity junction, float speed = 8.0f) {
        return has_traffic() ? api().lanes_join(context().host, junction.raw(), speed) : 0u;
    }
    /// Lets drivers go from the end of one lane into another, over a curved way laid between them
    /// where they are apart. Where ways cross, drivers take turns, the greater `priority` first.
    /// Answers the lane driven after `from`.
    std::optional<LaneId> lane_connect(LaneId from, LaneId to, float speed = 8.0f,
                                       std::int32_t priority = 0) {
        if (!has_traffic()) {
            return std::nullopt;
        }
        return some_lane(api().lane_connect(context().host, from.id, to.id, speed, priority));
    }
    /// Lets drivers change between two lanes that go the same way side by side.
    bool lanes_beside(LaneId a, LaneId b) {
        return has_traffic() && api().lanes_beside(context().host, a.id, b.id);
    }
    /// Takes a lane away, with the ways over junctions that led into and out of it.
    bool lane_remove(LaneId lane) {
        return has_traffic() && api().lane_remove(context().host, lane.id);
    }
    /// Opens a lane, or closes it to drivers not yet on it: a red light, a barrier, works.
    bool lane_set_open(LaneId lane, bool open) {
        return has_traffic() && api().lane_set_open(context().host, lane.id, open);
    }
    /// Sets the speed drivers keep to on a lane, in metres a second.
    bool lane_set_speed(LaneId lane, float speed) {
        return has_traffic() && api().lane_set_speed(context().host, lane.id, speed);
    }
    /// What a lane is like `distance` metres from its start. None once it has gone.
    [[nodiscard]] std::optional<LaneState> lane_state(LaneId lane, float distance = 0.0f) const {
        AckeeLaneState out{};
        if (!has_traffic() || !api().lane_state(context().host, lane.id, distance, &out)) {
            return std::nullopt;
        }
        return LaneState{{out.position.x, out.position.y, out.position.z},
                         {out.heading.x, out.heading.y, out.heading.z},
                         out.length,
                         out.width,
                         out.speed,
                         out.busy,
                         out.kinds,
                         (out.flags & ACKEE_LANE_OPEN) != 0,
                         (out.flags & ACKEE_LANE_CONNECTOR) != 0};
    }
    /// The place nearest `position` within `reach` metres on a lane any of `kinds` may use, and that
    /// goes roughly along `heading`, where one is given.
    [[nodiscard]] std::optional<LanePlace> lane_nearest(Vec3 position, std::optional<Vec3> heading,
                                                        float reach, std::uint32_t kinds = 1) const {
        const Vec3 way = heading.value_or(Vec3{});
        AckeeLanePlace out{};
        if (!has_traffic() ||
            !api().lane_nearest(context().host, AckeeVec3{position.x, position.y, position.z},
                                AckeeVec3{way.x, way.y, way.z}, reach, kinds, &out)) {
            return std::nullopt;
        }
        return LanePlace{LaneId{out.lane}, out.distance};
    }
    /// The quickest way from one place to another for any of `kinds`, round lanes that are full.
    [[nodiscard]] std::optional<Route> route_find(LanePlace from, LanePlace to,
                                                  std::uint32_t kinds = 1) const {
        if (!has_traffic()) {
            return std::nullopt;
        }
        std::vector<std::uint32_t> out(64);
        Route route;
        // Once more where the first guess at its length was short.
        for (int i = 0; i < 2; ++i) {
            const std::uint32_t found =
                api().route_find(context().host, raw_place(from), raw_place(to), kinds, out.data(),
                                 static_cast<std::uint32_t>(out.size()), &route.seconds);
            const bool all = found <= out.size();
            out.resize(found);
            if (all) {
                break;
            }
        }
        if (out.empty()) {
            return std::nullopt;
        }
        route.lanes = lane_ids(out);
        return route;
    }
    /// Has an entity without a parent drive along the lanes from `place`. It wanders until it is sent
    /// somewhere. One that drives already is put there.
    bool traffic_driver_add(Entity entity, LanePlace place, const DriverProfile& profile = {}) {
        const AckeeTrafficDriverDesc desc{
            static_cast<std::uint32_t>(sizeof(AckeeTrafficDriverDesc)),
            profile.pulls_over ? static_cast<std::uint32_t>(ACKEE_TRAFFIC_PULL_OVER) : 0u,
            profile.kinds,
            profile.seed,
            profile.length,
            profile.height,
            profile.pace,
            profile.acceleration,
            profile.braking,
            profile.headway,
            profile.gap};
        return has_traffic() &&
               api().traffic_driver_add(context().host, entity.raw(), raw_place(place), &desc);
    }
    /// Takes an entity out of the traffic and leaves it where it is.
    bool traffic_driver_remove(Entity entity) {
        return has_traffic() && api().traffic_driver_remove(context().host, entity.raw());
    }
    /// Sends a driver to a place by the quickest way, off any timetable; to nowhere in particular
    /// with none.
    bool traffic_driver_go(Entity entity, std::optional<LanePlace> place) {
        return has_traffic() && api().traffic_driver_go(context().host, entity.raw(),
                                                        raw_place(place.value_or(LanePlace{})));
    }
    /// Makes a timetable: places called at one after another, round and round. Drivers leave a stop
    /// at least `headway` seconds after the one before them.
    std::optional<Timetable> timetable_add(std::span<const TrafficStop> stops, float headway = 0.0f) {
        if (!has_traffic()) {
            return std::nullopt;
        }
        std::vector<AckeeTrafficStop> raw;
        raw.reserve(stops.size());
        for (const TrafficStop& stop : stops) {
            raw.push_back(AckeeTrafficStop{raw_place(stop.place), stop.dwell});
        }
        const std::uint32_t made = api().timetable_add(context().host, raw.data(), count(raw), headway);
        return made == 0 ? std::nullopt : std::optional{Timetable{made}};
    }
    /// Has a driver keep a timetable from the stop `first` on, counted from 0. It has the
    /// `ScheduledRoute` query term from then on.
    bool traffic_driver_keep(Entity entity, Timetable table, std::uint32_t first = 0) {
        return has_traffic() &&
               api().traffic_driver_keep(context().host, entity.raw(), table.number, first);
    }
    /// Has drivers that are vehicles moved by the physics within `reach` metres of an active camera;
    /// none at 0, as it starts.
    bool traffic_set_physics(float reach) {
        return has_traffic() && api().traffic_set_physics(context().host, reach);
    }

    [[nodiscard]] bool has_rules() const { return api().abi_minor >= ACKEE_RULES_MINOR; }
    /// What the rule `name` (`"physics"`, `"water"`, `"my_game.steer"`) is doing.
    [[nodiscard]] RuleState rule_state(std::string_view name) const {
        if (!has_rules()) {
            return RuleState::Unknown;
        }
        return static_cast<RuleState>(api().rule_state(context().host, name.data(), name.size()));
    }
    /// The stage the rule `name` runs in (an `ACKEE_STAGE_*` constant), or -1.
    [[nodiscard]] int rule_stage(std::string_view name) const {
        if (!has_rules()) {
            return ACKEE_RULE_UNKNOWN;
        }
        return api().rule_stage(context().host, name.data(), name.size());
    }
    /// Switches the rule `name` on or off from the next stage on. False for an unknown name, for
    /// switching on a rule a module system replaces, and on an older host.
    bool set_rule_enabled(std::string_view name, bool enabled) {
        if (!has_rules()) {
            return false;
        }
        return api().rule_set_enabled(context().host, name.data(), name.size(), enabled);
    }
    /// Every rule's name, in the schedule's order (stage by stage).
    [[nodiscard]] std::vector<std::string> rules() const {
        std::vector<std::string> names;
        if (!has_rules()) {
            return names;
        }
        const std::uint32_t count = api().rule_count(context().host);
        names.reserve(count);
        for (std::uint32_t i = 0; i < count; ++i) {
            std::string name(api().rule_name(context().host, i, nullptr, 0), '\0');
            api().rule_name(context().host, i, name.data(), name.size());
            names.push_back(std::move(name));
        }
        return names;
    }

    /// Whether the host has the ABI 1.57 engine components and their schemas (ADR 0157).
    [[nodiscard]] bool has_engine_data() const { return api().abi_minor >= ACKEE_ENGINE_DATA_MINOR; }
    /// The names of every engine component a query can name.
    [[nodiscard]] std::vector<std::string> engine_components() const {
        std::vector<std::string> names;
        if (!has_engine_data()) {
            return names;
        }
        const std::uint32_t count = api().engine_component_count(context().host);
        names.reserve(count);
        for (std::uint32_t i = 0; i < count; ++i) {
            std::string name(api().engine_component_name(context().host, i, nullptr, 0), '\0');
            api().engine_component_name(context().host, i, name.data(), name.size());
            names.push_back(std::move(name));
        }
        return names;
    }
    /// One field of an engine component's schema.
    struct ComponentField {
        std::string name;
        /// An `ACKEE_PROPERTY_*` constant.
        std::uint32_t type = 0;
        std::uint32_t offset = 0;
    };
    /// The fields of the engine component `name`, empty for no such component.
    [[nodiscard]] std::vector<ComponentField> component_fields(std::string_view name) const {
        std::vector<ComponentField> fields;
        AckeeComponentSchema schema{};
        if (!has_engine_data() ||
            !api().component_schema(context().host, name.data(), name.size(), &schema)) {
            return fields;
        }
        for (std::uint32_t i = 0; i < schema.field_count; ++i) {
            AckeeComponentField field{};
            const std::size_t length = api().component_field(context().host, name.data(), name.size(), i,
                                                             &field, nullptr, 0);
            std::string text(length, '\0');
            api().component_field(context().host, name.data(), name.size(), i, nullptr, text.data(),
                                  text.size());
            fields.push_back({std::move(text), field.type_, field.offset});
        }
        return fields;
    }

    [[nodiscard]] bool has_preload() const { return api().abi_minor >= ACKEE_PRELOAD_MINOR; }
    /// Asks the engine to preload each of `paths` (relative to the asset directory) on its I/O
    /// workers. Returns how many it took; a path already asked for counts.
    std::uint32_t preload(std::span<const std::string_view> paths) {
        if (!has_preload()) {
            return 0;
        }
        std::uint32_t taken = 0;
        for (const std::string_view path : paths) {
            taken += api().asset_preload(context().host, path.data(), path.size()) == ACKEE_OK ? 1u : 0u;
        }
        return taken;
    }
    std::uint32_t preload(std::initializer_list<std::string_view> paths) {
        return preload(std::span<const std::string_view>(paths.begin(), paths.size()));
    }
    /// How far a preload of `path` got.
    [[nodiscard]] AssetState asset_state(std::string_view path) const {
        if (!has_preload()) {
            return AssetState::None;
        }
        switch (api().asset_state(context().host, path.data(), path.size())) {
        case ACKEE_ASSET_LOADING:
            return AssetState::Loading;
        case ACKEE_ASSET_READY:
            return AssetState::Ready;
        case ACKEE_ASSET_FAILED:
            return AssetState::Failed;
        default:
            return AssetState::None;
        }
    }
    /// How much of a list of preloads is over (ready or failed), from 0 to 1, for a loading
    /// screen's bar. 1 for an empty list.
    [[nodiscard]] float preload_progress(std::span<const std::string_view> paths) const {
        if (paths.empty()) {
            return 1.0f;
        }
        std::uint32_t done = 0;
        for (const std::string_view path : paths) {
            done += asset_done(asset_state(path)) ? 1u : 0u;
        }
        return static_cast<float>(done) / static_cast<float>(static_cast<std::uint32_t>(paths.size()));
    }
    [[nodiscard]] float preload_progress(std::initializer_list<std::string_view> paths) const {
        return preload_progress(std::span<const std::string_view>(paths.begin(), paths.size()));
    }

    // ----- ABI 1.17: gamepads -----------------------------------------------------------------
    //
    // Every pad is read through one layout, named by position (`PadButton::South` is A on an
    // Xbox pad, cross on a PlayStation one). On a host older than 1.17 every call answers as if
    // no pad were connected, since its table has none of them.

    [[nodiscard]] bool has_pads() const { return api().abi_minor >= ACKEE_GAMEPAD_MINOR; }
    /// How many pads are connected.
    [[nodiscard]] std::uint32_t pad_count() const {
        return has_pads() ? api().pad_count(context().host) : 0;
    }
    /// Is the pad connected? For `Pad::player()`: is there a pad at all.
    [[nodiscard]] bool pad_connected(Pad pad = Pad::player()) const {
        return has_pads() && api().pad_connected(context().host, pad.raw());
    }
    /// Is the button held?
    [[nodiscard]] bool pad_down(PadButton button, Pad pad = Pad::player()) const {
        return has_pads() &&
               api().pad_button_down(context().host, pad.raw(), static_cast<std::uint32_t>(button));
    }
    /// Was the button pressed this frame? A tap between two frames still counts.
    [[nodiscard]] bool pad_pressed(PadButton button, Pad pad = Pad::player()) const {
        return has_pads() && api().pad_button_pressed(context().host, pad.raw(),
                                                      static_cast<std::uint32_t>(button));
    }
    /// Was the button released this frame?
    [[nodiscard]] bool pad_released(PadButton button, Pad pad = Pad::player()) const {
        return has_pads() && api().pad_button_released(context().host, pad.raw(),
                                                       static_cast<std::uint32_t>(button));
    }
    /// An axis with the deadzones applied (zero without a pad).
    [[nodiscard]] float pad_axis(PadAxis axis, Pad pad = Pad::player()) const {
        return has_pads()
                   ? api().pad_axis(context().host, pad.raw(), static_cast<std::uint32_t>(axis))
                   : 0.0f;
    }
    /// A stick as a vector: the radial deadzone applied, length 0 to 1, up and right positive,
    /// and no response curve, so that a game shapes its own look and aim.
    [[nodiscard]] Vec2 pad_stick(PadStick stick, Pad pad = Pad::player()) const {
        AckeeVec2 out{};
        if (has_pads()) {
            api().pad_stick(context().host, pad.raw(), static_cast<std::uint32_t>(stick), &out);
        }
        return Vec2{out.x, out.y};
    }
    /// Whose labels the pad's buttons carry; nothing without a pad.
    [[nodiscard]] std::optional<PadFamily> pad_family(Pad pad = Pad::player()) const {
        if (!has_pads()) {
            return std::nullopt;
        }
        const std::uint32_t family = api().pad_family(context().host, pad.raw());
        if (family < ACKEE_PAD_FAMILY_GENERIC || family > ACKEE_PAD_FAMILY_STEAM) {
            return std::nullopt;
        }
        return static_cast<PadFamily>(family);
    }
    /// Rumbles the pad: the heavy, low-frequency motor and the light, high-frequency one from
    /// 0 to 1 for `seconds`. Replaces what it was doing; zeroes stop it. False when there is no
    /// such pad. A pad without motors, a replay and a headless run accept it and feel nothing.
    bool rumble(float strong, float weak, float seconds, Pad pad = Pad::player()) {
        return has_pads() && api().pad_rumble(context().host, pad.raw(), strong, weak, seconds);
    }
    /// Sets the deadzones every pad is read with: the sticks' radial deadzone (default 0.15)
    /// and how far a trigger is pulled to count as a button (default 0.3).
    void set_pad_deadzones(float stick_deadzone, float trigger_threshold) {
        if (has_pads()) {
            api().pad_set_deadzones(context().host, stick_deadzone, trigger_threshold);
        }
    }
    /// What the player last touched, for switching button prompts.
    [[nodiscard]] InputDevice last_input_device() const {
        if (!has_pads()) {
            return InputDevice::KeyboardMouse;
        }
        return api().last_input_device(context().host) == ACKEE_INPUT_DEVICE_GAMEPAD
                   ? InputDevice::Gamepad
                   : InputDevice::KeyboardMouse;
    }
    /// How far the mouse wheel turned this frame, in lines (notches): `y` positive for the wheel
    /// turned away from the player, `x` positive for right. A touchpad's pixel scrolling comes as
    /// fractions of a line. Zero on a host older than 1.17.
    [[nodiscard]] Vec2 mouse_wheel() const {
        AckeeVec2 out{};
        if (has_pads()) {
            api().mouse_wheel(context().host, &out);
        }
        return Vec2{out.x, out.y};
    }
    /// The names of what the project's input map binds an action or axis to on a device, in the
    /// map's order, for button prompts: key codes (`Space`, `KeyE`), mouse buttons
    /// (`MouseLeft`), pad buttons (`PadSouth`), pad axis directions (`PadRightTrigger`,
    /// `PadLeftStickUp`) and sticks (`PadLeftStick`).
    [[nodiscard]] std::vector<std::string> binding_names(std::string_view name,
                                                         InputDevice device) const {
        std::vector<std::string> names;
        if (!has_pads()) {
            return names;
        }
        for (std::uint32_t index = 0;; ++index) {
            std::string text(64, '\0');
            std::size_t length =
                api().input_binding_name(context().host, name.data(), name.size(),
                                         static_cast<std::uint32_t>(device), index, text.data(),
                                         text.size());
            if (length == 0) {
                break;
            }
            if (length > text.size()) {
                text.resize(length);
                length = api().input_binding_name(context().host, name.data(), name.size(),
                                                  static_cast<std::uint32_t>(device), index,
                                                  text.data(), text.size());
            }
            text.resize(length);
            names.push_back(std::move(text));
        }
        return names;
    }

    // ----- ABI 1.14: characters ---------------------------------------------------------------
    //
    // Animation graphs, rigs, sockets, blendshapes, faces and variants. All of it is simulation
    // rather than drawing, so a `--simulate` run does what a windowed one does, and every one of
    // these has the same name and behaviour in the Rust SDK.
    //
    // A host older than ABI 1.14 has none of these calls in its table, and reading a function
    // pointer that is not there would be undefined: each one asks `has_characters()` first and
    // answers false or nothing, so a module built against a newer SDK than its engine degrades
    // instead of crashing.

    /// Whether the host is new enough for the calls below.
    [[nodiscard]] bool has_characters() const { return api().abi_minor >= ACKEE_CHARACTERS_MINOR; }

    /// Sets one parameter of the entity's animation graph, by the name the graph gives it:
    /// `set_animation_parameter(e, "Speed", 3.2f)`. False for an entity with no graph, a name
    /// the graph has not got, and a value of the wrong type for that parameter.
    bool set_animation_parameter(Entity e, std::string_view name, AnimationParameter value) {
        if (!has_characters()) {
            return false;
        }
        const AckeeValue raw = value.raw();
        return api().animation_set_parameter(context().host, e.raw(), name.data(), name.size(), &raw) == ACKEE_OK;
    }
    /// One parameter of the entity's animation graph. Nothing for an entity with no graph and a
    /// name the graph has not got.
    [[nodiscard]] std::optional<AnimationParameter> animation_parameter(Entity e, std::string_view name) const {
        if (!has_characters()) {
            return std::nullopt;
        }
        AckeeValue out{};
        if (api().animation_get_parameter(context().host, e.raw(), name.data(), name.size(), &out) != ACKEE_OK) {
            return std::nullopt;
        }
        return AnimationParameter{out};
    }
    /// Swaps the animation graph the entity plays, keeping the clips it can play. Parameters
    /// start at the new graph's defaults. False for an entity with no graph, and for a file that
    /// will not load or compile (which is logged).
    bool play_animation_graph(Entity e, std::string_view path) {
        if (!has_characters()) {
            return false;
        }
        return api().animation_play_graph(context().host, e.raw(), path.data(), path.size()) == ACKEE_OK;
    }
    /// The state a machine of the entity's animation graph is in, by the name the graph gives the
    /// machine. Nothing for an entity with no graph, a machine the graph has not got, and a
    /// machine no tick has reached yet.
    [[nodiscard]] std::optional<std::string> animation_state(Entity e, std::string_view machine) const {
        if (!has_characters()) {
            return std::nullopt;
        }
        const std::size_t length =
            api().animation_state(context().host, e.raw(), machine.data(), machine.size(), nullptr, 0);
        if (length == 0) {
            return std::nullopt;
        }
        std::string state(length, '\0');
        api().animation_state(context().host, e.raw(), machine.data(), machine.size(), state.data(), length);
        return state;
    }
    /// The clip events the entity's animation graph fired during its most recent evaluation, in
    /// the order they fired. Empty for an entity with no graph.
    ///
    /// They are polled rather than delivered to a callback, so that every language and every run
    /// sees the same footsteps in the same order. They stand until that entity's graph is
    /// evaluated again - one fixed step - and reading them takes nothing away from anything else
    /// that reads them, so a component may poll from `on_fixed_tick` or from `on_tick` and will
    /// see each event exactly once either way. Gameplay's fixed tick runs before the animation
    /// graphs of the same step, so `on_fixed_tick` sees the previous step's events.
    [[nodiscard]] std::vector<AnimationEvent> animation_events(Entity e) const {
        std::vector<AnimationEvent> events;
        if (!has_characters()) {
            return events;
        }
        const std::uint32_t count = api().animation_event_count(context().host, e.raw());
        events.reserve(count);
        for (std::uint32_t index = 0; index < count; ++index) {
            if (std::optional<AnimationEvent> event = animation_event(e, index)) {
                events.push_back(std::move(*event));
            }
        }
        return events;
    }
    /// Whether the entity's graph fired an event of this name in its most recent evaluation - what
    /// a footstep handler asks when it does not care which clip the step came from.
    [[nodiscard]] bool animation_event_fired(Entity e, std::string_view name) const {
        if (!has_characters()) {
            return false;
        }
        const std::uint32_t count = api().animation_event_count(context().host, e.raw());
        for (std::uint32_t index = 0; index < count; ++index) {
            const std::optional<AnimationEvent> event = animation_event(e, index);
            if (event && event->name == name) {
                return true;
            }
        }
        return false;
    }
    /// Points a chain of the entity's rig at a world-space position, and at a rotation where one
    /// is given. `weight` is how much of the way there the chain goes; zero releases it.
    ///
    /// The target is held in world space, so a character walking past a handle keeps reaching for
    /// the handle. False for an entity with no rig and a chain the rig has not got.
    bool ik_target(Entity e, std::string_view chain, Vec3 position, std::optional<Quat> rotation, float weight) {
        if (!has_characters()) {
            return false;
        }
        const AckeeVec3 raw_position{position.x, position.y, position.z};
        const AckeeQuat raw_rotation =
            rotation ? AckeeQuat{rotation->x, rotation->y, rotation->z, rotation->w} : AckeeQuat{};
        return api().ik_set_target(context().host, e.raw(), chain.data(), chain.size(), &raw_position,
                                   rotation ? &raw_rotation : nullptr, weight) == ACKEE_OK;
    }
    /// Releases a chain, so the animation alone decides where it is again.
    bool clear_ik_target(Entity e, std::string_view chain) {
        if (!has_characters()) {
            return false;
        }
        return api().ik_clear_target(context().host, e.raw(), chain.data(), chain.size()) == ACKEE_OK;
    }
    /// Puts a chain's end on another entity's socket - a hand on the grip of a rifle another
    /// character is holding - and keeps it there as both move. The socket is resolved every step,
    /// so the two need not spawn in any particular order.
    bool ik_target_socket(Entity e, std::string_view chain, Entity other, std::string_view socket, float weight) {
        if (!has_characters()) {
            return false;
        }
        return api().ik_set_target_socket(context().host, e.raw(), chain.data(), chain.size(), other.raw(),
                                          socket.data(), socket.size(), weight) == ACKEE_OK;
    }
    /// Turns a look-at chain of the entity's rig towards a world-space point, by `weight` of the
    /// way and within the chain's own limits.
    bool look_at(Entity e, std::string_view chain, Vec3 target, float weight) {
        if (!has_characters()) {
            return false;
        }
        const AckeeVec3 raw{target.x, target.y, target.z};
        return api().look_at(context().host, e.raw(), chain.data(), chain.size(), &raw, weight) == ACKEE_OK;
    }
    /// Stops a look-at chain looking. False only for an entity with no rig.
    bool clear_look_at(Entity e, std::string_view chain) {
        if (!has_characters()) {
            return false;
        }
        return api().look_at_clear(context().host, e.raw(), chain.data(), chain.size()) == ACKEE_OK;
    }
    /// Turns foot placement on or off: the feet follow the ground under them rather than the
    /// clip's flat floor. False for an entity with no rig.
    bool set_foot_placement(Entity e, bool enabled) {
        if (!has_characters()) {
            return false;
        }
        return api().foot_placement_set(context().host, e.raw(), enabled) == ACKEE_OK;
    }
    /// Whether the engine has the per-foot switches (ABI 1.24).
    [[nodiscard]] bool has_foot_features() const { return api().abi_minor >= ACKEE_FOOT_FEATURES_MINOR; }
    /// Turns foot locking, toe roll or stride warping on or off for the foot on the leg `foot`
    /// names ("left_leg"), or for every foot when `foot` is empty. The rest of each setting stays
    /// as the rig file has it, and all three act while foot placement is on. False, changing
    /// nothing, for an entity with no rig, a foot it has not got, and toe roll on a foot without
    /// toes (for every foot, only where no foot has them), and on an engine older than 1.24.
    bool set_foot_features(Entity e, std::string_view foot, FootFeatures features, bool enabled) {
        if (!has_foot_features()) {
            return false;
        }
        return api().foot_features_set(context().host, e.raw(), foot.data(), foot.size(), features.bits,
                                       enabled) == ACKEE_OK;
    }
    /// What the foot on the leg `foot` names is doing: pinned or not and where, how far it rolled
    /// onto its ball, its stride ratio and its features. Empty for an entity with no rig, a foot
    /// it has not got, and on an engine older than 1.24.
    [[nodiscard]] std::optional<FootState> foot_state(Entity e, std::string_view foot) const {
        if (!has_foot_features()) {
            return std::nullopt;
        }
        AckeeFootState out{};
        if (api().foot_state(context().host, e.raw(), foot.data(), foot.size(), &out) != ACKEE_OK) {
            return std::nullopt;
        }
        return FootState{out.locked, {out.pinned_at.x, out.pinned_at.y, out.pinned_at.z}, out.toe_roll,
                         out.stride_ratio, FootFeatures{out.features}};
    }
    /// Where one of the entity's sockets is in world space, from the pose after everything that
    /// changes it. The name is a joint of the skeleton or a socket the character file names: what
    /// to ask before spawning a muzzle flash or parenting a torch.
    [[nodiscard]] std::optional<SocketTransform> socket_transform(Entity e, std::string_view name) const {
        if (!has_characters()) {
            return std::nullopt;
        }
        AckeeVec3 position{};
        AckeeQuat rotation{0.0f, 0.0f, 0.0f, 1.0f};
        if (api().socket_transform(context().host, e.raw(), name.data(), name.size(), &position, &rotation) !=
            ACKEE_OK) {
            return std::nullopt;
        }
        return SocketTransform{{position.x, position.y, position.z}, {rotation.x, rotation.y, rotation.z, rotation.w}};
    }
    /// Holds one of the model's blendshapes at `weight`, by the target's own name. The weight is
    /// kept on a manual layer written after the animation, so it holds even for a target a clip or
    /// a facial performance also drives; a negative weight gives the target back to them.
    bool set_morph_weight(Entity e, std::string_view name, float weight) {
        if (!has_characters()) {
            return false;
        }
        return api().morph_set_weight(context().host, e.raw(), name.data(), name.size(), weight) == ACKEE_OK;
    }
    /// The weight a blendshape is at after the last step, whatever set it. Zero for an entity with
    /// no blendshapes and a target the model has not got.
    [[nodiscard]] float morph_weight(Entity e, std::string_view name) const {
        if (!has_characters()) {
            return 0.0f;
        }
        return api().morph_get_weight(context().host, e.raw(), name.data(), name.size());
    }
    /// Holds one ARKit shape of the entity's face at `weight`, over whatever is playing. A
    /// negative weight releases it. False for an entity with no face, and for a name that is not
    /// one of the fifty-two ARKit shapes.
    bool set_face_weight(Entity e, std::string_view name, float weight) {
        if (!has_characters()) {
            return false;
        }
        return api().face_set_weight(context().host, e.raw(), name.data(), name.size(), weight) == ACKEE_OK;
    }
    /// Plays a `*.facecap.ron` on the entity's face from its start. False for an entity with no
    /// face, and for a file that will not load (which is logged).
    bool play_face_performance(Entity e, std::string_view path, bool looping = false) {
        if (!has_characters()) {
            return false;
        }
        return api().face_play_performance(context().host, e.raw(), path.data(), path.size(), looping) == ACKEE_OK;
    }
    /// Stops whatever the face is playing; it falls back to blinking.
    bool stop_face(Entity e) {
        if (!has_characters()) {
            return false;
        }
        return api().face_stop(context().host, e.raw()) == ACKEE_OK;
    }
    /// Wears one of the model's material variants - a uniform, a season, a faction's colours.
    /// False for an entity that is not a character, and for a variant its model has not got.
    bool set_character_variant(Entity e, std::string_view name) {
        if (!has_characters()) {
            return false;
        }
        return api().character_set_variant(context().host, e.raw(), name.data(), name.size()) == ACKEE_OK;
    }

    /// Sets the wind every groom and every garment feels, in metres a second, world space. It
    /// takes effect on the next fixed tick.
    ///
    /// There is one wind and it is not per entity: a scene's `environment.wind` says what it
    /// starts at, and this is how a fan, a storm or a passing lorry moves it. A game that wants
    /// wind falling off with distance works the falloff out itself and sets what the character
    /// in shot should feel. False for a vector that is not finite; the wind is then unchanged.
    bool set_wind(Vec3 wind) {
        if (!has_characters()) {
            return false;
        }
        const AckeeVec3 raw{wind.x, wind.y, wind.z};
        return api().wind_set(context().host, &raw) == ACKEE_OK;
    }
    /// The wind in force, which is still air where nothing has set any.
    [[nodiscard]] Vec3 wind() const {
        if (!has_characters()) {
            return Vec3{};
        }
        AckeeVec3 out{};
        if (api().wind_get(context().host, &out) != ACKEE_OK) {
            return Vec3{};
        }
        return Vec3{out.x, out.y, out.z};
    }

    // ----- ABI 1.15: the weather, the clock and looping sounds ---------------------------------
    //
    // All of it is simulation rather than drawing, so a `--simulate` run does what a windowed one
    // does, and every one of these has the same name and behaviour in the Rust SDK. A host older
    // than ABI 1.15 has none of these calls in its table, and reading a function pointer that is
    // not there would be undefined: each one asks `has_weather()` first and answers false, zero
    // or nothing.

    /// Whether the host is new enough for the calls below.
    [[nodiscard]] bool has_weather() const { return api().abi_minor >= ACKEE_WEATHER_MINOR; }

    /// The weather in force: the values this tick, not the targets. Nothing in a scene with no
    /// weather (`environment.weather` absent), which is the same answer a game should act on
    /// either way - nothing is raining.
    [[nodiscard]] std::optional<Weather> weather() const {
        if (!has_weather()) {
            return std::nullopt;
        }
        AckeeWeather out{};
        if (!api().weather_get(context().host, &out)) {
            return std::nullopt;
        }
        return Weather::from_abi(out);
    }
    /// Sends the weather towards `targets` over `seconds`, every field at once; zero snaps. The
    /// clock, the latitude and the date are not weather but where and when the scene is, so they
    /// snap whatever `seconds` says.
    ///
    /// Authority only. A client gets false and a warning in the log: the server owns the weather,
    /// and a client that set its own would be corrected by the next message a second later.
    /// Gameplay that wants weather from a client asks the server through an RPC. Also false in a
    /// scene with no weather and for any field that is not finite, in which case nothing at all is
    /// set rather than half of it.
    bool set_weather(const Weather& targets, float seconds) {
        if (!has_weather()) {
            return false;
        }
        const AckeeWeather raw = targets.to_abi();
        return api().weather_set(context().host, &raw, seconds);
    }
    /// Applies a `*.weather.ron` preset by name (`"storm"`, `"blizzard"`) over `seconds`, which
    /// sends the fields it names towards its values and blends its look in over the same time.
    /// Fields the preset does not name are left alone. Authority only, on the same terms as
    /// `set_weather`; also false for a preset that will not load, which is logged.
    bool set_weather_preset(std::string_view name, float seconds) {
        if (!has_weather()) {
            return false;
        }
        return api().weather_set_preset(context().host, name.data(), name.size(), seconds);
    }
    /// Local solar time in hours, 0 to 24; zero in a scene with no weather.
    [[nodiscard]] float time_of_day() const {
        if (!has_weather()) {
            return 0.0f;
        }
        return api().time_of_day_get(context().host);
    }
    /// Moves the clock, wrapping anything outside the day. The time of day cuts rather than eases.
    /// Authority only, on the same terms as `set_weather`.
    bool set_time_of_day(float hours) {
        if (!has_weather()) {
            return false;
        }
        return api().time_of_day_set(context().host, hours);
    }
    /// A unit vector from the ground towards the sun, where the clock, the latitude and the date
    /// put it. Its `y` is negative below the horizon, which is how to tell night from day without
    /// a second call. Zero in a scene with no weather.
    [[nodiscard]] Vec3 sun_direction() const {
        if (!has_weather()) {
            return Vec3{};
        }
        AckeeVec3 out{};
        if (!api().sun_direction(context().host, &out)) {
            return Vec3{};
        }
        return Vec3{out.x, out.y, out.z};
    }
    /// This fixed step's weather events, in the order they were raised.
    ///
    /// They are polled rather than delivered to a callback, for the reasons the clip events are
    /// and for one more: the weather happens to the world rather than to an entity, so there is no
    /// entity to call a callback on. Reading takes nothing away - the list stands for the whole
    /// fixed step, whatever reads it - so every component that polls sees the same events.
    /// Gameplay's fixed tick runs before the weather of that same step, so `on_fixed_tick` sees
    /// the step before's events.
    [[nodiscard]] std::vector<WeatherEvent> weather_events() const {
        std::vector<WeatherEvent> events;
        if (!has_weather()) {
            return events;
        }
        const std::uint32_t count = api().weather_event_count(context().host);
        events.reserve(count);
        for (std::uint32_t index = 0; index < count; ++index) {
            AckeeWeatherEvent out{};
            if (!api().weather_event(context().host, index, &out)) {
                continue;
            }
            events.push_back(WeatherEvent{
                .kind = out.kind == ACKEE_WEATHER_EVENT_LIGHTNING ? WeatherEventKind::Lightning
                                                                  : WeatherEventKind::Changed,
                .position = Vec3{out.position.x, out.position.y, out.position.z},
                .distance = out.distance,
                .tick = out.tick,
            });
        }
        return events;
    }
    /// How far away the nearest bolt of this step was, if one came down - what a component that
    /// only wants to flinch asks, rather than walking the list itself.
    [[nodiscard]] std::optional<float> lightning_struck() const {
        std::optional<float> nearest;
        for (const WeatherEvent& event : weather_events()) {
            if (event.kind == WeatherEventKind::Lightning &&
                (!nearest || event.distance < *nearest)) {
                nearest = event.distance;
            }
        }
        return nearest;
    }
    /// Whether the weather was asked for something different this step - what a HUD that shows the
    /// forecast redraws on.
    [[nodiscard]] bool weather_changed() const {
        for (const WeatherEvent& event : weather_events()) {
            if (event.kind == WeatherEventKind::Changed) {
                return true;
            }
        }
        return false;
    }
    /// Starts a looping sound on the effects bus at `volume`, and hands back the handle to change
    /// it with. `path` is relative to the asset directory, as a one-shot's is.
    ///
    /// The loop starts at the end of the frame, with every other audio change and in the order
    /// they were asked for; the handle comes back at once, so the next line can fade what this one
    /// started. Loops, their volumes and their stops are all recorded in the game report.
    Sound play_loop(std::string_view path, float volume = 1.0f) {
        if (!has_weather()) {
            return Sound{};
        }
        return Sound{api().sound_play_loop(context().host, path.data(), path.size(), volume)};
    }
    /// Sets a loop's volume at once. A handle that names no loop is ignored.
    void set_loop_volume(Sound sound, float volume) {
        if (!has_weather()) {
            return;
        }
        api().sound_set_volume(context().host, sound.handle, volume);
    }
    /// Stops a loop, fading out over `seconds` first (zero stops at once). A handle that names no
    /// loop is ignored, so stopping twice is safe.
    void stop_loop(Sound sound, float seconds = 0.0f) {
        if (!has_weather()) {
            return;
        }
        api().sound_stop(context().host, sound.handle, seconds);
    }

    /// Screen size in UI units (the height is always 720).
    [[nodiscard]] Vec2 ui_screen_size() const {
        AckeeVec2 out{};
        api().ui_screen_size(context().host, &out);
        return Vec2{out.x, out.y};
    }
    /// Draws a filled rectangle this frame.
    void ui_rect(Rect rect, Color color) {
        const AckeeRect raw_rect = rect.to_abi();
        const AckeeColor raw_color = color.to_abi();
        api().ui_rect(context().host, &raw_rect, &raw_color);
    }
    /// Draws a line of text this frame; `position` is the top of the line at the aligned edge.
    void ui_text(Vec2 position, float size, std::string_view text, Color color = Color::white(),
                 Align align = Align::Left) {
        const AckeeColor raw = color.to_abi();
        api().ui_text(context().host, position.x, position.y, size, &raw, static_cast<std::uint32_t>(align),
                      text.data(), text.size());
    }
    /// Draws an image file (relative to the asset directory) this frame.
    bool ui_image(Rect rect, std::string_view path, Color color = Color::white()) {
        const AckeeRect raw_rect = rect.to_abi();
        const AckeeColor raw_color = color.to_abi();
        return api().ui_image(context().host, &raw_rect, &raw_color, path.data(), path.size()) == ACKEE_OK;
    }

    /// Emits `count` particles from the entity's emitter at the end of the frame.
    bool burst_particles(Entity e, std::uint32_t count) {
        return api().particles_burst(context().host, e.raw(), count) == ACKEE_OK;
    }
    bool set_particles_emitting(Entity e, bool emitting) {
        return api().particles_set_emitting(context().host, e.raw(), emitting) == ACKEE_OK;
    }

    /// Plays a skeletal animation clip, cross-fading over `blend_seconds`.
    bool play_animation(Entity e, std::string_view clip, float blend_seconds = 0.2f, bool looping = true) {
        return api().animation_play(context().host, e.raw(), clip.data(), clip.size(), blend_seconds, looping) ==
               ACKEE_OK;
    }
    bool set_animation_speed(Entity e, float speed) {
        return api().animation_set_speed(context().host, e.raw(), speed) == ACKEE_OK;
    }
    /// Seconds into the entity's current clip, if it has an animator.
    [[nodiscard]] std::optional<float> animation_time(Entity e) const {
        const float time = api().animation_time(context().host, e.raw());
        if (!(time >= 0.0f)) {
            return std::nullopt;
        }
        return time;
    }

    /// Plays a named sprite sheet animation.
    bool play_sprite(Entity e, std::string_view animation) {
        return api().sprite_play(context().host, e.raw(), animation.data(), animation.size()) == ACKEE_OK;
    }
    bool set_sprite_frame(Entity e, std::uint32_t frame) {
        return api().sprite_set_frame(context().host, e.raw(), frame) == ACKEE_OK;
    }
    bool set_sprite_color(Entity e, Color color) {
        const AckeeColor raw = color.to_abi();
        return api().sprite_set_color(context().host, e.raw(), &raw) == ACKEE_OK;
    }
    bool set_sprite_flip(Entity e, bool flip_x, bool flip_y) {
        return api().sprite_set_flip(context().host, e.raw(), flip_x, flip_y) == ACKEE_OK;
    }

    /// Times the rest of the enclosing scope in the engine's profiler:
    /// `const auto scope = profile("pathfinding");`
    [[nodiscard]] ProfileScope profile(std::string_view name) const {
        api().profile_begin(context().host, name.data(), name.size());
        return ProfileScope{api(), context().host};
    }

    // ----- ABI 1.3: fixed steps and the transform hierarchy --------------------------------

    /// Number of fixed simulation steps so far; inside on_fixed_tick, the current step (from 1).
    [[nodiscard]] std::uint64_t fixed_tick() const { return api().fixed_tick(context().host); }
    /// Length of a fixed simulation step in seconds.
    [[nodiscard]] float fixed_step() const { return api().fixed_step_seconds(context().host); }

    /// This entity's transform relative to its parent (its world transform without a parent).
    [[nodiscard]] Transform get_local_transform() const {
        return get_local_transform(entity()).value_or(Transform{});
    }
    [[nodiscard]] std::optional<Transform> get_local_transform(Entity e) const {
        AckeeTransform out{};
        if (api().get_local_transform(context().host, e.raw(), &out) != ACKEE_OK) {
            return std::nullopt;
        }
        return Transform::from_abi(out);
    }
    bool set_local_transform(const Transform& transform) { return set_local_transform(entity(), transform); }
    bool set_local_transform(Entity e, const Transform& transform) {
        const AckeeTransform raw = transform.to_abi();
        return api().set_local_transform(context().host, e.raw(), &raw) == ACKEE_OK;
    }
    /// The entity's parent, if it has one.
    [[nodiscard]] std::optional<Entity> parent_of(Entity e) const {
        const AckeeEntity raw = api().get_parent(context().host, e.raw());
        return raw.generation != 0 ? std::optional<Entity>(Entity{raw}) : std::nullopt;
    }
    /// Makes parent the entity's parent (or detaches it with std::nullopt). With
    /// keep_world_transform the entity stays where it is; otherwise it keeps its local
    /// transform and moves with the parent. Fails on cycles or dead entities.
    bool set_parent(Entity e, std::optional<Entity> parent, bool keep_world_transform = true) {
        const AckeeEntity raw = parent ? parent->raw() : AckeeEntity{};
        return api().set_parent(context().host, e.raw(), raw, keep_world_transform) == ACKEE_OK;
    }
    /// The entity's children, in order.
    [[nodiscard]] std::vector<Entity> children_of(Entity e) const {
        const std::uint32_t count = api().child_count(context().host, e.raw());
        std::vector<Entity> children;
        children.reserve(count);
        for (std::uint32_t i = 0; i < count; ++i) {
            const AckeeEntity raw = api().child_at(context().host, e.raw(), i);
            if (raw.generation != 0) {
                children.emplace_back(raw);
            }
        }
        return children;
    }


    // ----- ABI 1.4: functions, events and reflected fields ---------------------------------

    /// Calls a function of a component (in any language) on an entity:
    /// `call_function(door, "Door", "open", 2.5f)`. Returns its result (an empty `Value`
    /// for functions without one), or nothing if the call failed.
    template <class... Args>
        requires(detail::FunctionValue<std::remove_cvref_t<Args>> && ...)
    std::optional<Value> call_function(Entity e, std::string_view component, std::string_view function,
                                       const Args&... args) {
        const std::array<AckeeValue, sizeof...(Args)> values{detail::ValueTraits<std::remove_cvref_t<Args>>::to_value(args)...};
        AckeeValue out{};
        if (api().call_function(context().host, e.raw(), AckeeStr{component.data(), component.size()},
                                AckeeStr{function.data(), function.size()}, values.data(),
                                static_cast<std::uint32_t>(values.size()), &out) != ACKEE_OK) {
            return std::nullopt;
        }
        return Value{out};
    }

    // ----- ABI 1.8: terrain ---------------------------------------------------------------

    /// The world height of the terrain's ground under world (`x`, `z`): the height a ray
    /// straight down hits. Nothing off the terrain, over holes or on tiles that haven't loaded.
    [[nodiscard]] std::optional<float> terrain_height_at(float x, float z) const {
        float out = 0.0f;
        if (!api().terrain_height_at(context().host, x, z, &out)) {
            return std::nullopt;
        }
        return out;
    }
    /// The upward unit normal of the terrain's ground under world (`x`, `z`).
    [[nodiscard]] std::optional<Vec3> terrain_normal_at(float x, float z) const {
        AckeeVec3 out{};
        if (!api().terrain_normal_at(context().host, x, z, &out)) {
            return std::nullopt;
        }
        return Vec3{out.x, out.y, out.z};
    }
    /// The splat layer with the most weight under world (`x`, `z`).
    [[nodiscard]] std::optional<TerrainLayer> terrain_layer_at(float x, float z) const {
        char buffer[64];
        std::size_t length = 0;
        const std::int32_t index = api().terrain_layer_at(context().host, x, z, buffer, sizeof buffer, &length);
        if (index < 0) {
            return std::nullopt;
        }
        std::string name;
        if (length <= sizeof buffer) {
            name.assign(buffer, length);
        } else {
            name.resize(length);
            api().terrain_layer_at(context().host, x, z, name.data(), length, nullptr);
        }
        return TerrainLayer{static_cast<std::uint32_t>(index), std::move(name)};
    }

    // ----- ABI 1.7: networking ------------------------------------------------------------

    /// This machine's role.
    [[nodiscard]] NetMode net_mode() const { return static_cast<NetMode>(api().net_mode(context().host)); }
    /// Whether this machine is a dedicated or listen server.
    [[nodiscard]] bool net_is_server() const { return api().net_is_server(context().host); }
    /// This client's id, once it has joined a server.
    [[nodiscard]] std::optional<std::uint32_t> net_local_client() const {
        const std::uint32_t id = api().net_local_client(context().host);
        return id == ACKEE_NET_SERVER ? std::nullopt : std::optional<std::uint32_t>{id};
    }
    /// Whether this machine decides the entity's state: servers and standalone play do;
    /// clients do not, even for the entities they own and predict.
    [[nodiscard]] bool net_has_authority(Entity e) const { return api().net_has_authority(context().host, e.raw()); }
    /// Whether this machine's player controls the entity: on a client, the entities it owns;
    /// on a listen server or in standalone play, the ones no client owns; on a dedicated
    /// server, none.
    [[nodiscard]] bool net_is_locally_controlled(Entity e) const {
        return api().net_is_locally_controlled(context().host, e.raw());
    }
    /// The id of the client that owns a replicated entity (`ackee::net_server` when no client
    /// does), or nothing for an entity that is not replicated.
    [[nodiscard]] std::optional<std::uint32_t> net_owner(Entity e) const {
        const std::uint32_t owner = api().net_owner(context().host, e.raw());
        return owner == ACKEE_NET_NO_OWNER ? std::nullopt : std::optional<std::uint32_t>{owner};
    }
    /// Hands a replicated entity to a client, or back to the server with `ackee::net_server`.
    /// Only a machine with authority may.
    bool net_set_owner(Entity e, std::uint32_t owner) {
        return api().net_set_owner(context().host, e.raw(), owner) == ACKEE_OK;
    }
    /// Spawns a prefab at `position` owned by `owner`, sent to clients if it is replicated. The
    /// prefab is instantiated at the end of the frame. Only a machine with authority may.
    std::optional<Entity> net_spawn(std::string_view prefab, Vec3 position, std::uint32_t owner = net_server) {
        const AckeeVec3 raw_position{position.x, position.y, position.z};
        AckeeEntity out{};
        if (api().net_spawn(context().host, prefab.data(), prefab.size(), &raw_position, owner, &out) != ACKEE_OK) {
            return std::nullopt;
        }
        return Entity{out};
    }
    /// Calls an RPC function of a component on an entity where its flags say it runs. Nothing
    /// if the call failed or was refused; `true` when it runs here on the object whose
    /// callback is calling, which the engine cannot call into: the caller runs it itself.
    /// `rpc` does that for this component's own RPCs.
    template <class... Args>
        requires(detail::FunctionValue<std::remove_cvref_t<Args>> && ...)
    std::optional<bool> net_call_rpc(Entity e, std::string_view component, std::string_view function,
                                     const Args&... args) {
        const std::array<AckeeValue, sizeof...(Args)> values{detail::ValueTraits<std::remove_cvref_t<Args>>::to_value(args)...};
        bool run_here = false;
        if (api().net_call_rpc(context().host, e.raw(), AckeeStr{component.data(), component.size()},
                               AckeeStr{function.data(), function.size()}, values.data(),
                               static_cast<std::uint32_t>(values.size()), &run_here) != ACKEE_OK) {
            return std::nullopt;
        }
        return run_here;
    }
    /// Calls one of this component's RPCs (declared with ACKEE_RPC) where its flags say it
    /// runs, running it here when that includes this machine: `rpc(&Player::fire, direction)`.
    /// False if the engine refused the call.
    template <class F, class... Args>
        requires std::is_member_function_pointer_v<F> && (detail::FunctionValue<std::remove_cvref_t<Args>> && ...)
    bool rpc(F function, Args&&... args) {
        using C = typename detail::MemberFunction<F>::Class;
        const char* name = detail::rpc_function_name<C>(function);
        if (name == nullptr) {
            return false;
        }
        const std::optional<bool> run_here = net_call_rpc(entity(), C::ackee_type_name, name, args...);
        if (!run_here) {
            return false;
        }
        if (*run_here) {
            (static_cast<C&>(*this).*function)(std::forward<Args>(args)...);
        }
        return true;
    }

    /// Emits an event this component declares with ACKEE_EVENTS: `emit_event("opened", 2.5f)`.
    template <class... Args>
        requires(detail::FunctionValue<std::remove_cvref_t<Args>> && ...)
    bool emit_event(std::string_view event, const Args&... args) {
        const std::array<AckeeValue, sizeof...(Args)> values{detail::ValueTraits<std::remove_cvref_t<Args>>::to_value(args)...};
        return api().event_emit(context().host, entity().raw(), AckeeStr{event.data(), event.size()},
                                values.data(), static_cast<std::uint32_t>(values.size())) == ACKEE_OK;
    }

    // ----- ABI 1.25: listening across entities, components by type -------------------------

    /// Whether the engine binds handlers to other entities' events and finds, adds and removes
    /// components by type (ABI 1.25).
    [[nodiscard]] bool has_event_bindings() const { return api().abi_minor >= ACKEE_EVENT_BIND_MINOR; }

    /// Binds the function `function` of the component `component` on `listener` to the event
    /// `event` that a component of `source` emits. Each time `source` emits it, the function is
    /// called with the event's arguments at the start of the next update; the bindings of one
    /// event are called in the order they were made, and a binding ends when either entity is
    /// despawned. Every entity also raises `Destroyed` as it goes. Takes effect when the callback
    /// returns. False, binding nothing, when the listener hasn't got the component, the component
    /// the function, the source the event, or the function's parameters aren't the event's; and
    /// on an engine older than 1.25.
    bool bind_event(Entity source, std::string_view event, Entity listener, std::string_view component,
                    std::string_view function) {
        return has_event_bindings() &&
               api().event_bind(context().host, source.raw(), AckeeStr{event.data(), event.size()}, listener.raw(),
                                AckeeStr{component.data(), component.size()},
                                AckeeStr{function.data(), function.size()}) == ACKEE_OK;
    }

    /// Ends a binding `bind_event` made.
    bool unbind_event(Entity source, std::string_view event, Entity listener, std::string_view component,
                      std::string_view function) {
        return has_event_bindings() &&
               api().event_unbind(context().host, source.raw(), AckeeStr{event.data(), event.size()}, listener.raw(),
                                  AckeeStr{component.data(), component.size()},
                                  AckeeStr{function.data(), function.size()}) == ACKEE_OK;
    }

    /// Whether `e` has the script component `component` ("module.Type", or a short name one
    /// module uses). False on an engine older than 1.25.
    [[nodiscard]] bool has_component(Entity e, std::string_view component) const {
        return has_event_bindings() &&
               api().component_has(context().host, e.raw(), AckeeStr{component.data(), component.size()});
    }

    /// Adds the script component `component` to `e` when the callback returns; it begins play
    /// on the next update. False for a type no module has or one the entity holds.
    bool add_component(Entity e, std::string_view component) {
        return has_event_bindings() &&
               api().component_add(context().host, e.raw(), AckeeStr{component.data(), component.size()}) ==
                   ACKEE_OK;
    }

    /// Removes the script component `component` from `e` when the callback returns, after its
    /// `on_end_play`. False when the entity hasn't got it.
    bool remove_component(Entity e, std::string_view component) {
        return has_event_bindings() &&
               api().component_remove(context().host, e.raw(), AckeeStr{component.data(), component.size()}) ==
                   ACKEE_OK;
    }

    /// The entities holding the script component `component`, oldest first.
    [[nodiscard]] std::vector<Entity> entities_with(std::string_view component) const {
        std::vector<Entity> found;
        if (!has_event_bindings()) {
            return found;
        }
        std::vector<AckeeEntity> raw(16);
        for (;;) {
            const std::uint32_t count =
                api().entities_with_component(context().host, AckeeStr{component.data(), component.size()},
                                              raw.data(), static_cast<std::uint32_t>(raw.size()));
            if (count <= raw.size()) {
                raw.resize(count);
                break;
            }
            raw.resize(count);
        }
        found.reserve(raw.size());
        for (const AckeeEntity& e : raw) {
            found.emplace_back(e);
        }
        return found;
    }

    /// Reads a reflected property of a component on an entity.
    [[nodiscard]] std::optional<Value> get_field(Entity e, std::string_view component, std::string_view field) const {
        AckeeValue out{};
        if (api().component_get_field(context().host, e.raw(), AckeeStr{component.data(), component.size()},
                                      AckeeStr{field.data(), field.size()}, &out) != ACKEE_OK) {
            return std::nullopt;
        }
        return Value{out};
    }

    /// Writes a reflected property of a component on an entity.
    template <class T>
        requires detail::FunctionValue<std::remove_cvref_t<T>>
    bool set_field(Entity e, std::string_view component, std::string_view field, const T& value) {
        const AckeeValue raw = detail::ValueTraits<std::remove_cvref_t<T>>::to_value(value);
        return api().component_set_field(context().host, e.raw(), AckeeStr{component.data(), component.size()},
                                         AckeeStr{field.data(), field.size()}, &raw) == ACKEE_OK;
    }

    // ----- ABI 1.1: sound, status, prefabs, saves --------------------------------------------

    /// Plays a sound file relative to the game's asset directory. `volume` is linear.
    void play_sound(std::string_view path, float volume = 1.0f) {
        api().play_sound(context().host, path.data(), path.size(), volume);
    }
    /// Replaces the status line shown by the player.
    /// Focuses an entity's physical camera, in metres. A focus pull is this called every
    /// tick with a number that moves. False where the entity has no camera with a lens.
    bool set_camera_focus(Entity entity, float metres) {
        return api().camera_set_focus_distance(context().host, entity.raw(), metres) == ACKEE_OK;
    }

    /// Turns an entity's exposure compensation dial, in stops. Positive opens up.
    bool set_camera_exposure_compensation(Entity entity, float stops) {
        return api().camera_set_exposure_compensation(context().host, entity.raw(), stops)
            == ACKEE_OK;
    }

    /// Sets a global material parameter: one vec4 every material that names it multiplies
    /// by, changed for the next frame without a material being rebuilt.
    bool set_material_parameter(std::string_view name, const float (&value)[4]) {
        return api().material_parameter_set(context().host, name.data(), name.size(), value)
            == ACKEE_OK;
    }

    /// Reads one back. A parameter nobody has set reads as ones.
    std::array<float, 4> material_parameter(std::string_view name) {
        std::array<float, 4> value{1.0f, 1.0f, 1.0f, 1.0f};
        api().material_parameter_get(context().host, name.data(), name.size(), value.data());
        return value;
    }

    void set_status(std::string_view text) { api().set_status_text(context().host, text.data(), text.size()); }
    /// Spawns a prefab; its components are added at the end of this frame's script update.
    Entity spawn_prefab(std::string_view path, const Transform& transform) {
        const AckeeTransform raw = transform.to_abi();
        return Entity{api().spawn_prefab(context().host, path.data(), path.size(), &raw)};
    }
    /// Saves the game to a named slot at the end of the frame.
    void save_game(std::string_view slot) { api().request_save(context().host, slot.data(), slot.size()); }
    /// Loads the game from a named slot at the end of the frame.
    void load_game(std::string_view slot) { api().request_load(context().host, slot.data(), slot.size()); }

private:
    friend struct detail::ComponentAccess;
    friend class TransformRef;

    [[nodiscard]] const AckeeContext& context() const {
        if (ctx_ == nullptr) {
            throw std::logic_error("ackee::Component: engine access is only valid inside component callbacks");
        }
        return *ctx_;
    }
    [[nodiscard]] const AckeeApi& api() const { return *context().api; }

    // ABI 1.54: a runtime mesh's lists as the ABI carries them.
    struct RawMesh {
        std::vector<AckeeVec3> positions;
        std::vector<AckeeVec3> normals;
        std::vector<AckeeVec2> uvs;
        std::vector<AckeeColor> colors;
        std::vector<AckeeSubmesh> submeshes;

        explicit RawMesh(const MeshData& data) {
            positions.reserve(data.positions.size());
            for (const Vec3& p : data.positions) {
                positions.push_back(AckeeVec3{p.x, p.y, p.z});
            }
            normals.reserve(data.normals.size());
            for (const Vec3& n : data.normals) {
                normals.push_back(AckeeVec3{n.x, n.y, n.z});
            }
            uvs.reserve(data.uvs.size());
            for (const Vec2& uv : data.uvs) {
                uvs.push_back(AckeeVec2{uv.x, uv.y});
            }
            colors.reserve(data.colors.size());
            for (const Color& c : data.colors) {
                colors.push_back(c.to_abi());
            }
            submeshes.reserve(data.submeshes.size());
            for (const Submesh& s : data.submeshes) {
                submeshes.push_back(AckeeSubmesh{s.first_index, s.index_count, s.material_slot});
            }
        }
    };
    template <typename T>
    [[nodiscard]] static std::uint32_t count(const std::vector<T>& list) {
        return list.size() > std::numeric_limits<std::uint32_t>::max()
                   ? std::numeric_limits<std::uint32_t>::max()
                   : static_cast<std::uint32_t>(list.size());
    }
    [[nodiscard]] static std::optional<Entity> built(AckeeEntity raw) {
        const Entity entity{raw};
        return entity == Entity{} ? std::nullopt : std::optional{entity};
    }
    [[nodiscard]] static std::uint32_t road_flags(bool collider, bool level_ground) {
        return (collider ? 0u : static_cast<std::uint32_t>(ACKEE_ROAD_NO_COLLIDER)) |
               (level_ground ? static_cast<std::uint32_t>(ACKEE_ROAD_LEVEL_GROUND) : 0u);
    }
    [[nodiscard]] static AckeeVec3 abi_vec3(const Vec3& v) { return AckeeVec3{v.x, v.y, v.z}; }
    /// Everything a 1.64 call that writes what fits and answers how many there are has to say.
    template <class T, class Call>
    [[nodiscard]] std::vector<T> all_of(std::size_t guess, const Call& call) const {
        std::vector<T> out(has_building() ? guess : 0);
        // Once more where the first guess was short.
        for (int i = 0; i < 2 && !out.empty(); ++i) {
            const std::size_t found = call(out.data(), static_cast<std::uint32_t>(out.size()));
            const bool all = found <= out.size();
            out.resize(found);
            if (all) {
                break;
            }
        }
        return out;
    }
    /// What a call that checks something found: one problem to a line, or why it could not say.
    template <typename Call>
    [[nodiscard]] static ContentCheck checked(const Call& call) {
        // Room for more than are ever listed; the text ends where the zeros begin.
        std::string said(64 * 1024, '\0');
        const std::int32_t found = call(said.data(), said.size());
        said.resize(std::min(said.find('\0'), said.size()));
        if (found < 0) {
            return ContentCheck{{}, said};
        }
        ContentCheck check;
        for (std::size_t at = 0; at < said.size();) {
            const std::size_t end = std::min(said.find('\n', at), said.size());
            check.problems.push_back(said.substr(at, end - at));
            at = end + 1;
        }
        return check;
    }
    template <class Call>
    [[nodiscard]] static std::string all_text(const Call& call) {
        std::string out(256, '\0');
        for (int i = 0; i < 2; ++i) {
            const std::size_t length = call(out.data(), out.size());
            const bool all = length <= out.size();
            out.resize(length);
            if (all) {
                break;
            }
        }
        return out;
    }
    [[nodiscard]] std::string content_field(std::string_view name, std::uint32_t field) const {
        if (!has_building()) {
            return {};
        }
        return all_text([&](char* at, std::size_t room) {
            return api().content_text(context().host, name.data(), name.size(), field, at, room);
        });
    }
    [[nodiscard]] static AckeeLanePlace raw_place(const LanePlace& place) {
        return AckeeLanePlace{place.lane.id, place.distance};
    }
    [[nodiscard]] static std::optional<LaneId> some_lane(std::uint32_t id) {
        return id == 0 ? std::nullopt : std::optional{LaneId{id}};
    }
    [[nodiscard]] static std::vector<LaneId> lane_ids(std::span<const std::uint32_t> raw) {
        std::vector<LaneId> lanes;
        lanes.reserve(raw.size());
        for (const std::uint32_t id : raw) {
            lanes.push_back(LaneId{id});
        }
        return lanes;
    }
    [[nodiscard]] static AckeeGroundArea raw_area(const GroundArea& area) {
        return AckeeGroundArea{static_cast<std::uint32_t>(sizeof(AckeeGroundArea)),
                               area.blockers.bits,
                               {area.center.x, area.center.y, area.center.z},
                               area.yaw,
                               {area.size.x, area.size.y},
                               area.max_slope,
                               area.clearance,
                               area.ignore ? area.ignore->raw() : AckeeEntity{}};
    }
    [[nodiscard]] static std::vector<std::uint32_t> material_ids(std::span<const MaterialRef> materials) {
        std::vector<std::uint32_t> ids;
        ids.reserve(materials.size());
        for (const MaterialRef& m : materials) {
            ids.push_back(m.id);
        }
        return ids;
    }

    // ABI 1.52: a data component's handle and a pointer to one entity's value.
    [[nodiscard]] std::uint32_t data_handle(std::string_view name) const {
        return api().data_handle(context().host, AckeeStr{name.data(), name.size()});
    }
    [[nodiscard]] void* data_pointer(std::string_view name, Entity e, bool write) const {
        if (api().abi_minor < ACKEE_DATA_SYSTEMS_MINOR) {
            return nullptr;
        }
        return api().data_get(context().host, e.raw(), data_handle(name), write);
    }
    [[nodiscard]] void* resource_pointer(std::string_view name, bool write) const {
        if (api().abi_minor < ACKEE_DATA_SYSTEMS_MINOR) {
            return nullptr;
        }
        const std::uint32_t handle = api().resource_handle(context().host, AckeeStr{name.data(), name.size()});
        return api().resource_get(context().host, handle, write);
    }

    /// One clip event by index, asked for twice as every string this ABI returns is: once with no
    /// buffers for the lengths and once to fill them.
    [[nodiscard]] std::optional<AnimationEvent> animation_event(Entity e, std::uint32_t index) const {
        std::size_t clip_length = 0;
        std::size_t name_length = 0;
        if (api().animation_event(context().host, e.raw(), index, nullptr, 0, nullptr, 0, &clip_length,
                                  &name_length) != ACKEE_OK) {
            return std::nullopt;
        }
        AnimationEvent event{std::string(clip_length, '\0'), std::string(name_length, '\0')};
        if (api().animation_event(context().host, e.raw(), index, event.clip.data(), clip_length, event.name.data(),
                                  name_length, nullptr, nullptr) != ACKEE_OK) {
            return std::nullopt;
        }
        return event;
    }

    /// Gathers the entities an engine function writes into a buffer of `capacity` entities,
    /// returning the total count: a small buffer first, then one of the right size.
    template <class Fill>
    [[nodiscard]] static std::vector<Entity> collect_entities(Fill fill) {
        std::vector<AckeeEntity> raw(16);
        std::uint32_t count = fill(raw.data(), static_cast<std::uint32_t>(raw.size()));
        if (count > raw.size()) {
            raw.resize(count);
            count = fill(raw.data(), count);
        }
        std::vector<Entity> entities;
        entities.reserve(count);
        for (std::uint32_t i = 0; i < count && i < raw.size(); ++i) {
            entities.emplace_back(raw[i]);
        }
        return entities;
    }

    const AckeeContext* ctx_ = nullptr;
};

/// RAII handle returned by `Component::transform()`; writes the transform back when destroyed.
class TransformRef {
public:
    explicit TransformRef(Component& owner) : owner_(&owner), value_(owner.get_transform()) {}
    TransformRef(const TransformRef&) = delete;
    TransformRef& operator=(const TransformRef&) = delete;
    ~TransformRef() {
        if (owner_->ctx_ != nullptr) {
            const AckeeTransform raw = value_.to_abi();
            owner_->ctx_->api->set_transform(owner_->ctx_->host, owner_->ctx_->entity, &raw);
        }
    }

    Transform* operator->() noexcept { return &value_; }
    Transform& operator*() noexcept { return value_; }

    TransformRef& rotate_x(float radians) noexcept { value_.rotate_x(radians); return *this; }
    TransformRef& rotate_y(float radians) noexcept { value_.rotate_y(radians); return *this; }
    TransformRef& rotate_z(float radians) noexcept { value_.rotate_z(radians); return *this; }

private:
    Component* owner_;
    Transform value_;
};

inline TransformRef Component::transform() { return TransformRef(*this); }

/// What `ACKEE_COMPONENT` / `ACKEE_REGISTER` require of a component class.
template <class T>
concept ComponentType = std::derived_from<T, Component> && std::default_initializable<T> && requires {
    { T::ackee_type_name } -> std::convertible_to<const char*>;
};

// ----- Module registration (used by the macros and the generated module entry) -------------

namespace detail {

struct ComponentAccess {
    static void set_context(Component& component, const AckeeContext* ctx) noexcept { component.ctx_ = ctx; }
    [[nodiscard]] static void* host(const Component& component) { return component.context().host; }
};

struct FunctionList;
struct EventList;

struct ComponentEntry {
    const char* name;
    std::size_t size;
    std::size_t align;
    void (*collect_fields)(std::vector<AckeeFieldInfo>&, std::vector<AckeeFieldExt>&, TypeRegistry&);
    AckeeStatus (*construct)(void*);
    void (*destruct)(void*);
    AckeeStatus (*on_begin_play)(void*, const AckeeContext*);
    AckeeStatus (*on_tick)(void*, const AckeeContext*, float);
    AckeeStatus (*on_end_play)(void*, const AckeeContext*);
    AckeeStatus (*on_fixed_tick)(void*, const AckeeContext*, float);
    void (*register_functions)(FunctionList&);
    void (*register_events)(EventList&);
    AckeeStatus (*on_rep_notify)(void*, const AckeeContext*, AckeeStr);
    AckeeStatus (*on_client_connected)(void*, const AckeeContext*, std::uint32_t);
    AckeeStatus (*on_client_disconnected)(void*, const AckeeContext*, std::uint32_t);
    /// ABI 1.9: zero, or ACKEE_COMPONENT_PARALLEL when registered with `ackee::parallel`.
    std::uint32_t flags;
    /// ABI 1.49: the components `ACKEE_REQUIRE` says it requires.
    const std::vector<std::string>& (*requirements)();
};

/// The components `ACKEE_REQUIRE` says `T` requires (ABI 1.49), in the order given.
template <class T>
std::vector<std::string>& required_names() {
    static std::vector<std::string> names;
    return names;
}

template <class T>
const std::vector<std::string>& requirements_of() {
    return required_names<T>();
}

/// What `ACKEE_REQUIRE` leaves behind: names added to the type's requirements.
template <class T>
struct RequireRegistrar {
    RequireRegistrar(std::initializer_list<const char*> names) {
        for (const char* name : names) {
            required_names<T>().emplace_back(name);
        }
    }
};

inline std::vector<ComponentEntry>& registry() {
    static std::vector<ComponentEntry> entries;
    return entries;
}

/// Logs the exception currently being handled. Call only from a catch block.
inline AckeeStatus report_current_exception(const char* type_name, const char* callback) noexcept {
    try {
        try {
            throw;
        } catch (const std::exception& e) {
            log(LogLevel::Error, std::format("{}::{} threw: {}", type_name, callback, e.what()));
        } catch (...) {
            log(LogLevel::Error, std::format("{}::{} threw a non-standard exception", type_name, callback));
        }
    } catch (...) {
        // Formatting failed (out of memory); nothing more we can do.
    }
    return ACKEE_ERROR;
}

template <ComponentType T>
struct Trampolines {
    static AckeeStatus construct(void* object) noexcept {
        try {
            ::new (object) T();
            return ACKEE_OK;
        } catch (...) {
            return report_current_exception(T::ackee_type_name, "constructor");
        }
    }

    static void destruct(void* object) noexcept { static_cast<T*>(object)->~T(); }

    static AckeeStatus on_begin_play(void* object, const AckeeContext* ctx) noexcept {
        return call(object, ctx, "on_begin_play", [](Component& c, float) { c.on_begin_play(); }, 0.0f);
    }

    static AckeeStatus on_tick(void* object, const AckeeContext* ctx, float dt) noexcept {
        return call(object, ctx, "on_tick", [](Component& c, float d) { c.on_tick(d); }, dt);
    }

    static AckeeStatus on_end_play(void* object, const AckeeContext* ctx) noexcept {
        return call(object, ctx, "on_end_play", [](Component& c, float) { c.on_end_play(); }, 0.0f);
    }

    static AckeeStatus on_fixed_tick(void* object, const AckeeContext* ctx, float step) noexcept {
        return call(object, ctx, "on_fixed_tick", [](Component& c, float s) { c.on_fixed_tick(s); }, step);
    }

    static AckeeStatus on_rep_notify(void* object, const AckeeContext* ctx, AckeeStr field) noexcept {
        const std::string_view name =
            field.data != nullptr ? std::string_view{field.data, field.length} : std::string_view{};
        return call(object, ctx, "on_rep_notify", [name](Component& c, float) { c.on_rep_notify(name); }, 0.0f);
    }

    static AckeeStatus on_client_connected(void* object, const AckeeContext* ctx, std::uint32_t client_id) noexcept {
        return call(object, ctx, "on_client_connected",
                    [client_id](Component& c, float) { c.on_client_connected(client_id); }, 0.0f);
    }

    static AckeeStatus on_client_disconnected(void* object, const AckeeContext* ctx,
                                              std::uint32_t client_id) noexcept {
        return call(object, ctx, "on_client_disconnected",
                    [client_id](Component& c, float) { c.on_client_disconnected(client_id); }, 0.0f);
    }

    /// Builds a prototype object and records where its properties live.
    static void collect_fields(std::vector<AckeeFieldInfo>& fields, std::vector<AckeeFieldExt>& exts,
                               TypeRegistry& types) {
        collect_prototype<T>(FieldCollector{&fields, &exts, &types, 0, 0});
    }

private:
    template <class F>
    static AckeeStatus call(void* object, const AckeeContext* ctx, const char* callback, F body, float dt) noexcept {
        Component& component = *static_cast<T*>(object);
        ComponentAccess::set_context(component, ctx);
        AckeeStatus status = ACKEE_OK;
        try {
            body(component, dt);
        } catch (...) {
            status = report_current_exception(T::ackee_type_name, callback);
        }
        ComponentAccess::set_context(component, nullptr);
        return status;
    }
};


} // namespace detail

namespace detail {

struct FunctionOptions {
    std::uint32_t flags = 0;
    std::array<const char*, 16> names{};
    std::size_t name_count = 0;
};

struct FunctionFlagModifier {
    std::uint32_t flags;
    constexpr void apply(FunctionOptions& options) const noexcept { options.flags |= flags; }
};

struct ParamNamesModifier {
    std::array<const char*, 16> names{};
    std::size_t count = 0;
    constexpr void apply(FunctionOptions& options) const noexcept {
        options.names = names;
        options.name_count = count;
    }
};

template <class... Modifiers>
[[nodiscard]] constexpr FunctionOptions function_options(const Modifiers&... modifiers) noexcept {
    FunctionOptions options{};
    (modifiers.apply(options), ...);
    return options;
}

template <class F>
struct MemberFunction;

template <class C, class R, class... A>
struct MemberFunction<R (C::*)(A...)> {
    using Class = C;
    using Return = R;
    using Args = std::tuple<std::remove_cvref_t<A>...>;
};
template <class C, class R, class... A>
struct MemberFunction<R (C::*)(A...) const> : MemberFunction<R (C::*)(A...)> {};
template <class C, class R, class... A>
struct MemberFunction<R (C::*)(A...) noexcept> : MemberFunction<R (C::*)(A...)> {};
template <class C, class R, class... A>
struct MemberFunction<R (C::*)(A...) const noexcept> : MemberFunction<R (C::*)(A...)> {};

/// One address per member function pointer type, to tell entries apart without RTTI.
template <class F>
inline constexpr char member_type_tag = 0;

struct FunctionEntry {
    const char* name;
    std::uint32_t flags;
    std::vector<AckeeParamInfo> params;
    std::uint32_t return_type;
    const char* return_type_name;
    AckeeStatus (*invoke)(void*, const AckeeContext*, const AckeeValue*, std::uint32_t, AckeeValue*) noexcept;
    void (*register_types)(TypeRegistry&);
    /// Which member function it is, for `Component::rpc`: the address of `member_type_tag` for
    /// the pointer's type, and a test that a pointer of that type is this function.
    const void* member_type = nullptr;
    bool (*same_member)(const void*) noexcept = nullptr;
};

template <class R>
struct ReturnInfo {
    static constexpr std::uint32_t type = ValueTraits<R>::type;
    [[nodiscard]] static const char* type_name() noexcept { return ValueTraits<R>::type_name(); }
    static void register_types(TypeRegistry& registry) { ValueTraits<R>::register_types(registry); }
};

template <>
struct ReturnInfo<void> {
    static constexpr std::uint32_t type = 0;
    [[nodiscard]] static const char* type_name() noexcept { return nullptr; }
    static void register_types(TypeRegistry&) {}
};

template <auto Fn, class Tuple, std::size_t... I>
AckeeStatus call_member(typename MemberFunction<std::remove_cvref_t<decltype(Fn)>>::Class& component,
                        const AckeeValue* args, AckeeValue* out, std::index_sequence<I...>) {
    using Return = typename MemberFunction<std::remove_cvref_t<decltype(Fn)>>::Return;
    std::tuple<std::optional<std::tuple_element_t<I, Tuple>>...> converted{
        ValueTraits<std::tuple_element_t<I, Tuple>>::from_value(args[I])...};
    bool complete = true;
    ((complete = complete && std::get<I>(converted).has_value()), ...);
    if (!complete) {
        return ACKEE_ERROR;
    }
    if constexpr (std::is_void_v<Return>) {
        (component.*Fn)(*std::get<I>(converted)...);
        *out = AckeeValue{};
    } else {
        *out = ValueTraits<std::remove_cvref_t<Return>>::to_value((component.*Fn)(*std::get<I>(converted)...));
    }
    return ACKEE_OK;
}

template <auto Fn>
AckeeStatus invoke_member(void* object, const AckeeContext* ctx, const AckeeValue* args, std::uint32_t count,
                          AckeeValue* out) noexcept {
    using M = MemberFunction<std::remove_cvref_t<decltype(Fn)>>;
    using C = typename M::Class;
    using Args = typename M::Args;
    if (count != std::tuple_size_v<Args>) {
        return ACKEE_ERROR;
    }
    C& component = *static_cast<C*>(object);
    ComponentAccess::set_context(component, ctx);
    AckeeStatus status = ACKEE_OK;
    try {
        status = call_member<Fn, Args>(component, args, out, std::make_index_sequence<std::tuple_size_v<Args>>{});
    } catch (...) {
        status = report_current_exception(C::ackee_type_name, "function");
    }
    ComponentAccess::set_context(component, nullptr);
    return status;
}

template <auto Fn>
[[nodiscard]] FunctionEntry make_function(const char* name, const FunctionOptions& options) {
    using M = MemberFunction<std::remove_cvref_t<decltype(Fn)>>;
    using Args = typename M::Args;
    using Return = std::remove_cvref_t<typename M::Return>;
    FunctionEntry entry{name, options.flags, {}, ReturnInfo<Return>::type, ReturnInfo<Return>::type_name(),
                        &invoke_member<Fn>, nullptr};
    using Pointer = std::remove_cvref_t<decltype(Fn)>;
    entry.member_type = &member_type_tag<Pointer>;
    entry.same_member = [](const void* candidate) noexcept { return *static_cast<const Pointer*>(candidate) == Fn; };
    const std::size_t count = std::tuple_size_v<Args>;
    for (std::size_t i = 0; i < count; ++i) {
        entry.params.push_back(AckeeParamInfo{i < options.name_count ? options.names[i] : nullptr, 0, 0, nullptr});
    }
    std::size_t i = 0;
    std::apply(
        [&](auto&&... values) {
            ((entry.params[i].type_ = ValueTraits<std::remove_cvref_t<decltype(values)>>::type,
              entry.params[i].type_name = ValueTraits<std::remove_cvref_t<decltype(values)>>::type_name(), ++i),
             ...);
        },
        Args{});
    entry.register_types = [](TypeRegistry& registry) {
        std::apply([&](auto&&... values) {
            ((ValueTraits<std::remove_cvref_t<decltype(values)>>::register_types(registry)), ...);
        }, Args{});
        ReturnInfo<Return>::register_types(registry);
    };
    return entry;
}

/// A rule function's thunk (ABI 1.59): the engine passes no object, so the call makes its own.
template <auto Fn>
AckeeStatus invoke_rule(void*, const AckeeContext* ctx, const AckeeValue* args, std::uint32_t count,
                        AckeeValue* out) noexcept {
    typename MemberFunction<std::remove_cvref_t<decltype(Fn)>>::Class object;
    return invoke_member<Fn>(&object, ctx, args, count, out);
}

/// The functions `ACKEE_RULE_FUNCTION` registered.
inline std::vector<FunctionEntry>& rule_function_registry() {
    static std::vector<FunctionEntry> entries;
    return entries;
}

template <auto Fn>
struct RuleFunctionRegistrar {
    RuleFunctionRegistrar(const char* name, const FunctionOptions& options) {
        FunctionEntry entry = make_function<Fn>(name, options);
        entry.invoke = &invoke_rule<Fn>;
        rule_function_registry().push_back(std::move(entry));
    }
};

struct EventEntry {
    const char* name;
    std::vector<AckeeParamInfo> params;
    std::vector<void (*)(TypeRegistry&)> register_types;
};

template <class T>
struct EventParam {
    const char* name;
};

template <class T>
constexpr std::uint32_t param_type(const EventParam<T>&) noexcept { return ValueTraits<T>::type; }
template <class T>
const char* param_type_name(const EventParam<T>&) noexcept { return ValueTraits<T>::type_name(); }
template <class T>
void (*param_register(const EventParam<T>&))(TypeRegistry&) { return &ValueTraits<T>::register_types; }

/// An event's parameters, for ACKEE_EVENT (which adds the name).
template <class... Params>
[[nodiscard]] EventEntry event_params(const Params&... params) {
    EventEntry entry{nullptr, {}, {}};
    ((entry.params.push_back(AckeeParamInfo{params.name, param_type(params), 0, param_type_name(params)}),
      entry.register_types.push_back(param_register(params))),
     ...);
    return entry;
}

[[nodiscard]] inline EventEntry make_event(const char* name, EventEntry entry) {
    entry.name = name;
    return entry;
}

struct FunctionList {
    std::vector<FunctionEntry> entries;
    template <class... Entries>
    void add_all(Entries&&... functions) { (entries.push_back(std::forward<Entries>(functions)), ...); }
};

struct EventList {
    std::vector<EventEntry> entries;
    template <class... Entries>
    void add_all(Entries&&... events) { (entries.push_back(std::forward<Entries>(events)), ...); }
};

} // namespace detail

/// Function options for ACKEE_FUNCTION.
inline constexpr detail::FunctionFlagModifier pure{ACKEE_FUNCTION_PURE};
inline constexpr detail::FunctionFlagModifier graph{ACKEE_FUNCTION_GRAPH_CALLABLE};
inline constexpr detail::FunctionFlagModifier server{ACKEE_FUNCTION_RPC_SERVER};
inline constexpr detail::FunctionFlagModifier client{ACKEE_FUNCTION_RPC_CLIENT};
inline constexpr detail::FunctionFlagModifier multicast{ACKEE_FUNCTION_RPC_MULTICAST};
inline constexpr detail::FunctionFlagModifier reliable{ACKEE_FUNCTION_RELIABLE};

/// Names a function's parameters (C++ can't see them): `ackee::params("speed", "count")`.
template <class... Names>
    requires(std::convertible_to<Names, const char*> && ...) && (sizeof...(Names) <= 16)
[[nodiscard]] constexpr detail::ParamNamesModifier params(const Names&... names) noexcept {
    detail::ParamNamesModifier modifier{};
    ((modifier.names[modifier.count++] = names), ...);
    return modifier;
}

/// An event parameter for ACKEE_EVENT: `ackee::param<float>("speed")`.
template <class T>
    requires detail::FunctionValue<T>
[[nodiscard]] constexpr detail::EventParam<T> param(const char* name) noexcept {
    return {name};
}

namespace detail {

template <class T>
concept HasFunctions = requires(FunctionList& list) { T::ackee_register_functions(list); };

template <class T>
concept HasEvents = requires(EventList& list) { T::ackee_register_events(list); };

template <class T, bool = HasFunctions<T>>
struct FunctionsOf {
    static void register_all(FunctionList&) {}
};

template <class T>
struct FunctionsOf<T, true> {
    static void register_all(FunctionList& list) { T::ackee_register_functions(list); }
};

template <class T, bool = HasEvents<T>>
struct EventsOf {
    static void register_all(EventList&) {}
};

template <class T>
struct EventsOf<T, true> {
    static void register_all(EventList& list) { T::ackee_register_events(list); }
};

/// Options for `ACKEE_REGISTER`. `component_flags()` with none gives 0.
enum ComponentOption : std::uint32_t {
    parallel_option = ACKEE_COMPONENT_PARALLEL,
};

inline constexpr std::uint32_t component_flags() { return 0; }
template <class... Options>
inline constexpr std::uint32_t component_flags(Options... options) {
    return (static_cast<std::uint32_t>(options) | ... | 0u);
}

template <class T>
struct Registrar {
    explicit Registrar(std::uint32_t flags = 0) {
        registry().push_back(ComponentEntry{
            T::ackee_type_name,
            sizeof(T),
            alignof(T),
            &Trampolines<T>::collect_fields,
            &Trampolines<T>::construct,
            &Trampolines<T>::destruct,
            &Trampolines<T>::on_begin_play,
            &Trampolines<T>::on_tick,
            &Trampolines<T>::on_end_play,
            &Trampolines<T>::on_fixed_tick,
            &FunctionsOf<T>::register_all,
            &EventsOf<T>::register_all,
            &Trampolines<T>::on_rep_notify,
            &Trampolines<T>::on_client_connected,
            &Trampolines<T>::on_client_disconnected,
            flags,
            &requirements_of<T>,
        });
    }
};

/// The name `C` registered `function` under, or null when it is not one of its functions.
template <class C, class F>
const char* rpc_function_name(F function) {
    static const std::vector<FunctionEntry> entries = [] {
        FunctionList list;
        FunctionsOf<C>::register_all(list);
        return std::move(list.entries);
    }();
    for (const FunctionEntry& entry : entries) {
        if (entry.member_type == &member_type_tag<F> && entry.same_member != nullptr && entry.same_member(&function)) {
            return entry.name;
        }
    }
    return nullptr;
}

/// ACKEE_RPC's check that an RPC kind was given.
[[nodiscard]] constexpr bool has_rpc_kind(const FunctionOptions& options) noexcept {
    return (options.flags & (ACKEE_FUNCTION_RPC_SERVER | ACKEE_FUNCTION_RPC_CLIENT | ACKEE_FUNCTION_RPC_MULTICAST)) != 0;
}

[[nodiscard]] inline const char* toolchain_name() {
#if defined(__clang__)
    return "clang " __clang_version__;
#elif defined(__GNUC__)
    return "GCC " __VERSION__;
#elif defined(_MSC_VER)
    static const std::string name = "MSVC " + std::to_string(_MSC_FULL_VER);
    return name.c_str();
#else
    return "unknown C++ compiler";
#endif
}

/// The tests `ACKEE_TEST` registered (ABI 1.30), in registration order.
/// A data component or module resource `ACKEE_DATA` or `ACKEE_RESOURCE` registered (ABI 1.52).
struct DataEntry {
    std::string name;
    std::size_t size = 0;
    std::size_t align = 1;
    void (*collect)(std::vector<AckeeFieldInfo>&, std::vector<AckeeFieldExt>&, TypeRegistry&) = nullptr;
    std::vector<unsigned char> (*defaults)() = nullptr;
    std::uint32_t flags = 0;
};

/// A system `ACKEE_SYSTEM` registered (ABI 1.52).
struct SystemEntry {
    std::string name;
    std::uint32_t stage = ACKEE_STAGE_UPDATE;
    std::uint32_t flags = 0;
    std::vector<std::string> before;
    std::vector<std::string> after;
    /// The engine system it runs in place of (ABI 1.56), or empty.
    std::string replaces;
    /// What makes it run (ABI 1.58): an `ACKEE_TRIGGER_*` constant and its subject.
    std::uint32_t trigger = ACKEE_TRIGGER_EVERY_RUN;
    std::string trigger_subject;
    std::vector<std::vector<std::pair<std::string, std::uint32_t>>> queries;
    std::vector<std::pair<std::string, bool>> resources;
    AckeeStatus (*run)(const AckeeSystemContext*) noexcept = nullptr;
};

inline std::vector<DataEntry>& data_registry() {
    static std::vector<DataEntry> entries;
    return entries;
}
inline std::vector<DataEntry>& resource_registry() {
    static std::vector<DataEntry> entries;
    return entries;
}
inline std::vector<SystemEntry>& system_registry() {
    static std::vector<SystemEntry> entries;
    return entries;
}

inline std::vector<AckeeTestInfo>& test_registry() {
    static std::vector<AckeeTestInfo> tests;
    return tests;
}

/// What `ACKEE_TEST` leaves behind: a test in the registry.
struct TestRegistrar {
    TestRegistrar(const char* name, const char* scene, const char* replay, std::uint32_t frames) {
        test_registry().push_back(AckeeTestInfo{name, name, scene, replay, frames});
    }
};

/// Builds (once) the description returned by `ackee_module_init`.
[[nodiscard]] inline const AckeeModuleDesc* build_module_desc(const AckeeApi* api, const char* module_name) {
    api_storage() = api;
    struct ComponentTables {
        std::vector<AckeeFieldInfo> fields;
        std::vector<AckeeFieldExt> field_exts;
        FunctionList functions;
        std::vector<AckeeFunctionInfo> function_infos;
        EventList events;
        std::vector<AckeeEventInfo> event_infos;
        std::vector<AckeeRequirementInfo> requirements;
    };
    static std::deque<ComponentTables> tables;
    static TypeRegistry types;
    static std::vector<AckeeComponentInfo> components;
    static std::vector<AckeeComponentExt> component_exts;
    static AckeeModuleExt ext{};
    static AckeeModuleDesc desc{};
    static bool built = false;
    if (!built) {
        const std::vector<ComponentEntry>& entries = registry();
        components.reserve(entries.size());
        component_exts.reserve(entries.size());
        for (const ComponentEntry& e : entries) {
            ComponentTables& t = tables.emplace_back();
            try {
                e.collect_fields(t.fields, t.field_exts, types);
                if (e.register_functions != nullptr) {
                    e.register_functions(t.functions);
                }
                if (e.register_events != nullptr) {
                    e.register_events(t.events);
                }
            } catch (...) {
                // One broken component (e.g. a throwing constructor) must not take the module down.
                report_current_exception(e.name, "constructor (during registration; component skipped)");
                tables.pop_back();
                continue;
            }
            for (FunctionEntry& function : t.functions.entries) {
                function.register_types(types);
                t.function_infos.push_back(AckeeFunctionInfo{
                    function.name,
                    function.flags,
                    static_cast<std::uint32_t>(function.params.size()),
                    function.params.data(),
                    function.return_type,
                    0,
                    function.return_type_name,
                    function.invoke,
                });
            }
            for (EventEntry& event : t.events.entries) {
                for (const auto register_param : event.register_types) {
                    register_param(types);
                }
                t.event_infos.push_back(AckeeEventInfo{
                    event.name,
                    static_cast<std::uint32_t>(event.params.size()),
                    0,
                    event.params.data(),
                });
            }
            components.push_back(AckeeComponentInfo{
                e.name,
                e.size,
                e.align,
                t.fields.data(),
                static_cast<std::uint32_t>(t.fields.size()),
                e.construct,
                e.destruct,
                e.on_begin_play,
                e.on_tick,
                e.on_end_play,
            });
            AckeeComponentExt component_ext{};
            component_ext.on_fixed_tick = e.on_fixed_tick;
            component_ext.on_rep_notify = e.on_rep_notify;
            component_ext.on_client_connected = e.on_client_connected;
            component_ext.on_client_disconnected = e.on_client_disconnected;
            component_ext.field_ext_size = static_cast<std::uint32_t>(sizeof(AckeeFieldExt));
            component_ext.function_count = static_cast<std::uint32_t>(t.function_infos.size());
            component_ext.field_ext = t.field_exts.data();
            component_ext.function_size = static_cast<std::uint32_t>(sizeof(AckeeFunctionInfo));
            component_ext.event_count = static_cast<std::uint32_t>(t.event_infos.size());
            component_ext.functions = t.function_infos.data();
            component_ext.event_size = static_cast<std::uint32_t>(sizeof(AckeeEventInfo));
            component_ext.events = t.event_infos.data();
            component_ext.flags = e.flags;
            // ABI 1.49: what it requires, named by the strings `ACKEE_REQUIRE` keeps.
            for (const std::string& name : e.requirements()) {
                t.requirements.push_back(AckeeRequirementInfo{AckeeStr{name.data(), name.size()}});
            }
            component_ext.requirement_count = static_cast<std::uint32_t>(t.requirements.size());
            component_ext.requirement_size = static_cast<std::uint32_t>(sizeof(AckeeRequirementInfo));
            component_ext.requirements = t.requirements.empty() ? nullptr : t.requirements.data();
            component_exts.push_back(component_ext);
        }
        ext.struct_size = static_cast<std::uint32_t>(sizeof(AckeeModuleExt));
        ext.component_ext_size = static_cast<std::uint32_t>(sizeof(AckeeComponentExt));
        ext.component_ext = component_exts.data();
        ext.enum_count = static_cast<std::uint32_t>(types.enums().size());
        ext.enum_info_size = static_cast<std::uint32_t>(sizeof(AckeeEnumInfo));
        ext.enums = types.enums().data();
        ext.struct_count = static_cast<std::uint32_t>(types.structs().size());
        ext.struct_info_size = static_cast<std::uint32_t>(sizeof(AckeeStructInfo));
        ext.structs = types.structs().data();
        ext.test_count = static_cast<std::uint32_t>(test_registry().size());
        ext.test_info_size = static_cast<std::uint32_t>(sizeof(AckeeTestInfo));
        ext.tests = test_registry().empty() ? nullptr : test_registry().data();

        // ABI 1.52: data components, resources and systems.
        struct DataTables {
            std::vector<AckeeFieldInfo> fields;
            std::vector<AckeeFieldExt> exts;
            std::vector<unsigned char> defaults;
        };
        static std::deque<DataTables> data_tables;
        static std::vector<AckeeDataInfo> data_infos;
        static std::vector<AckeeDataInfo> resource_infos;
        const auto describe = [&](const DataEntry& entry) {
            DataTables& t = data_tables.emplace_back();
            entry.collect(t.fields, t.exts, types);
            t.defaults = entry.defaults();
            return AckeeDataInfo{
                entry.name.c_str(),
                entry.size,
                entry.align,
                t.fields.data(),
                static_cast<std::uint32_t>(t.fields.size()),
                static_cast<std::uint32_t>(sizeof(AckeeFieldExt)),
                t.exts.data(),
                t.defaults.data(),
                entry.flags,
                0,
            };
        };
        for (const DataEntry& entry : data_registry()) {
            data_infos.push_back(describe(entry));
        }
        for (const DataEntry& entry : resource_registry()) {
            resource_infos.push_back(describe(entry));
        }
        struct SystemTables {
            std::vector<AckeeStr> before;
            std::vector<AckeeStr> after;
            std::deque<std::vector<AckeeTermInfo>> terms;
            std::vector<AckeeQueryInfo> queries;
            std::vector<AckeeResourceAccess> resources;
        };
        static std::deque<SystemTables> system_tables;
        static std::vector<AckeeSystemInfo> system_infos;
        const auto str = [](const std::string& text) { return AckeeStr{text.data(), text.size()}; };
        for (const SystemEntry& entry : system_registry()) {
            SystemTables& t = system_tables.emplace_back();
            for (const std::string& label : entry.before) {
                t.before.push_back(str(label));
            }
            for (const std::string& label : entry.after) {
                t.after.push_back(str(label));
            }
            for (const auto& query : entry.queries) {
                std::vector<AckeeTermInfo>& terms = t.terms.emplace_back();
                for (const auto& [name, access] : query) {
                    terms.push_back(AckeeTermInfo{str(name), access, 0});
                }
                t.queries.push_back(AckeeQueryInfo{terms.data(), static_cast<std::uint32_t>(terms.size()),
                                                   static_cast<std::uint32_t>(sizeof(AckeeTermInfo))});
            }
            for (const auto& [name, write] : entry.resources) {
                t.resources.push_back(AckeeResourceAccess{str(name), write ? 1u : 0u, 0});
            }
            system_infos.push_back(AckeeSystemInfo{
                entry.name.c_str(),
                entry.stage,
                entry.flags,
                t.before.data(),
                static_cast<std::uint32_t>(t.before.size()),
                static_cast<std::uint32_t>(t.after.size()),
                t.after.data(),
                t.queries.data(),
                static_cast<std::uint32_t>(t.queries.size()),
                static_cast<std::uint32_t>(sizeof(AckeeQueryInfo)),
                t.resources.data(),
                static_cast<std::uint32_t>(t.resources.size()),
                static_cast<std::uint32_t>(sizeof(AckeeResourceAccess)),
                entry.run,
                entry.replaces.empty() ? AckeeStr{nullptr, 0} : str(entry.replaces),
                entry.trigger,
                0,
                str(entry.trigger_subject),
            });
        }
        ext.data_count = static_cast<std::uint32_t>(data_infos.size());
        ext.data_info_size = static_cast<std::uint32_t>(sizeof(AckeeDataInfo));
        ext.data = data_infos.empty() ? nullptr : data_infos.data();
        ext.system_count = static_cast<std::uint32_t>(system_infos.size());
        ext.system_info_size = static_cast<std::uint32_t>(sizeof(AckeeSystemInfo));
        ext.systems = system_infos.empty() ? nullptr : system_infos.data();
        ext.resource_count = static_cast<std::uint32_t>(resource_infos.size());
        ext.resource_info_size = static_cast<std::uint32_t>(sizeof(AckeeDataInfo));
        ext.resources = resource_infos.empty() ? nullptr : resource_infos.data();
        // ABI 1.59: the functions rules declared in data call.
        static std::vector<AckeeFunctionInfo> rule_functions;
        for (FunctionEntry& function : rule_function_registry()) {
            function.register_types(types);
            rule_functions.push_back(AckeeFunctionInfo{
                function.name,
                function.flags,
                static_cast<std::uint32_t>(function.params.size()),
                function.params.data(),
                function.return_type,
                0,
                function.return_type_name,
                function.invoke,
            });
        }
        ext.function_count = static_cast<std::uint32_t>(rule_functions.size());
        ext.function_size = static_cast<std::uint32_t>(sizeof(AckeeFunctionInfo));
        ext.functions = rule_functions.empty() ? nullptr : rule_functions.data();
        // The enum and struct tables last: data fields add to them.
        ext.enum_count = static_cast<std::uint32_t>(types.enums().size());
        ext.enums = types.enums().data();
        ext.struct_count = static_cast<std::uint32_t>(types.structs().size());
        ext.structs = types.structs().data();
        desc = AckeeModuleDesc{
            ACKEE_API_VERSION_MAJOR,
            ACKEE_API_VERSION_MINOR,
            module_name,
            ACKEE_LANGUAGE_CPP,
            static_cast<std::uint32_t>(ACKEE_CPLUSPLUS),
            toolchain_name(),
            components.data(),
            static_cast<std::uint32_t>(components.size()),
            &ext,
        };
        built = true;
    }
    return &desc;
}

} // namespace detail
/// Option for `ACKEE_REGISTER`: this type's ticks may run on several threads at once.
/// See the macro's documentation for what the type is promising.
inline constexpr detail::ComponentOption parallel = detail::parallel_option;

} // namespace ackee
