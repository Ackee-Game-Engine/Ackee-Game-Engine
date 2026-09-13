// Ackee C++ SDK — components, properties, engine access and module registration.
//
// Include <ackee/ackee.hpp> (headers) or `import ackee;` plus <ackee/macros.hpp> (modules).
#pragma once

#include "config.hpp"
#include "math.hpp"
#include "version.hpp"

#include <concepts>
#include <cstddef>
#include <cstdint>
#include <exception>
#include <format>
#include <new>
#include <optional>
#include <stdexcept>
#include <string>
#include <string_view>
#include <type_traits>
#include <utility>
#include <vector>

namespace ackee {

// ----- Entities, keys, logging -------------------------------------------------------------

class Entity {
public:
    constexpr Entity() noexcept = default;
    constexpr explicit Entity(AckeeEntity raw) noexcept : raw_(raw) {}

    [[nodiscard]] constexpr std::uint32_t index() const noexcept { return raw_.index; }
    [[nodiscard]] constexpr std::uint32_t generation() const noexcept { return raw_.generation; }
    [[nodiscard]] constexpr AckeeEntity raw() const noexcept { return raw_; }

    friend constexpr bool operator==(const Entity& a, const Entity& b) noexcept {
        return a.raw_.index == b.raw_.index && a.raw_.generation == b.raw_.generation;
    }

private:
    AckeeEntity raw_{};
};

enum class Key : std::uint32_t {
    A = ACKEE_KEY_A, B = ACKEE_KEY_B, C = ACKEE_KEY_C, D = ACKEE_KEY_D, E = ACKEE_KEY_E,
    F = ACKEE_KEY_F, G = ACKEE_KEY_G, H = ACKEE_KEY_H, I = ACKEE_KEY_I, J = ACKEE_KEY_J,
    K = ACKEE_KEY_K, L = ACKEE_KEY_L, M = ACKEE_KEY_M, N = ACKEE_KEY_N, O = ACKEE_KEY_O,
    P = ACKEE_KEY_P, Q = ACKEE_KEY_Q, R = ACKEE_KEY_R, S = ACKEE_KEY_S, T = ACKEE_KEY_T,
    U = ACKEE_KEY_U, V = ACKEE_KEY_V, W = ACKEE_KEY_W, X = ACKEE_KEY_X, Y = ACKEE_KEY_Y,
    Z = ACKEE_KEY_Z,
    Digit0 = ACKEE_KEY_DIGIT_0, Digit1 = ACKEE_KEY_DIGIT_1, Digit2 = ACKEE_KEY_DIGIT_2,
    Digit3 = ACKEE_KEY_DIGIT_3, Digit4 = ACKEE_KEY_DIGIT_4, Digit5 = ACKEE_KEY_DIGIT_5,
    Digit6 = ACKEE_KEY_DIGIT_6, Digit7 = ACKEE_KEY_DIGIT_7, Digit8 = ACKEE_KEY_DIGIT_8,
    Digit9 = ACKEE_KEY_DIGIT_9,
    Space = ACKEE_KEY_SPACE, Enter = ACKEE_KEY_ENTER, Escape = ACKEE_KEY_ESCAPE,
    Tab = ACKEE_KEY_TAB, Backspace = ACKEE_KEY_BACKSPACE,
    Left = ACKEE_KEY_LEFT, Right = ACKEE_KEY_RIGHT, Up = ACKEE_KEY_UP, Down = ACKEE_KEY_DOWN,
    ShiftLeft = ACKEE_KEY_SHIFT_LEFT, ShiftRight = ACKEE_KEY_SHIFT_RIGHT,
    ControlLeft = ACKEE_KEY_CONTROL_LEFT, ControlRight = ACKEE_KEY_CONTROL_RIGHT,
    AltLeft = ACKEE_KEY_ALT_LEFT, AltRight = ACKEE_KEY_ALT_RIGHT,
};

enum class MouseButton : std::uint32_t {
    Left = ACKEE_MOUSE_LEFT,
    Right = ACKEE_MOUSE_RIGHT,
    Middle = ACKEE_MOUSE_MIDDLE,
};

/// Horizontal alignment of UI text relative to its position.
enum class Align : std::uint32_t {
    Left = ACKEE_ALIGN_LEFT,
    Center = ACKEE_ALIGN_CENTER,
    Right = ACKEE_ALIGN_RIGHT,
};

/// Width of a line of UI text in UI units (the UI font is monospace).
[[nodiscard]] constexpr float text_width(std::string_view text, float size) noexcept {
    std::size_t characters = 0;
    for (const char c : text) {
        // Count UTF-8 sequence starts, not continuation bytes.
        if ((static_cast<unsigned char>(c) & 0xC0) != 0x80) {
            ++characters;
        }
    }
    return static_cast<float>(characters) * 0.6021f * size;
}

/// Times a region in the engine's profiler until destroyed. See `Component::profile`.
class ProfileScope {
public:
    ProfileScope(const AckeeApi& api, void* host) noexcept : api_(&api), host_(host) {}
    ProfileScope(const ProfileScope&) = delete;
    ProfileScope& operator=(const ProfileScope&) = delete;
    ~ProfileScope() { api_->profile_end(host_); }

private:
    const AckeeApi* api_;
    void* host_;
};

enum class LogLevel : std::uint32_t {
    Trace = ACKEE_LOG_TRACE,
    Debug = ACKEE_LOG_DEBUG,
    Info = ACKEE_LOG_INFO,
    Warn = ACKEE_LOG_WARN,
    Error = ACKEE_LOG_ERROR,
};

namespace detail {

inline const AckeeApi*& api_storage() noexcept {
    static const AckeeApi* api = nullptr;
    return api;
}

} // namespace detail

/// Writes a message to the engine log. Safe to call anywhere once the module is loaded.
inline void log(LogLevel level, std::string_view message) noexcept {
    if (const AckeeApi* api = detail::api_storage()) {
        api->log(nullptr, static_cast<std::uint32_t>(level), message.data(), message.size());
    }
}

template <class... Args>
void log_info(std::format_string<Args...> fmt, Args&&... args) {
    log(LogLevel::Info, std::format(fmt, std::forward<Args>(args)...));
}

template <class... Args>
void log_warn(std::format_string<Args...> fmt, Args&&... args) {
    log(LogLevel::Warn, std::format(fmt, std::forward<Args>(args)...));
}

template <class... Args>
void log_error(std::format_string<Args...> fmt, Args&&... args) {
    log(LogLevel::Error, std::format(fmt, std::forward<Args>(args)...));
}

// ----- Properties --------------------------------------------------------------------------

/// Types a reflected property can have.
template <class T>
concept PropertyValue =
    std::same_as<T, bool> || std::same_as<T, std::int32_t> || std::same_as<T, std::int64_t> ||
    std::same_as<T, std::uint32_t> || std::same_as<T, std::uint64_t> || std::same_as<T, float> ||
    std::same_as<T, double> || std::same_as<T, Vec3> || std::same_as<T, Quat>;

namespace detail {

template <PropertyValue T>
[[nodiscard]] constexpr std::uint32_t property_type_id() noexcept {
    if (std::same_as<T, bool>) return ACKEE_PROPERTY_BOOL;
    if (std::same_as<T, std::int32_t>) return ACKEE_PROPERTY_I32;
    if (std::same_as<T, std::int64_t>) return ACKEE_PROPERTY_I64;
    if (std::same_as<T, std::uint32_t>) return ACKEE_PROPERTY_U32;
    if (std::same_as<T, std::uint64_t>) return ACKEE_PROPERTY_U64;
    if (std::same_as<T, float>) return ACKEE_PROPERTY_F32;
    if (std::same_as<T, double>) return ACKEE_PROPERTY_F64;
    if (std::same_as<T, Vec3>) return ACKEE_PROPERTY_VEC3;
    return ACKEE_PROPERTY_QUAT;
}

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

/// Records property addresses while a prototype object is being constructed.
struct FieldCollector {
    std::vector<AckeeFieldInfo>* fields = nullptr;
    std::uintptr_t begin = 0;
    std::size_t size = 0;

    void add(const char* name, std::uint32_t type, const void* address) {
        const auto addr = reinterpret_cast<std::uintptr_t>(address);
        if (addr >= begin && addr < begin + size) {
            fields->push_back(AckeeFieldInfo{name, type, static_cast<std::uint32_t>(addr - begin)});
        }
    }
};

inline FieldCollector*& active_collector() noexcept {
    thread_local FieldCollector* collector = nullptr;
    return collector;
}

} // namespace detail

/// A reflected member. Declare with `ACKEE_PROPERTY(float, speed) = 1.0f;`.
///
/// Behaves like a `T` (implicit conversion, assignment, compound assignment). Reflected
/// properties show up in the editor and keep their values across hot reloads.
template <PropertyValue T, detail::FixedString Name>
class Property {
public:
    Property() : value_{} { track(); }
    Property(const T& value) : value_(value) { track(); } // NOLINT(google-explicit-constructor)
    Property(const Property& other) : value_(other.value_) { track(); }

    Property& operator=(const Property& other) {
        value_ = other.value_;
        return *this;
    }
    Property& operator=(const T& value) {
        value_ = value;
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
        if (detail::FieldCollector* collector = detail::active_collector()) {
            collector->add(Name.data, detail::property_type_id<T>(), &value_);
        }
    }

    T value_;
};

// ----- Components --------------------------------------------------------------------------

class Component;
class TransformRef;

namespace detail {
struct ComponentAccess;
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

protected:
    [[nodiscard]] Entity entity() const { return Entity{context().entity}; }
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
        std::vector<AckeeEntity> raw(16);
        std::uint32_t count = api().overlaps(context().host, context().entity, raw.data(), 16);
        if (count > raw.size()) {
            raw.resize(count);
            count = api().overlaps(context().host, context().entity, raw.data(), count);
        }
        std::vector<Entity> entities;
        entities.reserve(count);
        for (std::uint32_t i = 0; i < count && i < raw.size(); ++i) {
            entities.emplace_back(raw[i]);
        }
        return entities;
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

    // ----- ABI 1.1: sound, status, prefabs, saves --------------------------------------------

    /// Plays a sound file relative to the game's asset directory. `volume` is linear.
    void play_sound(std::string_view path, float volume = 1.0f) {
        api().play_sound(context().host, path.data(), path.size(), volume);
    }
    /// Replaces the status line shown by the player.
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
};

struct ComponentEntry {
    const char* name;
    std::size_t size;
    std::size_t align;
    void (*collect_fields)(std::vector<AckeeFieldInfo>&);
    AckeeStatus (*construct)(void*);
    void (*destruct)(void*);
    AckeeStatus (*on_begin_play)(void*, const AckeeContext*);
    AckeeStatus (*on_tick)(void*, const AckeeContext*, float);
    AckeeStatus (*on_end_play)(void*, const AckeeContext*);
    AckeeStatus (*on_fixed_tick)(void*, const AckeeContext*, float);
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

    /// Builds a prototype object and records where its properties live.
    static void collect_fields(std::vector<AckeeFieldInfo>& fields) {
        const std::align_val_t align{alignof(T)};
        void* buffer = ::operator new(sizeof(T), align);
        FieldCollector collector{&fields, reinterpret_cast<std::uintptr_t>(buffer), sizeof(T)};
        active_collector() = &collector;
        try {
            T* prototype = ::new (buffer) T();
            active_collector() = nullptr;
            prototype->~T();
        } catch (...) {
            active_collector() = nullptr;
            ::operator delete(buffer, align);
            throw;
        }
        ::operator delete(buffer, align);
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

template <class T>
struct Registrar {
    Registrar() {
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
        });
    }
};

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

/// Builds (once) the description returned by `ackee_module_init`.
[[nodiscard]] inline const AckeeModuleDesc* build_module_desc(const AckeeApi* api, const char* module_name) {
    api_storage() = api;
    static std::vector<std::vector<AckeeFieldInfo>> fields;
    static std::vector<AckeeComponentInfo> components;
    static std::vector<AckeeComponentExt> component_exts;
    static AckeeModuleExt ext{};
    static AckeeModuleDesc desc{};
    static bool built = false;
    if (!built) {
        const std::vector<ComponentEntry>& entries = registry();
        fields.resize(entries.size());
        components.reserve(entries.size());
        component_exts.reserve(entries.size());
        for (std::size_t i = 0; i < entries.size(); ++i) {
            const ComponentEntry& e = entries[i];
            try {
                e.collect_fields(fields[i]);
            } catch (...) {
                // One broken component (e.g. a throwing constructor) must not take the module down.
                report_current_exception(e.name, "constructor (during registration; component skipped)");
                continue;
            }
            components.push_back(AckeeComponentInfo{
                e.name,
                e.size,
                e.align,
                fields[i].data(),
                static_cast<std::uint32_t>(fields[i].size()),
                e.construct,
                e.destruct,
                e.on_begin_play,
                e.on_tick,
                e.on_end_play,
            });
            component_exts.push_back(AckeeComponentExt{e.on_fixed_tick});
        }
        ext = AckeeModuleExt{
            static_cast<std::uint32_t>(sizeof(AckeeModuleExt)),
            static_cast<std::uint32_t>(sizeof(AckeeComponentExt)),
            component_exts.data(),
        };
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
} // namespace ackee
