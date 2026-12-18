// C++ probe module used by ackee_script_host tests.
#include <ackee/ackee.hpp>

#include <array>
#include <cmath>
#include <cstring>
#include <format>
#include <cstdint>
#include <limits>
#include <optional>
#include <string_view>
#include <stdexcept>
#include <string>
#include <vector>

#if defined(PROBE_VARIANT_B)
inline constexpr bool variant_b = true;
#else
inline constexpr bool variant_b = false;
#endif

class CppProbe : public ackee::Component {
    ACKEE_COMPONENT(CppProbe)
public:
    ACKEE_PROPERTY(std::int32_t, ticks) = 0;
    ACKEE_PROPERTY(float, speed) = variant_b ? 2.0f : 1.0f;
    ACKEE_PROPERTY(bool, throw_on_tick) = false;
    ACKEE_PROPERTY(bool, saw_variant_b) = false;
    ACKEE_PROPERTY(std::int64_t, cplusplus) = 0;

    // Non-trivial members: the host must never move this object by copying bytes.
    std::string label = "a std::string long enough to live on the heap, not in the SSO buffer";
    std::vector<std::int32_t> history;

    void on_begin_play() override { transform()->translation.x += 100.0f; }

    void on_tick(float dt) override {
        ticks += 1;
        history.push_back(ticks);
        cplusplus = static_cast<std::int64_t>(ACKEE_CPLUSPLUS);
        if (label.size() < 40 || history.back() != ticks) {
            throw std::logic_error("object state corrupted");
        }
        if (throw_on_tick) {
            throw std::runtime_error("probe asked to throw");
        }
        saw_variant_b = variant_b;
        transform()->translation.y += speed * dt * (variant_b ? 10.0f : 1.0f);
    }

    void on_end_play() override {
        const ackee::Entity marker = spawn();
        set_transform(marker, ackee::Transform{{777.0f, static_cast<float>(ticks.get()), 0.0f}, {}, {1.0f, 1.0f, 1.0f}});
    }
};
ACKEE_REGISTER(CppProbe);

// Exercises ABI 1.3: fixed ticks and the transform hierarchy. Must behave exactly like
// `Rig` in probe_rust.
class CppRig : public ackee::Component {
    ACKEE_COMPONENT(CppRig)
public:
    ACKEE_PROPERTY(std::int32_t, fixed_ticks) = 0;
    ACKEE_PROPERTY(std::uint64_t, last_fixed_tick) = 0;
    ACKEE_PROPERTY(float, fixed_step) = 0.0f;
    ACKEE_PROPERTY(bool, parented) = false;
    ACKEE_PROPERTY(std::uint32_t, child_count) = 0;
    ACKEE_PROPERTY(float, child_world_y) = 0.0f;
    ACKEE_PROPERTY(float, child_local_y) = 0.0f;
    ACKEE_PROPERTY(bool, parent_matches) = false;

    void on_begin_play() override {
        const ackee::Entity me = entity();
        const ackee::Entity child = spawn();
        set_transform(child, ackee::Transform{});
        parented = set_parent(child, me, false);
        set_local_transform(child, ackee::Transform{{0.0f, 1.0f, 0.0f}, {}, {1.0f, 1.0f, 1.0f}});
    }

    void on_fixed_tick(float step) override {
        fixed_ticks += 1;
        last_fixed_tick = fixed_tick();
        fixed_step = step;
    }

    void on_tick(float) override {
        const ackee::Entity me = entity();
        const std::vector<ackee::Entity> children = children_of(me);
        child_count = static_cast<std::uint32_t>(children.size());
        if (!children.empty()) {
            const ackee::Entity child = children.front();
            const auto world = get_transform(child);
            const auto local = get_local_transform(child);
            child_world_y = world ? world->translation.y : -1.0f;
            child_local_y = local ? local->translation.y : -1.0f;
            parent_matches = parent_of(child) == std::optional<ackee::Entity>(me);
        }
    }
};
ACKEE_REGISTER(CppRig);

// Exercises ABI 1.5: forces and torques, angular velocity, layer masks, shape casts and
// joints, against the world `check_thruster` builds. Must behave exactly like `Thruster` in
// probe_rust.
class CppThruster : public ackee::Component {
    ACKEE_COMPONENT(CppThruster)
public:
    ACKEE_PROPERTY(std::int32_t, fixed_ticks) = 0;
    ACKEE_PROPERTY(float, speed_y) = 0.0f;
    ACKEE_PROPERTY(float, spin_z) = 0.0f;
    ACKEE_PROPERTY(std::uint32_t, layer_bits) = 0;
    ACKEE_PROPERTY(float, ray_all) = 0.0f;
    ACKEE_PROPERTY(float, ray_masked) = 0.0f;
    ACKEE_PROPERTY(float, cast_distance) = 0.0f;
    ACKEE_PROPERTY(bool, cast_inside) = false;
    ACKEE_PROPERTY(std::uint32_t, overlap_all) = 0;
    ACKEE_PROPERTY(std::uint32_t, overlap_debris) = 0;
    ACKEE_PROPERTY(float, kick_speed_x) = 0.0f;
    ACKEE_PROPERTY(float, kick_spin_z) = 0.0f;
    ACKEE_PROPERTY(float, kick_spin_y) = 0.0f;
    ACKEE_PROPERTY(bool, angular_set) = false;
    ACKEE_PROPERTY(bool, motor_set) = false;
    ACKEE_PROPERTY(float, door_angle) = 0.0f;

    void on_fixed_tick(float) override {
        fixed_ticks += 1;
        const ackee::Entity me = entity();
        add_force(me, {0.0f, 10.0f, 0.0f});
        add_torque(me, {0.0f, 0.0f, 1.0f});
        if (fixed_ticks != 1) {
            return;
        }
        if (const auto kicked = find_entity("Kicked")) {
            const auto transform = get_transform(*kicked);
            const ackee::Vec3 at = transform ? transform->translation : ackee::Vec3{};
            apply_impulse_at_point(*kicked, {2.0f, 0.0f, 0.0f}, at + ackee::Vec3{0.0f, 0.5f, 0.0f});
            const auto v = velocity(*kicked);
            kick_speed_x = v ? v->x : 0.0f;
            const auto w = angular_velocity(*kicked);
            kick_spin_z = w ? w->z : 0.0f;
            apply_torque_impulse(*kicked, {0.0f, 1.0f, 0.0f});
            const auto w2 = angular_velocity(*kicked);
            kick_spin_y = w2 ? w2->y : 0.0f;
            const ackee::Vec3 spin{1.0f, 2.0f, 3.0f};
            angular_set = set_angular_velocity(*kicked, spin) && angular_velocity(*kicked) == std::optional<ackee::Vec3>(spin);
        }
        if (const auto door = find_entity("Door")) {
            motor_set = set_joint_motor_target(*door, ackee::JointAxis::AngularX, 0.0f, 1.0f);
        }
    }

    void on_tick(float) override {
        const ackee::Entity me = entity();
        const auto v = velocity(me);
        speed_y = v ? v->y : 0.0f;
        const auto w = angular_velocity(me);
        spin_z = w ? w->z : 0.0f;
        layer_bits = layer_mask("ghost").bits;
        const ackee::Vec3 origin{10.0f, 0.5f, 0.0f};
        const auto all = raycast(origin, {0.0f, 0.0f, 1.0f}, 20.0f);
        ray_all = all ? all->distance : -1.0f;
        const auto masked = raycast_layers(origin, {0.0f, 0.0f, 1.0f}, 20.0f, std::nullopt, layer_mask("default"));
        ray_masked = masked ? masked->distance : -1.0f;
        if (const auto hit = shape_cast(ackee::Shape::ball(0.25f), {10.0f, 3.0f, 0.0f}, ackee::Quat::identity(),
                                        {0.0f, -1.0f, 0.0f}, 10.0f)) {
            cast_distance = hit->distance;
            cast_inside = hit->started_inside;
        } else {
            cast_distance = -1.0f;
        }
        if (const auto zone = find_entity("Zone")) {
            overlap_all = static_cast<std::uint32_t>(overlaps_of(*zone, ackee::LayerMask::all()).size());
            overlap_debris = static_cast<std::uint32_t>(overlaps_of(*zone, layer_mask("debris")).size());
        }
        if (const auto door = find_entity("Door")) {
            door_angle = joint_position(*door, ackee::JointAxis::AngularX).value_or(-1.0f);
        }
    }
};
ACKEE_REGISTER(CppThruster);

// Exercises ABI 1.6: ragdoll control of the `Doll` entity `check_puppet` builds. Must behave
// exactly like `Puppet` in probe_rust.
class CppPuppet : public ackee::Component {
    ACKEE_COMPONENT(CppPuppet)
public:
    ACKEE_PROPERTY(std::int32_t, fixed_ticks) = 0;
    ACKEE_PROPERTY(std::uint32_t, bone_count) = 0;
    ACKEE_PROPERTY(std::int32_t, head_index) = 0;
    ACKEE_PROPERTY(std::int32_t, tail_index) = 0;
    ACKEE_PROPERTY(bool, set_ok) = false;
    ACKEE_PROPERTY(bool, bad_mode_refused) = false;
    ACKEE_PROPERTY(float, hips_y_start) = 0.0f;
    ACKEE_PROPERTY(float, hips_y_end) = 0.0f;
    ACKEE_PROPERTY(std::uint32_t, hit_entity) = 0;
    ACKEE_PROPERTY(std::int32_t, hit_bone) = 0;
    ACKEE_PROPERTY(std::uint32_t, mode_before) = 0;
    ACKEE_PROPERTY(float, blend_before) = 0.0f;
    ACKEE_PROPERTY(std::uint32_t, mode_after) = 0;
    ACKEE_PROPERTY(bool, getting_up) = false;

    void on_fixed_tick(float) override {
        fixed_ticks += 1;
        const auto doll = find_entity("Doll");
        if (!doll) {
            return;
        }
        switch (fixed_ticks.get()) {
        case 1: {
            const auto state = ragdoll_state(*doll);
            bone_count = state ? state->bone_count : 0;
            const auto head = ragdoll_bone_index(*doll, "head");
            head_index = head ? static_cast<std::int32_t>(*head) : -1;
            const auto tail = ragdoll_bone_index(*doll, "tail");
            tail_index = tail ? static_cast<std::int32_t>(*tail) : -1;
            set_ok = ragdoll_set_strength(*doll, 0.0f, 0.0f) && ragdoll_set_mode(*doll, ackee::RagdollMode::Dynamic, 0.0f) &&
                     ragdoll_apply_impulse(*doll, static_cast<std::uint32_t>(std::max(head_index.get(), 0)),
                                           {40.0f, 0.0f, -20.0f}, {0.0f, 1.5f, 0.0f});
            bad_mode_refused = !ragdoll_set_mode(*doll, ackee::RagdollMode::Partial, 0.0f, "tail") &&
                               !ragdoll_apply_impulse(*doll, 99, {1.0f, 0.0f, 0.0f}, {});
            break;
        }
        case 2: {
            const auto hips = ragdoll_bone_transform(*doll, 0);
            hips_y_start = hips ? hips->translation.y : -1.0f;
            break;
        }
        case 120: {
            const auto transform = ragdoll_bone_transform(*doll, 0);
            const ackee::Vec3 hips = transform ? transform->translation : ackee::Vec3{-1.0f, -1.0f, -1.0f};
            hips_y_end = hips.y;
            if (const auto shot = raycast_bone(hips + ackee::Vec3{0.0f, 3.0f, 0.0f}, {0.0f, -1.0f, 0.0f}, 10.0f)) {
                hit_entity = shot->hit.entity.index();
                hit_bone = shot->bone ? static_cast<std::int32_t>(*shot->bone) : -1;
            }
            if (const auto state = ragdoll_state(*doll)) {
                mode_before = static_cast<std::uint32_t>(state->mode);
                blend_before = state->blend;
            }
            ragdoll_get_up(*doll, 0.5f);
            break;
        }
        case 121: {
            if (const auto state = ragdoll_state(*doll)) {
                mode_after = static_cast<std::uint32_t>(state->mode);
                getting_up = state->getting_up;
            }
            break;
        }
        default:
            break;
        }
    }
};
ACKEE_REGISTER(CppPuppet);

// Exercises reflection v2 (ABI 1.4). Must match `Inventory` in probe_rust property for
// property and function for function.
enum class Mood : std::int32_t { Calm = 0, Angry = 3, Sleepy = 7 };
ACKEE_ENUM(Mood, Calm, Angry, Sleepy);

// Types with commas need an alias inside ACKEE_PROPERTY.
using Slots = std::array<std::uint32_t, 3>;

struct Stats {
    ACKEE_STRUCT(Stats)
    ACKEE_PROPERTY(float, health, ackee::range(0.0, 100.0)) = 100.0f;
    ACKEE_PROPERTY(std::int32_t, level) = 1;
    ACKEE_PROPERTY(ackee::String, title) = "Rookie";
    ACKEE_PROPERTY(Mood, mood) = Mood::Calm;
};

class CppInventory : public ackee::Component {
    ACKEE_COMPONENT(CppInventory)
public:
    ACKEE_PROPERTY(ackee::String, owner, ackee::tooltip("Who owns it"), ackee::category("Identity")) = "Nobody";
    ACKEE_PROPERTY(ackee::AssetPath, icon, ackee::category("Identity")) = "textures/chest.png";
    ACKEE_PROPERTY(ackee::Array<ackee::String>, items) = ackee::Array<ackee::String>{"sword"};
    ACKEE_PROPERTY(ackee::Array<std::int32_t>, counts) = ackee::Array<std::int32_t>{1};
    ACKEE_PROPERTY(Mood, mood, ackee::notify("on_mood"), ackee::replicated) = Mood::Calm;
    ACKEE_PROPERTY(ackee::Entity, target);
    ACKEE_PROPERTY(Stats, stats);
    ACKEE_PROPERTY(ackee::Array<Stats>, history);
    ACKEE_PROPERTY(Slots, slots) = Slots{1, 2, 3};
    ACKEE_PROPERTY(ackee::Color, tint) = ackee::Color::white();
    ACKEE_PROPERTY(ackee::Vec2, offset) = ackee::Vec2{0.5f, -0.5f};
    ACKEE_PROPERTY(ackee::Vec4, plane) = ackee::Vec4{0.0f, 1.0f, 0.0f, 2.0f};
    ACKEE_PROPERTY(ackee::Mat4, basis);
    ACKEE_PROPERTY(std::uint32_t, cache, ackee::transient) = 0;
    ACKEE_PROPERTY(std::int64_t, gold, ackee::save_game, ackee::read_only) = 250;
    ACKEE_PROPERTY(double, secret, ackee::hidden, ackee::step(0.5)) = 0.25;
    ACKEE_PROPERTY(ackee::Vec3, velocity, ackee::quantize(-10.0, 10.0, 12));
    ACKEE_PROPERTY(bool, notified) = false;

    std::int32_t add_item(std::string_view name, std::int32_t count) {
        items->push_back(ackee::String(name));
        counts->push_back(count);
        Stats record = stats.get();
        record.level = static_cast<std::int32_t>(items->size());
        history->push_back(record);
        emit_event("item_added", name, count);
        return static_cast<std::int32_t>(items->size());
    }

    std::int32_t total() const {
        std::int32_t sum = 0;
        for (const std::int32_t count : counts.get()) {
            sum += count;
        }
        return sum;
    }

    Mood set_mood(Mood value) {
        const Mood previous = mood;
        mood = value;
        stats->mood = value;
        emit_event("mood_changed", value);
        return previous;
    }

    void on_mood() { notified = true; }

    ackee::Vec3 aim(ackee::Entity who, double scale, ackee::Vec3 direction) {
        target = who;
        return direction * static_cast<float>(scale);
    }

    std::int32_t total_of(ackee::Entity other, std::string_view component) {
        const auto result = call_function(other, component, "total");
        const auto value = result ? result->as<std::int32_t>() : std::nullopt;
        return value.value_or(-1);
    }

    bool copy_owner_from(ackee::Entity other, std::string_view component) {
        const auto value = get_field(other, component, "owner");
        const auto owner = value ? value->as<std::string>() : std::nullopt;
        if (!owner) {
            return false;
        }
        this->owner = *owner;
        return set_field(other, component, "gold", gold.get());
    }

    // Moves another entity up through its engine `Transform` and returns the length of its
    // engine `Name`, or -1 if something unexpected happened.
    std::int32_t lift(ackee::Entity other, float height) {
        const auto value = get_field(other, "Transform", "translation");
        const auto position = value ? value->as<ackee::Vec3>() : std::nullopt;
        if (!position) {
            return -1;
        }
        const ackee::Vec3 raised{position->x, position->y + height, position->z};
        if (!set_field(other, "Transform", "translation", raised) ||
            set_field(other, "Transform", "translation", height) || set_field(other, "Transform", "nope", height)) {
            return -1;
        }
        const auto name = get_field(other, "Name", "name");
        const auto text = name ? name->as<std::string>() : std::nullopt;
        return text ? static_cast<std::int32_t>(text->size()) : -1;
    }

    ACKEE_FUNCTIONS(
        ACKEE_FUNCTION(add_item, ackee::graph, ackee::params("name", "count")),
        ACKEE_FUNCTION(total, ackee::pure, ackee::graph),
        ACKEE_FUNCTION(set_mood, ackee::params("mood")),
        ACKEE_FUNCTION(on_mood),
        ACKEE_FUNCTION(aim, ackee::server, ackee::reliable, ackee::params("target", "scale", "direction")),
        ACKEE_FUNCTION(total_of, ackee::params("other", "component")),
        ACKEE_FUNCTION(copy_owner_from, ackee::params("other", "component")),
        ACKEE_FUNCTION(lift, ackee::params("other", "height")))

    ACKEE_EVENTS(
        ACKEE_EVENT(item_added, ackee::param<std::string_view>("name"), ackee::param<std::int32_t>("count")),
        ACKEE_EVENT(mood_changed, ackee::param<Mood>("mood")))
};
ACKEE_REGISTER(CppInventory);


// Networking from gameplay code (ABI 1.7); `probe_rust.Netter` does exactly the same.
class CppNetter : public ackee::Component {
    ACKEE_COMPONENT(CppNetter)
public:
    ACKEE_PROPERTY(std::uint32_t, mode) = 0;
    ACKEE_PROPERTY(bool, is_server) = false;
    ACKEE_PROPERTY(std::uint32_t, local_client) = 0;
    ACKEE_PROPERTY(bool, authority) = false;
    ACKEE_PROPERTY(bool, controlled) = false;
    ACKEE_PROPERTY(std::uint32_t, owner) = 0;
    ACKEE_PROPERTY(std::int32_t, health, ackee::replicated, ackee::notify("on_health")) = 0;
    ACKEE_PROPERTY(std::int32_t, health_notices) = 0;
    ACKEE_PROPERTY(std::int32_t, rep_notices) = 0;
    ACKEE_PROPERTY(ackee::String, notified_field);
    ACKEE_PROPERTY(std::int32_t, connected) = 0;
    ACKEE_PROPERTY(std::int32_t, disconnected) = 0;
    ACKEE_PROPERTY(std::uint32_t, last_client) = 0;
    ACKEE_PROPERTY(std::int32_t, pings) = 0;
    ACKEE_PROPERTY(std::int32_t, ping_total) = 0;

    void ping(std::int32_t amount) {
        pings += 1;
        ping_total += amount;
    }

    void on_health() { health_notices += 1; }

    void query() {
        const ackee::Entity me = entity();
        mode = static_cast<std::uint32_t>(net_mode());
        is_server = net_is_server();
        local_client = net_local_client().value_or(0);
        authority = net_has_authority(me);
        controlled = net_is_locally_controlled(me);
        owner = net_owner(me).value_or(0xFFFFFFFFu);
    }

    bool send_ping(std::int32_t amount) { return rpc(&CppNetter::ping, amount); }

    bool call_plain() { return net_call_rpc(entity(), "CppNetter", "on_health").has_value(); }

    bool give(std::uint32_t to) { return net_set_owner(entity(), to); }

    ackee::Entity spawn(std::string_view prefab, std::uint32_t to) {
        return net_spawn(prefab, {1.0f, 2.0f, 3.0f}, to).value_or(ackee::Entity{});
    }

    void on_rep_notify(std::string_view field) override {
        rep_notices += 1;
        notified_field = std::string(field);
    }
    void on_client_connected(std::uint32_t client) override {
        connected += 1;
        last_client = client;
    }
    void on_client_disconnected(std::uint32_t client) override {
        disconnected += 1;
        last_client = client;
    }

    ACKEE_FUNCTIONS(
        ACKEE_RPC(ping, ackee::server, ackee::reliable, ackee::params("amount")),
        ACKEE_FUNCTION(on_health),
        ACKEE_FUNCTION(query),
        ACKEE_FUNCTION(send_ping, ackee::params("amount")),
        ACKEE_FUNCTION(call_plain),
        ACKEE_FUNCTION(give, ackee::params("owner")),
        ACKEE_FUNCTION(spawn, ackee::params("prefab", "owner")))
};
ACKEE_REGISTER(CppNetter);

// Terrain queries from gameplay code (ABI 1.8), like `Surveyor` in the Rust probe.
class CppSurveyor : public ackee::Component {
    ACKEE_COMPONENT(CppSurveyor)
public:
    ACKEE_PROPERTY(bool, found) = false;
    ACKEE_PROPERTY(float, height) = 0.0f;
    ACKEE_PROPERTY(float, normal_x) = 0.0f;
    ACKEE_PROPERTY(float, normal_y) = 0.0f;
    ACKEE_PROPERTY(float, normal_z) = 0.0f;
    ACKEE_PROPERTY(std::int32_t, layer) = 0;
    ACKEE_PROPERTY(ackee::String, layer_name);

    void survey(float x, float z) {
        const auto ground = terrain_height_at(x, z);
        found = ground.has_value();
        height = ground.value_or(0.0f);
        const auto normal = terrain_normal_at(x, z).value_or(ackee::Vec3{0.0f, 0.0f, 0.0f});
        normal_x = normal.x;
        normal_y = normal.y;
        normal_z = normal.z;
        if (const auto hit = terrain_layer_at(x, z)) {
            layer = static_cast<std::int32_t>(hit->index);
            layer_name = hit->name;
        } else {
            layer = -1;
            layer_name = std::string();
        }
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(survey, ackee::params("x", "z")))
};
ACKEE_REGISTER(CppSurveyor);

// Every ABI 1.53 call from gameplay code, like `Chronicler` in the Rust probe: the same link's
// ends and the same clock read, in the same order, the same numbers reported.
class CppChronicler : public ackee::Component {
    ACKEE_COMPONENT(CppChronicler)
public:
    ACKEE_PROPERTY(bool, has) = false;
    ACKEE_PROPERTY(bool, found) = false;
    ACKEE_PROPERTY(float, start_x) = 0.0f;
    ACKEE_PROPERTY(float, start_y) = 0.0f;
    ACKEE_PROPERTY(float, start_z) = 0.0f;
    ACKEE_PROPERTY(float, end_x) = 0.0f;
    ACKEE_PROPERTY(float, end_y) = 0.0f;
    ACKEE_PROPERTY(float, end_z) = 0.0f;
    ACKEE_PROPERTY(float, span_y) = 0.0f;
    ACKEE_PROPERTY(std::int32_t, kind) = 0;
    ACKEE_PROPERTY(bool, bidirectional) = false;
    ACKEE_PROPERTY(bool, enabled) = false;
    ACKEE_PROPERTY(bool, joined) = false;
    ACKEE_PROPERTY(float, radius) = 0.0f;
    ACKEE_PROPERTY(float, cost) = 0.0f;
    ACKEE_PROPERTY(bool, off) = false;
    ACKEE_PROPERTY(bool, on_again) = false;
    ACKEE_PROPERTY(bool, nobody) = false;
    ACKEE_PROPERTY(bool, loose_found) = false;
    ACKEE_PROPERTY(bool, loose_joined) = false;
    ACKEE_PROPERTY(float, loose_end_y) = 0.0f;
    ACKEE_PROPERTY(bool, clock_found) = false;
    ACKEE_PROPERTY(bool, simulated) = false;
    ACKEE_PROPERTY(std::int32_t, offset) = 0;
    ACKEE_PROPERTY(std::int32_t, stamp_high) = 0;
    ACKEE_PROPERTY(std::uint32_t, stamp_low) = 0;
    ACKEE_PROPERTY(std::int32_t, year) = 0;
    ACKEE_PROPERTY(std::int32_t, month) = 0;
    ACKEE_PROPERTY(std::int32_t, day) = 0;
    ACKEE_PROPERTY(std::int32_t, hour) = 0;
    ACKEE_PROPERTY(std::int32_t, minute) = 0;
    ACKEE_PROPERTY(std::int32_t, second) = 0;
    ACKEE_PROPERTY(std::int32_t, weekday) = 0;
    ACKEE_PROPERTY(std::int32_t, local_hour) = 0;
    ACKEE_PROPERTY(std::int32_t, local_minute) = 0;
    ACKEE_PROPERTY(std::int32_t, since) = 0;
    ACKEE_PROPERTY(std::uint32_t, iso) = 0;

    void survey(float fx, float fy, float fz, float tx, float ty, float tz) {
        has = has_nav_link_ends() && has_clock();
        const ackee::Vec3 from{fx, fy, fz};
        const ackee::Vec3 to{tx, ty, tz};
        // The link's entity is the one the path names.
        std::optional<ackee::Entity> ladder;
        if (const auto human = nav_agent("human")) {
            if (const auto path = nav_path(*human, from, to)) {
                for (const ackee::NavPoint& point : path->points) {
                    if (point.link) {
                        ladder = point.link->entity;
                        break;
                    }
                }
            }
        }
        if (!ladder) {
            return;
        }
        const auto link = nav_link(*ladder);
        found = link.has_value();
        if (link) {
            start_x = link->start.x;
            start_y = link->start.y;
            start_z = link->start.z;
            end_x = link->end.x;
            end_y = link->end.y;
            end_z = link->end.z;
            span_y = link->span().y;
            kind = static_cast<std::int32_t>(link->kind);
            bidirectional = link->bidirectional;
            enabled = link->enabled;
            joined = link->joined;
            radius = link->radius;
            cost = link->cost;
        }
        const auto says_enabled = [&](bool wanted) {
            const auto now = nav_link(*ladder);
            return now.has_value() && now->enabled == wanted;
        };
        off = nav_set_link_enabled(*ladder, false) && says_enabled(false);
        on_again = nav_set_link_enabled(*ladder, true) && says_enabled(true);
        nobody = nav_link(ackee::Entity{AckeeEntity{0, 0}}).has_value();
        const auto own = nav_link(entity());
        loose_found = own.has_value();
        loose_joined = own.has_value() && own->joined;
        loose_end_y = own ? own->end.y : -1.0f;
    }

    void tell_time() {
        const auto now = clock();
        if (!now) {
            return;
        }
        clock_found = true;
        simulated = now->simulated;
        offset = now->utc_offset_seconds;
        stamp_high = static_cast<std::int32_t>(now->unix_seconds >> 32);
        stamp_low = static_cast<std::uint32_t>(now->unix_seconds);
        const ackee::DateTime utc = now->utc();
        year = utc.year;
        month = static_cast<std::int32_t>(utc.month);
        day = static_cast<std::int32_t>(utc.day);
        hour = static_cast<std::int32_t>(utc.hour);
        minute = static_cast<std::int32_t>(utc.minute);
        second = static_cast<std::int32_t>(utc.second);
        weekday = static_cast<std::int32_t>(utc.weekday);
        const ackee::DateTime local = now->local();
        local_hour = static_cast<std::int32_t>(local.hour);
        local_minute = static_cast<std::int32_t>(local.minute);
        since = static_cast<std::int32_t>(now->seconds_since(now->unix_seconds - 180));
        // FNV-1a over the text's bytes, as the Rust probe's `chronicler_hash`.
        const std::string text = local.iso_date() + " " + local.iso_time();
        std::uint32_t hash = 0x811c9dc5u;
        for (const char c : text) {
            hash = (hash ^ static_cast<std::uint8_t>(c)) * 0x01000193u;
        }
        iso = hash;
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(survey, ackee::params("fx", "fy", "fz", "tx", "ty", "tz")),
                    ACKEE_FUNCTION(tell_time))
};
ACKEE_REGISTER(CppChronicler);

// Every ABI 1.54 call from gameplay code, like `Handheld` in the Rust probe: the same calls in
// the same order, the same numbers reported.
class CppHandheld : public ackee::Component {
    ACKEE_COMPONENT(CppHandheld)
public:
    ACKEE_PROPERTY(bool, has) = false;
    ACKEE_PROPERTY(std::int32_t, touches) = 0;
    ACKEE_PROPERTY(std::int32_t, touch_id) = 0;
    ACKEE_PROPERTY(float, touch_x) = 0.0f;
    ACKEE_PROPERTY(float, touch_y) = 0.0f;
    ACKEE_PROPERTY(float, start_x) = 0.0f;
    ACKEE_PROPERTY(float, start_y) = 0.0f;
    ACKEE_PROPERTY(float, pressure) = 0.0f;
    ACKEE_PROPERTY(std::int32_t, gestures) = 0;
    ACKEE_PROPERTY(std::int32_t, gesture_kind) = 0;
    ACKEE_PROPERTY(float, gesture_x) = 0.0f;
    ACKEE_PROPERTY(float, gesture_y) = 0.0f;
    ACKEE_PROPERTY(float, inset_top) = 0.0f;
    ACKEE_PROPERTY(float, inset_bottom) = 0.0f;
    ACKEE_PROPERTY(std::int32_t, orientation) = 0;
    ACKEE_PROPERTY(bool, locked) = false;
    ACKEE_PROPERTY(bool, accelerometer) = false;
    ACKEE_PROPERTY(float, accelerometer_y) = 0.0f;
    ACKEE_PROPERTY(bool, gyroscope) = false;
    ACKEE_PROPERTY(bool, buzzed) = false;
    ACKEE_PROPERTY(std::int32_t, microphone) = 0;
    ACKEE_PROPERTY(std::int32_t, camera) = 0;
    ACKEE_PROPERTY(std::int32_t, lifecycle) = 0;
    ACKEE_PROPERTY(std::int32_t, device) = 0;

    void feel() {
        has = has_mobile();
        const auto fingers = Component::touches();
        touches = static_cast<std::int32_t>(fingers.size());
        if (!fingers.empty()) {
            const auto& touch = fingers.front();
            touch_id = static_cast<std::int32_t>(touch.id);
            touch_x = touch.position.x;
            touch_y = touch.position.y;
            start_x = touch.start.x;
            start_y = touch.start.y;
            pressure = touch.pressure.value_or(-1.0f);
        }
        const auto made = Component::gestures();
        gestures = static_cast<std::int32_t>(made.size());
        if (!made.empty()) {
            gesture_kind = static_cast<std::int32_t>(made.front().kind);
            gesture_x = made.front().position.x;
            gesture_y = made.front().position.y;
        }
        const auto insets = safe_area();
        inset_top = insets.top;
        inset_bottom = insets.bottom;
        orientation = static_cast<std::int32_t>(Component::orientation());
        locked = set_orientation(ackee::OrientationLock::Landscape);
        const auto acceleration = sensor(ackee::Sensor::Accelerometer);
        accelerometer = acceleration.has_value();
        accelerometer_y = acceleration ? acceleration->y : 0.0f;
        gyroscope = sensor(ackee::Sensor::Gyroscope).has_value();
        buzzed = haptic(ackee::Haptic::Medium, 0.5f);
        microphone = static_cast<std::int32_t>(request_permission(ackee::Permission::Microphone));
        camera = static_cast<std::int32_t>(permission(ackee::Permission::Camera));
        lifecycle = static_cast<std::int32_t>(Component::lifecycle());
        device = static_cast<std::int32_t>(last_input_device());
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(feel))
};
ACKEE_REGISTER(CppHandheld);

// In-app purchases from gameplay code (ABI 1.54), like `Shopper` in the Rust probe. Must hear the
// same, in the same order.
class CppShopper : public ackee::Component {
    ACKEE_COMPONENT(CppShopper)
public:
    ACKEE_PROPERTY(ackee::String, heard);
    ACKEE_PROPERTY(std::int32_t, asked) = 0;

    void browse() {
        asked = request_products({"remove_ads", "coins", "nothing"}) ? 1 : 0;
        asked += request_products({}) ? 1 : 0;
        hear();
    }
    void buy(std::string_view product) {
        asked = buy_product(product) ? 1 : 0;
        hear();
    }
    void restore() {
        asked = restore_purchases() ? 1 : 0;
        hear();
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(browse), ACKEE_FUNCTION(buy, ackee::params("product")), ACKEE_FUNCTION(restore))

private:
    void hear() {
        using Kind = ackee::PurchaseEventKind;
        std::string lines;
        while (const auto event = next_purchase_event()) {
            switch (event->kind) {
                case Kind::Product:
                    lines += "product " + event->product + " " +
                             std::to_string(static_cast<int>(event->product_kind)) + " " + event->title + " " +
                             event->price;
                    break;
                case Kind::ProductsEnd: lines += "products end"; break;
                case Kind::Purchased:
                    finish_purchase(event->transaction);
                    lines += "purchased " + event->product + " " + event->transaction;
                    break;
                case Kind::Cancelled: lines += "cancelled " + event->product; break;
                case Kind::Pending: lines += "pending " + event->product; break;
                case Kind::Failed: lines += "failed " + event->product + " " + event->title; break;
                case Kind::Unavailable: lines += "unavailable " + event->product; break;
                case Kind::Restored: lines += "restored " + event->product; break;
                case Kind::RestoreEnd: lines += "restore end"; break;
            }
            lines += "\n";
        }
        heard = ackee::String(lines);
    }
};
ACKEE_REGISTER(CppShopper);

// A scope's lens from gameplay code (ABI 1.55), like `Scoper` in the Rust probe. Must be
// answered the same, in the same order.
class CppScoper : public ackee::Component {
    ACKEE_COMPONENT(CppScoper)
public:
    ACKEE_PROPERTY(bool, has_scope) = false;
    ACKEE_PROPERTY(bool, raised) = false;
    ACKEE_PROPERTY(bool, no_radius) = false;
    ACKEE_PROPERTY(bool, switched) = false;
    ACKEE_PROPERTY(bool, lowered) = false;

    void raise() {
        const ackee::ScopeView six{75.0f / 6.0f, ackee::Vec2{0.5f, 0.5f}, 0.3f, 0.05f};
        has_scope = has_scope_view();
        raised = set_scope_view(six);
        ackee::ScopeView flat = six;
        flat.radius = 0.0f;
        no_radius = set_scope_view(flat);
        switched = set_scope_view(ackee::ScopeView{75.0f / 4.0f, ackee::Vec2{0.7f, 0.4f}, 0.25f, 0.0f});
    }
    void lower() { lowered = set_scope_view(std::nullopt); }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(raise), ACKEE_FUNCTION(lower))
};
ACKEE_REGISTER(CppScoper);

// Painted trees from gameplay code (ABI 1.57), like `Woodsman` in the Rust probe. Must be
// answered the same, in the same order.
class CppWoodsman : public ackee::Component {
    ACKEE_COMPONENT(CppWoodsman)
public:
    ACKEE_PROPERTY(bool, has_trees) = false;
    ACKEE_PROPERTY(std::int32_t, found) = -1;
    ACKEE_PROPERTY(ackee::Vec3, at) = {};
    ACKEE_PROPERTY(bool, beside) = false;
    ACKEE_PROPERTY(std::int32_t, stands) = 0;
    ACKEE_PROPERTY(std::int32_t, fell) = 0;
    ACKEE_PROPERTY(std::int32_t, told) = 0;
    ACKEE_PROPERTY(ackee::Vec3, way) = {};
    ACKEE_PROPERTY(bool, gone) = false;

    void work() {
        const ackee::Vec3 point{8.2f, 3.0f, 0.0f};
        const ackee::Vec3 along{0.0f, 0.0f, 1.0f};
        has_trees = has_terrain_trees();
        if (const auto tree = terrain_tree_at(point, 0.5f)) {
            found = static_cast<std::int32_t>(tree->index);
            at = tree->position;
        }
        beside = terrain_tree_at(ackee::Vec3{4.0f, 3.0f, 0.0f}, 0.5f).has_value();
        stands = static_cast<std::int32_t>(terrain_fell_trees(point, 1.0f, along, 50.0f));
        fell = static_cast<std::int32_t>(terrain_fell_trees(point, 1.0f, along, 150.0f));
        const auto felled = terrain_trees_felled();
        told = static_cast<std::int32_t>(felled.size());
        if (!felled.empty()) {
            way = felled.front().direction;
        }
        gone = !terrain_tree_at(point, 0.5f);
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(work))
};
ACKEE_REGISTER(CppWoodsman);

// Joining, hosting and leaving from gameplay code (ABI 1.57), like `Caller` in the Rust probe.
// Must be answered the same, in the same order.
class CppCaller : public ackee::Component {
    ACKEE_COMPONENT(CppCaller)
public:
    ACKEE_PROPERTY(bool, has_join) = false;
    ACKEE_PROPERTY(bool, nowhere) = false;
    ACKEE_PROPERTY(bool, no_token) = false;
    ACKEE_PROPERTY(std::int32_t, before) = 0;
    ACKEE_PROPERTY(bool, dialled) = false;
    ACKEE_PROPERTY(std::int32_t, after) = 0;
    ACKEE_PROPERTY(bool, hung_up) = false;
    ACKEE_PROPERTY(bool, hosting) = false;
    ACKEE_PROPERTY(bool, a_token) = false;

    void dial() {
        has_join = has_net_join();
        before = static_cast<std::int32_t>(net_state());
        nowhere = net_connect("not an address");
        no_token = net_connect("play.example.org", "not a token");
        dialled = net_connect("play.example.org:9000");
        after = static_cast<std::int32_t>(net_state());
    }
    void hang_up() { hung_up = net_disconnect(); }
    void host() {
        hosting = net_listen(9001, true);
        a_token = net_issue_token(7, 60).has_value();
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(dial), ACKEE_FUNCTION(hang_up), ACKEE_FUNCTION(host))
};
ACKEE_REGISTER(CppCaller);

// A thermal sight from gameplay code (ABI 1.57), like `Gunner` in the Rust probe. Must be answered
// the same, in the same order.
class CppGunner : public ackee::Component {
    ACKEE_COMPONENT(CppGunner)
public:
    ACKEE_PROPERTY(bool, has_thermal) = false;
    ACKEE_PROPERTY(bool, on) = false;
    ACKEE_PROPERTY(bool, no_gain) = false;
    ACKEE_PROPERTY(bool, off) = false;

    void look() {
        const ackee::ThermalView sight{false, 2.0f, 0.5f, 0.5f};
        has_thermal = has_thermal_view();
        on = set_thermal_view(sight);
        ackee::ThermalView blind = sight;
        blind.gain = 0.0f;
        no_gain = set_thermal_view(blind);
    }
    void look_up() { off = set_thermal_view(std::nullopt); }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(look), ACKEE_FUNCTION(look_up))
};
ACKEE_REGISTER(CppGunner);

// Filled triangles from gameplay code (ABI 1.58), like `Sketcher` in the Rust probe. Must draw the
// same, in the same order.
class CppSketcher : public ackee::Component {
    ACKEE_COMPONENT(CppSketcher)
public:
    ACKEE_PROPERTY(bool, has_triangles) = false;

    void sketch() {
        has_triangles = has_ui_triangles();
        ui_triangles({ackee::Vec2{10.0f, 20.0f}, ackee::Vec2{110.0f, 20.0f}, ackee::Vec2{10.0f, 120.0f},
                      ackee::Vec2{500.0f, 500.0f}},
                     {ackee::Color::rgb(1.0f, 0.0f, 0.0f), ackee::Color::rgb(0.0f, 1.0f, 0.0f),
                      ackee::Color::rgba(0.0f, 0.0f, 1.0f, 0.5f), ackee::Color::white()});
        ui_triangles({ackee::Vec2{0.0f, 0.0f}, ackee::Vec2{1.0f, 0.0f}, ackee::Vec2{0.0f, 1.0f}},
                     {ackee::Color::white(), ackee::Color::white()});
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(sketch))
};
ACKEE_REGISTER(CppSketcher);

// Every ABI 1.18 navigation call from gameplay code, like `Navigator` in the Rust probe. Must
// give the same report as it does on the same mesh, in the same order.
class CppNavigator : public ackee::Component {
    ACKEE_COMPONENT(CppNavigator)
public:
    ACKEE_PROPERTY(std::int32_t, agent) = 0;
    ACKEE_PROPERTY(bool, found) = false;
    ACKEE_PROPERTY(bool, partial) = false;
    ACKEE_PROPERTY(std::int32_t, points) = 0;
    ACKEE_PROPERTY(float, length) = 0.0f;
    ACKEE_PROPERTY(std::int32_t, link_kind) = 0;
    ACKEE_PROPERTY(std::int32_t, link_index) = 0;
    ACKEE_PROPERTY(float, height) = 0.0f;
    ACKEE_PROPERTY(float, wall) = 0.0f;
    ACKEE_PROPERTY(float, random_x) = 0.0f;
    ACKEE_PROPERTY(float, random_z) = 0.0f;
    ACKEE_PROPERTY(std::int32_t, water) = 0;
    ACKEE_PROPERTY(bool, stale) = false;

    void navigate(float fx, float fy, float fz, float tx, float ty, float tz) {
        const ackee::Vec3 from{fx, fy, fz};
        const ackee::Vec3 to{tx, ty, tz};
        const auto human = nav_agent("human");
        if (!human) {
            agent = -1;
            return;
        }
        agent = human->raw();
        path_ = nav_path(*human, from, to);
        found = path_.has_value();
        const ackee::NavPath path = path_.value_or(ackee::NavPath{});
        partial = path.partial;
        points = static_cast<std::int32_t>(path.points.size());
        length = path.length();
        link_kind = -1;
        link_index = -1;
        for (const ackee::NavPoint& point : path.points) {
            if (point.link) {
                link_kind = static_cast<std::int32_t>(point.link->kind);
                link_index = point.link->entity ? static_cast<std::int32_t>(point.link->entity->index()) : -1;
                break;
            }
        }
        height = nav_height(*human, to).value_or(-100.0f);
        const auto hit = nav_raycast(*human, from, to);
        wall = hit ? hit->fraction : -1.0f;
        const ackee::Vec3 random = nav_random_point(*human, from, 4.0f, 7).value_or(ackee::Vec3{});
        random_x = random.x;
        random_z = random.z;
        const auto id = nav_area("water");
        water = id ? static_cast<std::int32_t>(*id) : -1;
    }

    void rebuild(float ax, float ay, float az, float bx, float by, float bz) {
        nav_rebuild(ackee::Vec3{ax, ay, az}, ackee::Vec3{bx, by, bz});
    }

    void check_stale() {
        const auto human = nav_agent("human");
        stale = human && path_ && nav_path_stale(*human, *path_);
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(navigate, ackee::params("fx", "fy", "fz", "tx", "ty", "tz")),
                    ACKEE_FUNCTION(rebuild, ackee::params("ax", "ay", "az", "bx", "by", "bz")),
                    ACKEE_FUNCTION(check_stale))

private:
    std::optional<ackee::NavPath> path_;
};
ACKEE_REGISTER(CppNavigator);

// Every ABI 1.19 bus reverb call from gameplay code, like `Mixer` in the Rust probe.
class CppMixer : public ackee::Component {
    ACKEE_COMPONENT(CppMixer)
public:
    ACKEE_PROPERTY(bool, set_ok) = false;
    ACKEE_PROPERTY(bool, clear_ok) = false;

    void reverb(std::int32_t bus, float mix, float feedback, float damping, float pre_delay, float seconds) {
        const auto which = bus_of(bus);
        set_ok = which && set_bus_reverb(*which, ackee::Reverb{mix, feedback, damping, pre_delay}, seconds);
    }

    void preset(std::int32_t bus, std::int32_t preset, float seconds) {
        const auto which = bus_of(bus);
        const bool known = preset >= 0 && static_cast<std::size_t>(preset) < ackee::reverb_presets.size();
        set_ok = which && known &&
                 set_bus_reverb(*which, ackee::reverb_presets[static_cast<std::size_t>(preset)], seconds);
    }

    void clear(std::int32_t bus, float seconds) {
        const auto which = bus_of(bus);
        clear_ok = which && clear_bus_reverb(*which, seconds);
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(reverb, ackee::params("bus", "mix", "feedback", "damping", "pre_delay", "seconds")),
                    ACKEE_FUNCTION(preset, ackee::params("bus", "preset", "seconds")),
                    ACKEE_FUNCTION(clear, ackee::params("bus", "seconds")))

private:
    static std::optional<ackee::Bus> bus_of(std::int32_t bus) {
        switch (bus) {
        case 0: return ackee::Bus::Master;
        case 1: return ackee::Bus::Ambience;
        case 2: return ackee::Bus::Sfx;
        case 3: return ackee::Bus::Music;
        default: return std::nullopt;
        }
    }
};
ACKEE_REGISTER(CppMixer);

// Every ABI 1.26 call from gameplay code, like `Shipper` in the Rust probe.
class CppShipper : public ackee::Component {
    ACKEE_COMPONENT(CppShipper)
public:
    ACKEE_PROPERTY(bool, volume_ok) = false;
    ACKEE_PROPERTY(float, read_volume) = 0.0f;
    ACKEE_PROPERTY(std::int32_t, spheres) = 0;
    ACKEE_PROPERTY(std::int32_t, boxes) = 0;
    ACKEE_PROPERTY(std::int32_t, capsules) = 0;
    // What each query found first and second, and what the sensor `sensor` names (set by the
    // test) overlaps, so the results are compared by entity and in order.
    ACKEE_PROPERTY(ackee::Entity, sphere_first);
    ACKEE_PROPERTY(ackee::Entity, sphere_second);
    ACKEE_PROPERTY(ackee::Entity, box_first);
    ACKEE_PROPERTY(ackee::Entity, box_second);
    ACKEE_PROPERTY(ackee::Entity, capsule_first);
    ACKEE_PROPERTY(ackee::Entity, capsule_second);
    ACKEE_PROPERTY(ackee::Entity, sensor);
    ACKEE_PROPERTY(ackee::Entity, sensor_first);
    ACKEE_PROPERTY(ackee::Entity, sensor_second);
    ACKEE_PROPERTY(bool, resize_ok) = false;

    void volume(std::int32_t bus, float value) {
        const auto which = bus_of(bus);
        volume_ok = which && set_bus_volume(*which, value);
        read_volume = which ? bus_volume(*which) : -1.0f;
    }

    void overlaps(float x, float y, float z, float size) {
        const ackee::Vec3 at{x, y, z};
        const auto nth = [](const std::vector<ackee::Entity>& found, std::size_t n) {
            return n < found.size() ? found[n] : ackee::Entity{};
        };
        const auto found_spheres = overlap_sphere(at, size);
        spheres = static_cast<std::int32_t>(found_spheres.size());
        sphere_first = nth(found_spheres, 0);
        sphere_second = nth(found_spheres, 1);
        const auto found_boxes = overlap_box(at, ackee::Vec3{size, size, size}, ackee::Quat::identity());
        boxes = static_cast<std::int32_t>(found_boxes.size());
        box_first = nth(found_boxes, 0);
        box_second = nth(found_boxes, 1);
        const auto found_capsules = overlap_capsule(at, size, size * 0.5f, ackee::Quat::identity());
        capsules = static_cast<std::int32_t>(found_capsules.size());
        capsule_first = nth(found_capsules, 0);
        capsule_second = nth(found_capsules, 1);
        const auto sensed = overlaps_of(sensor, ackee::LayerMask::all());
        sensor_first = nth(sensed, 0);
        sensor_second = nth(sensed, 1);
    }

    void resize(float half_height) { resize_ok = resize_character(half_height); }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(volume, ackee::params("bus", "value")),
                    ACKEE_FUNCTION(overlaps, ackee::params("x", "y", "z", "size")),
                    ACKEE_FUNCTION(resize, ackee::params("half_height")))

private:
    static std::optional<ackee::Bus> bus_of(std::int32_t bus) {
        switch (bus) {
        case 0: return ackee::Bus::Master;
        case 1: return ackee::Bus::Ambience;
        case 2: return ackee::Bus::Sfx;
        case 3: return ackee::Bus::Music;
        default: return std::nullopt;
        }
    }
};
ACKEE_REGISTER(CppShipper);

// Every ABI 1.28 call from gameplay code, like `Director` in the Rust probe.
class CppDirector : public ackee::Component {
    ACKEE_COMPONENT(CppDirector)
public:
    ACKEE_PROPERTY(std::int32_t, sequence) = 0;
    ACKEE_PROPERTY(float, time) = 0.0f;
    ACKEE_PROPERTY(std::int32_t, missing) = 0;
    ACKEE_PROPERTY(bool, stopped) = false;
    ACKEE_PROPERTY(bool, stopped_again) = false;
    ACKEE_PROPERTY(std::int32_t, montage) = 0;
    ACKEE_PROPERTY(std::int32_t, state) = 0;
    ACKEE_PROPERTY(bool, jumped) = false;
    ACKEE_PROPERTY(bool, missed_jump) = false;
    ACKEE_PROPERTY(bool, montage_stopped) = false;
    ACKEE_PROPERTY(bool, clip_ok) = false;
    ACKEE_PROPERTY(bool, clip_stopped) = false;

    void direct() {
        const ackee::Entity me = entity();
        const ackee::SequenceHandle intro = play_sequence("cutscenes/intro.sequence.ron");
        sequence = static_cast<std::int32_t>(intro.handle);
        time = intro ? sequence_time(intro).value_or(-1.0f) : -1.0f;
        missing = static_cast<std::int32_t>(play_sequence("missing.sequence.ron").handle);
        stopped = intro && stop_sequence(intro);
        stopped_again = intro && stop_sequence(intro);
        const ackee::MontageId punch = play_montage(me, "UpperBody", "montages/punch.montage.ron", "Second");
        montage = static_cast<std::int32_t>(punch.id);
        state = punch ? static_cast<std::int32_t>(montage_state(me, punch)) : -1;
        jumped = jump_montage(me, "UpperBody", "Finish");
        missed_jump = jump_montage(me, "UpperBody", "Nowhere");
        montage_stopped = stop_montage(me, "UpperBody", 0.25f);
        clip_ok = play_property_clip(me, "clips/door.propclip.ron");
        clip_stopped = stop_property_clip(me);
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(direct))
};
ACKEE_REGISTER(CppDirector);

// Every ABI 1.29 call from gameplay code, like `Streamer` in the Rust probe.
class CppStreamer : public ackee::Component {
    ACKEE_COMPONENT(CppStreamer)
public:
    ACKEE_PROPERTY(std::int32_t, east) = 0;
    ACKEE_PROPERTY(std::int32_t, east_state) = 0;
    ACKEE_PROPERTY(std::int32_t, empty) = 0;
    ACKEE_PROPERTY(float, progress_before) = 0.0f;
    ACKEE_PROPERTY(bool, changed) = false;
    ACKEE_PROPERTY(float, progress) = 0.0f;
    ACKEE_PROPERTY(bool, changed_again) = false;
    ACKEE_PROPERTY(bool, removed) = false;
    ACKEE_PROPERTY(bool, removed_again) = false;
    ACKEE_PROPERTY(std::int32_t, east_after) = 0;

    void stream() {
        const ackee::SceneHandle scene = add_scene("levels/east.ron");
        east = static_cast<std::int32_t>(scene.handle);
        east_state = scene ? static_cast<std::int32_t>(added_scene(scene)) : -1;
        empty = static_cast<std::int32_t>(add_scene("").handle);
        progress_before = scene_change_progress().value_or(-1.0f);
        changed = change_scene("levels/next.ron");
        progress = scene_change_progress().value_or(-1.0f);
        changed_again = change_scene("levels/other.ron");
        removed = scene && remove_scene(scene);
        removed_again = scene && remove_scene(scene);
        east_after = scene ? static_cast<std::int32_t>(added_scene(scene)) : -1;
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(stream))
};
ACKEE_REGISTER(CppStreamer);

// Every ABI 1.30 call from gameplay code, like `Storefront` in the Rust probe.
class CppStorefront : public ackee::Component {
    ACKEE_COMPONENT(CppStorefront)
public:
    ACKEE_PROPERTY(bool, first) = false;
    ACKEE_PROPERTY(bool, again) = false;
    ACKEE_PROPERTY(bool, unlocked) = false;
    ACKEE_PROPERTY(bool, stat_set) = false;
    ACKEE_PROPERTY(bool, nan_refused) = false;
    ACKEE_PROPERTY(double, kills) = -1.0;
    ACKEE_PROPERTY(bool, missing_stat) = false;
    ACKEE_PROPERTY(bool, overlay) = true;
    ACKEE_PROPERTY(bool, lobby) = true;
    ACKEE_PROPERTY(bool, relay) = true;

    void store() {
        first = unlock_achievement("first_blood");
        again = unlock_achievement("first_blood");
        unlocked = achievement_unlocked("first_blood");
        stat_set = set_stat("kills", 3.0);
        nan_refused = !set_stat("kills", std::numeric_limits<double>::quiet_NaN());
        kills = stat("kills").value_or(-1.0);
        missing_stat = !stat("deaths").has_value();
        submit_score("arena", 40);
        submit_score("arena", 25);
        set_presence("status", "In the arena");
        overlay = overlay_active();
        lobby = create_lobby(4, true).has_value();
        relay = host_over_relay();
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(store))
};
ACKEE_REGISTER(CppStorefront);

// Every ABI 1.50 call from gameplay code, like `Stall` in the Rust probe.
class CppStall : public ackee::Component {
    ACKEE_COMPONENT(CppStall)
public:
    ACKEE_PROPERTY(bool, has) = false;
    ACKEE_PROPERTY(bool, owned) = false;
    ACKEE_PROPERTY(bool, not_owned) = false;
    ACKEE_PROPERTY(bool, opened) = false;
    ACKEE_PROPERTY(std::int32_t, installed) = 0;
    ACKEE_PROPERTY(bool, none_left) = false;

    void shop() {
        has = has_dlc();
        owned = dlc_owned(1001);
        not_owned = !dlc_owned(1002);
        opened = open_store(1002, true);
        const auto first = take_dlc_installed();
        installed = first ? static_cast<std::int32_t>(*first) : -1;
        none_left = !take_dlc_installed().has_value();
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(shop))
};
ACKEE_REGISTER(CppStall);

// Every ABI 1.51 2D call from gameplay code, like `Flipbook` in the Rust probe.
class CppFlipbook : public ackee::Component {
    ACKEE_COMPONENT(CppFlipbook)
public:
    ACKEE_PROPERTY(bool, has) = false;
    ACKEE_PROPERTY(std::int32_t, count) = 0;
    ACKEE_PROPERTY(bool, first_step) = false;
    ACKEE_PROPERTY(std::int32_t, second_length) = 0;
    ACKEE_PROPERTY(bool, second_sound) = false;
    ACKEE_PROPERTY(bool, shaped) = false;
    ACKEE_PROPERTY(bool, refused) = false;

    void listen() {
        const ackee::Entity me = entity();
        has = has_2d_extras();
        const auto events = skeleton2d_events(me);
        count = static_cast<std::int32_t>(events.size());
        first_step = !events.empty() && events[0].name == "step" &&
                     events[0].kind == ackee::Skeleton2dEventKind::Event;
        second_length = events.size() > 1 ? static_cast<std::int32_t>(events[1].name.size()) : -1;
        second_sound = events.size() > 1 && events[1].kind == ackee::Skeleton2dEventKind::Sound;
        shaped = set_light_2d_shape(me, 2.5f, 0.75f, 0.125f);
        refused = !set_light_2d_shape(me, 1.0f, -1.0f, 0.0f);
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(listen))
};
ACKEE_REGISTER(CppFlipbook);

// Every ABI 1.51 weather surface call and weather_for, like `Wader` in the Rust probe.
class CppWader : public ackee::Component {
    ACKEE_COMPONENT(CppWader)
public:
    ACKEE_PROPERTY(bool, has) = false;
    ACKEE_PROPERTY(float, resistance_path) = 0.0f;
    ACKEE_PROPERTY(float, resistance_drift) = 0.0f;
    ACKEE_PROPERTY(float, depth_path) = 0.0f;
    ACKEE_PROPERTY(float, mud) = 0.0f;
    ACKEE_PROPERTY(bool, felt) = false;
    ACKEE_PROPERTY(float, felt_temperature) = 0.0f;
    ACKEE_PROPERTY(bool, bare_feels) = false;

    void wade() {
        has = has_weather_surfaces();
        resistance_path = deep_snow_resistance({5.0f, 0.0f, 0.0f});
        resistance_drift = deep_snow_resistance({5.0f, 0.0f, 3.0f});
        depth_path = deep_snow_at({5.0f, 0.0f, 0.0f});
        mud = mud_at({4.0f, 0.0f, -10.0f});
        const auto weather = weather_for(entity());
        felt = weather.has_value();
        felt_temperature = weather ? weather->temperature : 0.0f;
        const auto bare = find_entity("Bare");
        bare_feels = bare && weather_for(*bare).has_value();
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(wade))
};
ACKEE_REGISTER(CppWader);

// Every ABI 1.51 far field call, like `Cartographer` in the Rust probe.
class CppCartographer : public ackee::Component {
    ACKEE_COMPONENT(CppCartographer)
public:
    ACKEE_PROPERTY(bool, has) = false;
    ACKEE_PROPERTY(std::int32_t, night_before) = 0;
    ACKEE_PROPERTY(bool, switched) = false;
    ACKEE_PROPERTY(std::int32_t, night_after) = 0;
    ACKEE_PROPERTY(std::int32_t, day) = 0;
    ACKEE_PROPERTY(bool, nowhere_switched) = false;
    ACKEE_PROPERTY(std::int32_t, nowhere) = 0;
    ACKEE_PROPERTY(std::int32_t, in_world) = 0;
    ACKEE_PROPERTY(std::int32_t, loading) = 0;
    ACKEE_PROPERTY(std::int32_t, idle) = 0;
    ACKEE_PROPERTY(std::int32_t, no_cell) = 0;
    ACKEE_PROPERTY(std::int32_t, no_layer) = 0;
    ACKEE_PROPERTY(bool, ready) = false;
    ACKEE_PROPERTY(bool, not_ready) = false;
    ACKEE_PROPERTY(bool, held) = false;

    static std::int32_t layer_code(std::optional<bool> on) { return on ? (*on ? 1 : 0) : -1; }

    void survey() {
        has = has_far_field();
        night_before = layer_code(data_layer("night"));
        switched = set_data_layer("night", true);
        night_after = layer_code(data_layer("night"));
        day = layer_code(data_layer("day"));
        nowhere_switched = set_data_layer("nowhere", true);
        nowhere = layer_code(data_layer("nowhere"));
        const ackee::Vec3 home{-246.0f, 0.0f, 10.0f};
        in_world = static_cast<std::int32_t>(grid_cell("main", home));
        loading = static_cast<std::int32_t>(grid_cell("main", {44.0f, 0.0f, 10.0f}));
        idle = static_cast<std::int32_t>(grid_cell("main", {-246.0f, 0.0f, 300.0f}));
        no_cell = static_cast<std::int32_t>(grid_cell("main", {-556.0f, 0.0f, 10.0f}));
        no_layer = static_cast<std::int32_t>(grid_cell("far", home));
        ready = world_ready_at(home);
        not_ready = world_ready_at({44.0f, 0.0f, 10.0f});
        held = world_streaming_held();
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(survey))
};
ACKEE_REGISTER(CppCartographer);

// Every ABI 1.51 per-entity material call, like `Painter` in the Rust probe.
class CppPainter : public ackee::Component {
    ACKEE_COMPONENT(CppPainter)
public:
    ACKEE_PROPERTY(bool, has) = false;
    ACKEE_PROPERTY(bool, set) = false;
    ACKEE_PROPERTY(float, read_y) = 0.0f;
    ACKEE_PROPERTY(bool, missing) = false;
    ACKEE_PROPERTY(bool, refused_nan) = false;
    ACKEE_PROPERTY(bool, refused_empty) = false;
    ACKEE_PROPERTY(bool, cleared) = false;
    ACKEE_PROPERTY(bool, gone) = false;

    void paint() {
        const ackee::Entity me = entity();
        has = has_entity_materials();
        const float glow[4] = {1.0f, 0.5f, 0.25f, 1.0f};
        set = set_material_parameter(me, "glow", glow);
        const auto read = material_parameter(me, "glow");
        read_y = read ? (*read)[1] : -1.0f;
        missing = !material_parameter(me, "never").has_value();
        const float nan[4] = {std::numeric_limits<float>::quiet_NaN(), 0.0f, 0.0f, 0.0f};
        refused_nan = !set_material_parameter(me, "glow", nan);
        const float ones[4] = {1.0f, 1.0f, 1.0f, 1.0f};
        refused_empty = !set_material_parameter(me, "", ones);
    }

    void wipe() {
        const ackee::Entity me = entity();
        cleared = clear_material_parameters(me);
        gone = !material_parameter(me, "glow").has_value();
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(paint), ACKEE_FUNCTION(wipe))
};
ACKEE_REGISTER(CppPainter);

// Every ABI 1.51 data channel call, like `Sparker` in the Rust probe.
class CppSparker : public ackee::Component {
    ACKEE_COMPONENT(CppSparker)
public:
    ACKEE_PROPERTY(bool, has) = false;
    ACKEE_PROPERTY(bool, written) = false;
    ACKEE_PROPERTY(bool, nowhere) = false;
    ACKEE_PROPERTY(bool, refused) = false;
    ACKEE_PROPERTY(std::int64_t, count_written) = 0;
    ACKEE_PROPERTY(std::int64_t, count_taken) = 0;
    ACKEE_PROPERTY(std::int64_t, count_culled) = 0;
    ACKEE_PROPERTY(std::int64_t, count_over_budget) = 0;
    ACKEE_PROPERTY(std::int64_t, count_particles) = 0;
    ACKEE_PROPERTY(bool, no_stats) = false;

    void spark() {
        has = has_fx_channels();
        const ackee::Vec3 up{0.0f, 1.0f, 0.0f};
        written = write_channel("impacts", {1.0f, 0.0f, 2.0f}, up) && write_channel("impacts", {500.0f, 0.0f, 0.0f}, up, 0.5f);
        nowhere = write_channel("nowhere", {}, up);
        refused = !write_channel("impacts", {std::numeric_limits<float>::quiet_NaN(), 0.0f, 0.0f}, up);
        read();
    }

    void read() {
        const ackee::ChannelStats stats = channel_stats("impacts").value_or(ackee::ChannelStats{});
        count_written = static_cast<std::int64_t>(stats.written);
        count_taken = static_cast<std::int64_t>(stats.taken);
        count_culled = static_cast<std::int64_t>(stats.culled);
        count_over_budget = static_cast<std::int64_t>(stats.over_budget);
        count_particles = static_cast<std::int64_t>(stats.particles);
        no_stats = !channel_stats("nowhere").has_value();
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(spark), ACKEE_FUNCTION(read))
};
ACKEE_REGISTER(CppSparker);

// Every ABI 1.51 text call, like `Scribe` in the Rust probe.
class CppScribe : public ackee::Component {
    ACKEE_COMPONENT(CppScribe)
public:
    ACKEE_PROPERTY(bool, has) = false;
    ACKEE_PROPERTY(ackee::String, composing);
    ACKEE_PROPERTY(std::int64_t, composing_caret) = 0;
    ACKEE_PROPERTY(bool, pressed_home) = false;
    ACKEE_PROPERTY(bool, pressed_end) = false;
    ACKEE_PROPERTY(bool, pressed_delete) = false;
    ACKEE_PROPERTY(ackee::String, pasted);
    ACKEE_PROPERTY(bool, switched) = false;
    ACKEE_PROPERTY(bool, refused) = false;
    ACKEE_PROPERTY(ackee::String, locale);
    ACKEE_PROPERTY(ackee::String, field);
    ACKEE_PROPERTY(std::int64_t, field_caret) = 0;
    ACKEE_PROPERTY(std::int64_t, field_ime) = 0;
    ACKEE_PROPERTY(bool, field_copied) = false;

    void write() {
        has = has_text_extras();
        const ackee::Composition composition = input_composition().value_or(ackee::Composition{});
        composing = composition.text;
        composing_caret = static_cast<std::int64_t>(composition.caret);
        pressed_home = key_pressed(ackee::Key::Home);
        pressed_end = key_pressed(ackee::Key::End);
        pressed_delete = key_pressed(ackee::Key::Delete);
        set_ime_area(ackee::Rect{10.0f, 20.0f, 2.0f, 17.0f});
        set_clipboard("\xE3\x82\xB3\xE3\x83\x94\xE3\x83\xBC copied");
        pasted = clipboard();
        ackee::TextStyle style;
        style.distance_field = true;
        style.ellipsis = true;
        style.max_lines = 2;
        style.letter_spacing = 1.5f;
        style.line_height = 1.25f;
        style.outline_width = 2.0f;
        style.outline_color = ackee::Color::rgb(0.0f, 0.0f, 0.0f);
        style.shadow_offset = ackee::Vec2{2.0f, 3.0f};
        style.shadow_softness = 1.5f;
        style.shadow_color = ackee::Color::rgba(0.0f, 0.0f, 0.0f, 0.5f);
        ui_text_styled(ackee::Font{}, ackee::Vec2{40.0f, 60.0f}, 24.0f, 300.0f, "Styled \xE6\x97\xA5\xE6\x9C\xAC",
                       ackee::Color::rgba(1.0f, 0.5f, 0.25f, 1.0f), ackee::Align::Center, style);
        switched = set_locale("de");
        refused = !set_locale("");
        locale = ackee::Component::locale();
    }

    void edit() {
        // The field has the keyboard from the third frame, as in the Rust probe.
        text_ = "xyz";
        for (int i = 0; i < 3; ++i) {
            frame();
        }
    }

    void copy() { frame(); }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(write), ACKEE_FUNCTION(edit), ACKEE_FUNCTION(copy))

private:
    void frame() {
        ui_.begin(*this, false);
        ui_.text_field(*this, ackee::Rect{40.0f, 20.0f, 400.0f, 36.0f}, "Name", text_, 24);
        field = text_;
        field_caret = static_cast<std::int64_t>(ui_.edit.caret);
        field_ime = ui_.ime_area ? static_cast<std::int64_t>(std::lround(ui_.ime_area->x * 100.0f)) : -1;
        field_copied = ui_.copied;
    }

    ackee::Widgets ui_;
    std::string text_;
};
ACKEE_REGISTER(CppScribe);

// Every ABI 1.51 online call, like `Ranker` in the Rust probe.
class CppRanker : public ackee::Component {
    ACKEE_COMPONENT(CppRanker)
public:
    ACKEE_PROPERTY(bool, has) = false;
    ACKEE_PROPERTY(bool, none_before) = false;
    ACKEE_PROPERTY(bool, requested) = false;
    ACKEE_PROPERTY(ackee::String, top);
    ACKEE_PROPERTY(bool, refused) = false;
    ACKEE_PROPERTY(ackee::String, friends);
    ACKEE_PROPERTY(std::int64_t, found) = 0;
    ACKEE_PROPERTY(ackee::String, lobbies);
    ACKEE_PROPERTY(bool, too_many) = false;
    ACKEE_PROPERTY(ackee::String, refusal);

    static std::string rows_text(const std::vector<ackee::LeaderboardEntry>& rows) {
        std::string out;
        for (const auto& row : rows) {
            out += std::format("{}:{}:{};", row.rank, row.name, row.score);
        }
        return out;
    }

    void rank() {
        using ackee::LobbyComparison;
        has = has_online_extras();
        none_before = !scores("ghost").has_value();
        requested = request_scores("arena", ackee::ScoreRange::top(2, 4));
        top = rows_text(scores("arena").value_or(std::vector<ackee::LeaderboardEntry>{}));
        refused = !request_scores("arena", ackee::ScoreRange::top(3, 1));
        request_scores("arena", ackee::ScoreRange::friends());
        friends = rows_text(scores("arena").value_or(std::vector<ackee::LeaderboardEntry>{}));
        ackee::LobbyQuery query;
        query.open_slots = 1;
        query.distance = ackee::LobbyDistance::Worldwide;
        query.max_results = 10;
        query.text("mode", LobbyComparison::Equal, "coop").number("level", LobbyComparison::GreaterOrEqual, 5);
        const std::array<std::string_view, 2> keys{"name", "missing"};
        const auto listings = search_lobbies(query, keys).value_or(std::vector<ackee::LobbyListing>{});
        found = static_cast<std::int64_t>(listings.size());
        std::string text;
        for (const auto& lobby : listings) {
            text += std::format("{}:{}/{}:{}:{};", lobby.id, lobby.members, lobby.max_members,
                                lobby.get("name").value_or("-"), lobby.data.size());
        }
        lobbies = text;
        ackee::LobbyQuery crowded;
        for (int i = 0; i < 9; ++i) {
            crowded.number(std::format("k{}", i), LobbyComparison::Equal, i);
        }
        too_many = !search_lobbies(crowded).has_value();
        refusal = net_refusal().value_or(std::string{});
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(rank))
};
ACKEE_REGISTER(CppRanker);

// Every ABI 1.51 console call from gameplay code; `probe_rust.Operator` does exactly the same.
class CppOperator : public ackee::Component {
    ACKEE_COMPONENT(CppOperator)
public:
    ACKEE_PROPERTY(bool, has) = false;
    ACKEE_PROPERTY(std::int32_t, registered) = 0;
    ACKEE_PROPERTY(bool, bad_default) = false;
    ACKEE_PROPERTY(bool, same_again) = false;
    ACKEE_PROPERTY(bool, other_def) = false;
    ACKEE_PROPERTY(double, gravity) = 0.0;
    ACKEE_PROPERTY(bool, god) = false;
    ACKEE_PROPERTY(ackee::String, mode);
    ACKEE_PROPERTY(ackee::String, lives_text);
    ACKEE_PROPERTY(bool, unknown) = false;
    ACKEE_PROPERTY(bool, set_ok) = false;
    ACKEE_PROPERTY(bool, set_refused) = false;
    ACKEE_PROPERTY(double, lives_after) = 0.0;
    ACKEE_PROPERTY(bool, generation_moved) = false;
    ACKEE_PROPERTY(bool, command_ok) = false;
    ACKEE_PROPERTY(bool, built_in_refused) = false;
    ACKEE_PROPERTY(bool, variable_refused) = false;
    ACKEE_PROPERTY(bool, none_waiting) = false;
    ACKEE_PROPERTY(ackee::String, first);
    ACKEE_PROPERTY(std::int32_t, second_length) = 0;
    ACKEE_PROPERTY(bool, third_none) = false;
    ACKEE_PROPERTY(ackee::String, mode_now);
    ACKEE_PROPERTY(bool, god_now) = false;

    void configure() {
        has = has_instruments();
        const ackee::CvarDef gravity_def{"probe.gravity", ackee::CvarKind::Float, "9.5", "how fast things fall", 0.0,
                                         100.0, {}, true, false};
        static constexpr std::array<std::string_view, 3> modes{"easy", "normal", "hard"};
        const std::array<ackee::CvarDef, 4> defs{
            gravity_def,
            ackee::CvarDef{"probe.god", ackee::CvarKind::Bool, "false", "nothing hurts", 0.0, 0.0, {}, false, true},
            ackee::CvarDef{"probe.mode", ackee::CvarKind::Choice, "normal", "how hard", 0.0, 0.0, modes, true, false},
            ackee::CvarDef{"probe.lives", ackee::CvarKind::Int, "3", "lives at the start", 1.0, 9.0, {}, false, false},
        };
        registered = 0;
        for (const ackee::CvarDef& def : defs) {
            if (register_cvar(def)) {
                ++registered;
            }
        }
        bad_default =
            !register_cvar(ackee::CvarDef{"probe.bad", ackee::CvarKind::Int, "12", "", 1.0, 9.0, {}, false, false});
        same_again = register_cvar(gravity_def);
        ackee::CvarDef other = gravity_def;
        other.default_value = "1";
        other_def = !register_cvar(other);
        gravity = cvar_number("probe.gravity").value_or(-1.0);
        god = cvar_bool("probe.god");
        mode = cvar_text("probe.mode");
        lives_text = cvar_text("probe.lives");
        unknown = !cvar_number("probe.none") && cvar_text("probe.none").empty();
        const std::uint64_t before = cvar_generation();
        set_ok = set_cvar("probe.lives", "5");
        set_refused = !set_cvar("probe.lives", "12");
        lives_after = cvar_number("probe.lives").value_or(-1.0);
        generation_moved = cvar_generation() > before;
        command_ok = register_console_command("probe.give", "<item> [count]", "gives the player something", true);
        built_in_refused = !register_console_command("help", "", "");
        variable_refused = !register_console_command("probe.gravity", "", "");
        none_waiting = !take_console_command("probe.give");
        console_print("probe ready");
    }

    void listen() {
        const std::string given = take_console_command("probe.give").value_or("");
        first = given;
        const auto second = take_console_command("probe.give");
        second_length = second ? static_cast<std::int32_t>(second->size()) : -1;
        third_none = !take_console_command("probe.give");
        mode_now = cvar_text("probe.mode");
        god_now = cvar_bool("probe.god");
        console_print("gave " + given);
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(configure), ACKEE_FUNCTION(listen))
};
ACKEE_REGISTER(CppOperator);

// Every ABI 1.51 server call from gameplay code; `probe_rust.Broadcaster` does exactly the same.
class CppBroadcaster : public ackee::Component {
    ACKEE_COMPONENT(CppBroadcaster)
public:
    ACKEE_PROPERTY(std::int32_t, secret, ackee::replicated, ackee::owner_only) = 0;
    ACKEE_PROPERTY(std::int32_t, score, ackee::replicated, ackee::skip_owner) = 0;
    ACKEE_PROPERTY(std::int32_t, motd, ackee::replicated, ackee::initial_only) = 0;
    ACKEE_PROPERTY(bool, grouped) = false;
    ACKEE_PROPERTY(std::uint64_t, groups) = 0;
    ACKEE_PROPERTY(bool, client_grouped) = false;
    ACKEE_PROPERTY(bool, stranger) = false;
    ACKEE_PROPERTY(bool, slept) = false;
    ACKEE_PROPERTY(bool, flushed) = false;
    ACKEE_PROPERTY(bool, woke) = false;
    ACKEE_PROPERTY(bool, flush_awake) = false;
    ACKEE_PROPERTY(bool, spectating) = false;
    ACKEE_PROPERTY(bool, recording) = false;
    ACKEE_PROPERTY(bool, record_again) = false;
    ACKEE_PROPERTY(ackee::String, server_violation);
    ACKEE_PROPERTY(bool, saved) = false;
    ACKEE_PROPERTY(bool, save_escape) = false;
    ACKEE_PROPERTY(bool, save_again) = false;
    ACKEE_PROPERTY(bool, play_missing) = false;
    ACKEE_PROPERTY(bool, playing) = false;
    ACKEE_PROPERTY(bool, play_twice) = false;
    ACKEE_PROPERTY(bool, playing_at_once) = false;
    ACKEE_PROPERTY(std::uint64_t, first) = 0;
    ACKEE_PROPERTY(std::uint64_t, last) = 0;
    ACKEE_PROPERTY(std::uint32_t, keyframes) = 0;
    ACKEE_PROPERTY(std::uint64_t, start_tick) = 0;
    ACKEE_PROPERTY(bool, seek_ok) = false;
    ACKEE_PROPERTY(std::uint64_t, seek_tick) = 0;
    ACKEE_PROPERTY(ackee::String, violation);
    ACKEE_PROPERTY(bool, playing_after) = false;
    ACKEE_PROPERTY(bool, seek_after) = false;

    void serve() {
        const ackee::Entity me = entity();
        secret = 7;
        score = 11;
        motd = 3;
        grouped = net_set_groups(me, 0b101);
        groups = net_groups(me);
        client_grouped = net_set_client_groups(1, 0b100);
        stranger = net_set_client_groups(99, 1);
        slept = net_set_dormant(me, true);
        flushed = net_flush_dormancy(me);
        woke = net_set_dormant(me, false);
        flush_awake = net_flush_dormancy(me);
        spectating = net_set_spectator(1, true);
        recording = net_record_start(30, 0);
        record_again = net_record_start(30, 0);
        server_violation = net_anti_cheat_violation().value_or(std::string{});
    }

    void save() {
        save_escape = net_record_save("../escape.acknrep");
        saved = net_record_save("replays/probe.acknrep");
        save_again = net_record_save("replays/again.acknrep");
    }

    void watch() {
        play_missing = net_replay_start("replays/none.acknrep");
        playing = net_replay_start("replays/probe.acknrep");
        play_twice = net_replay_start("replays/probe.acknrep");
        playing_at_once = net_replay_state().has_value();
    }

    void scrub() {
        const ackee::ReplayState state = net_replay_state().value_or(ackee::ReplayState{});
        first = state.first;
        last = state.last;
        keyframes = state.keyframes;
        start_tick = state.tick;
        seek_ok = net_replay_seek(100);
        net_replay_set_speed(0.0f);
        const auto after = net_replay_state();
        seek_tick = after ? after->tick : 0;
        violation = net_anti_cheat_violation().value_or(std::string{});
    }

    void finish() { net_replay_stop(); }

    void after() {
        playing_after = net_replay_state().has_value();
        seek_after = net_replay_seek(5);
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(serve), ACKEE_FUNCTION(save), ACKEE_FUNCTION(watch), ACKEE_FUNCTION(scrub),
                    ACKEE_FUNCTION(finish), ACKEE_FUNCTION(after))
};
ACKEE_REGISTER(CppBroadcaster);

// Every ABI 1.51 game rules call, exactly as probe_rust's `Referee` makes them.
class CppReferee : public ackee::Component {
    ACKEE_COMPONENT(CppReferee)
public:
    ACKEE_PROPERTY(ackee::Entity, stranger);
    ACKEE_PROPERTY(ackee::Entity, camera);
    ACKEE_PROPERTY(ackee::Entity, rig);
    ACKEE_PROPERTY(ackee::Entity, told);
    ACKEE_PROPERTY(ackee::Entity, toucher);
    ACKEE_PROPERTY(bool, has) = false;
    ACKEE_PROPERTY(bool, started) = false;
    ACKEE_PROPERTY(ackee::String, state_before);
    ACKEE_PROPERTY(bool, stranger_sent) = false;
    ACKEE_PROPERTY(bool, granted) = false;
    ACKEE_PROPERTY(bool, granted_again) = false;
    ACKEE_PROPERTY(bool, granted_missing) = false;
    ACKEE_PROPERTY(bool, granted_dash) = false;
    ACKEE_PROPERTY(std::uint64_t, strike_id) = 0;
    ACKEE_PROPERTY(std::int32_t, activate_again) = 0;
    ACKEE_PROPERTY(bool, active_strike) = false;
    ACKEE_PROPERTY(std::uint32_t, early_finish) = 0;
    ACKEE_PROPERTY(bool, evented) = false;
    ACKEE_PROPERTY(std::uint32_t, finished) = 0;
    ACKEE_PROPERTY(bool, active_after) = false;
    ACKEE_PROPERTY(std::int32_t, cooling) = 0;
    ACKEE_PROPERTY(std::uint64_t, dash_id) = 0;
    ACKEE_PROPERTY(bool, cancelled_missing) = false;
    ACKEE_PROPERTY(bool, revoked) = false;
    ACKEE_PROPERTY(bool, revoked_again) = false;
    ACKEE_PROPERTY(bool, event_stranger) = false;
    ACKEE_PROPERTY(bool, viewed) = false;
    ACKEE_PROPERTY(bool, viewed_stranger) = false;
    ACKEE_PROPERTY(bool, shaken) = false;
    ACKEE_PROPERTY(std::uint64_t, modifier) = 0;
    ACKEE_PROPERTY(bool, removed) = false;
    ACKEE_PROPERTY(bool, removed_missing) = false;
    ACKEE_PROPERTY(bool, turned) = false;
    ACKEE_PROPERTY(bool, turned_stranger) = false;
    ACKEE_PROPERTY(std::uint32_t, phase_before) = 0;
    ACKEE_PROPERTY(std::uint32_t, ada) = 0;
    ACKEE_PROPERTY(std::uint32_t, bo) = 0;
    ACKEE_PROPERTY(ackee::String, bo_name);
    ACKEE_PROPERTY(ackee::String, bo_team);
    ACKEE_PROPERTY(bool, scored_waiting) = false;
    ACKEE_PROPERTY(bool, possessed) = false;
    ACKEE_PROPERTY(bool, pawn_is_me) = false;
    ACKEE_PROPERTY(bool, no_pawn) = false;
    ACKEE_PROPERTY(bool, killed) = false;
    ACKEE_PROPERTY(bool, killed_again) = false;
    ACKEE_PROPERTY(std::uint32_t, bo_deaths) = 0;
    ACKEE_PROPERTY(bool, bo_alive) = false;
    ACKEE_PROPERTY(std::uint32_t, ada_kills) = 0;
    ACKEE_PROPERTY(bool, no_player) = false;
    ACKEE_PROPERTY(std::int64_t, kept_coins) = 0;
    ACKEE_PROPERTY(bool, kept_hard) = false;
    ACKEE_PROPERTY(double, kept_speed) = 0.0;
    ACKEE_PROPERTY(ackee::String, kept_hero);
    ACKEE_PROPERTY(bool, forgot) = false;
    ACKEE_PROPERTY(bool, forgot_again) = false;
    ACKEE_PROPERTY(bool, coins_gone) = false;
    ACKEE_PROPERTY(bool, saved) = false;
    ACKEE_PROPERTY(bool, saved_wrong) = false;
    ACKEE_PROPERTY(std::uint32_t, written_at) = 0;
    ACKEE_PROPERTY(std::int64_t, record_coins) = 0;
    ACKEE_PROPERTY(ackee::String, record_visited);
    ACKEE_PROPERTY(double, record_speed) = 0.0;
    ACKEE_PROPERTY(bool, record_hard) = false;
    ACKEE_PROPERTY(ackee::String, record_hero);
    ACKEE_PROPERTY(std::int32_t, record_fields) = 0;
    ACKEE_PROPERTY(bool, no_slot) = false;
    ACKEE_PROPERTY(std::uint32_t, sense_team) = 0;
    ACKEE_PROPERTY(std::uint32_t, sense_touch) = 0;
    ACKEE_PROPERTY(ackee::String, state_first);
    ACKEE_PROPERTY(bool, sent) = false;
    ACKEE_PROPERTY(ackee::String, cues);
    ACKEE_PROPERTY(std::int32_t, cue_count) = 0;
    ACKEE_PROPERTY(bool, scored) = false;
    ACKEE_PROPERTY(std::uint32_t, phase_playing) = 0;
    ACKEE_PROPERTY(std::int32_t, ada_score) = 0;
    ACKEE_PROPERTY(ackee::String, state_after);
    ACKEE_PROPERTY(bool, stranger_state) = false;

    static constexpr std::string_view strike = "abilities/strike.ability.ron";
    static constexpr std::string_view dash = "abilities/dash.ability.ron";
    static constexpr std::string_view schema = "progress.schema.ron";

    /// Why an activation was refused, as the ABI numbers it (0 when it activated).
    static std::int32_t blocked_code(const ackee::AbilityActivation& activation) {
        return activation ? 0 : static_cast<std::int32_t>(activation.blocked);
    }
    static std::uint32_t phase_code(std::optional<ackee::MatchPhase> phase) {
        return phase ? static_cast<std::uint32_t>(*phase) : 0u;
    }
    static std::uint32_t sense_code(std::optional<ackee::Sense> sense) {
        return sense ? static_cast<std::uint32_t>(*sense) : 0u;
    }

    void begin() {
        const ackee::Entity me = entity();
        has = has_game_rules();
        // State graphs.
        started = start_state_machine(me, "ai/guard.states.ron");
        state_before = current_state(me).value_or("");
        stranger_sent = send_state_event(stranger, "alert");
        // Abilities.
        granted = grant_ability(me, strike);
        granted_again = grant_ability(me, strike);
        granted_missing = grant_ability(me, "abilities/none.ability.ron");
        granted_dash = grant_ability(me, dash);
        strike_id = activate_ability(me, strike).id;
        activate_again = blocked_code(activate_ability(me, strike));
        active_strike = ability_active(me, strike);
        early_finish = finish_ability_task(me, "Aim", true);
        evented = send_ability_event(me, "Hit");
        finished = finish_ability_task(me, "Aim", true);
        active_after = ability_active(me, strike);
        cooling = blocked_code(activate_ability(me, strike));
        dash_id = activate_ability(me, dash, true).id;
        cancelled_missing = cancel_ability(me, strike);
        revoked = revoke_ability(me, dash);
        revoked_again = revoke_ability(me, dash);
        event_stranger = send_ability_event(stranger, "Hit");
        // Cameras.
        viewed = set_view_target(camera, rig, 0.5f, ackee::CameraBlend::EaseOut);
        viewed_stranger = set_view_target(camera, stranger, 0.0f, ackee::CameraBlend::Linear);
        ackee::CameraShake shake;
        shake.duration = 0.5f;
        shake.position = ackee::Vec3{0.0f, 0.2f, 0.0f};
        shake.rotation = ackee::Vec3{2.0f, 1.0f, 0.0f};
        shake.blend_out = 0.25f;
        shake.seed = 77;
        shaken = shake_camera(shake, 1.5f);
        ackee::CameraModifier kick;
        kick.fov = 10.0f;
        kick.offset = ackee::Vec3{0.0f, 0.0f, -0.5f};
        kick.duration = 1.0f;
        kick.blend_in = 0.1f;
        kick.blend_out = 0.2f;
        modifier = add_camera_modifier(kick).value_or(0);
        removed = remove_camera_modifier(modifier);
        removed_missing = remove_camera_modifier(99);
        turned = turn_camera_rig(rig, 30.0f, -10.0f);
        turned_stranger = turn_camera_rig(stranger, 30.0f, -10.0f);
        // The match.
        phase_before = phase_code(match_phase());
        ada = join_match("Ada").value_or(0xFFFFFFFFu);
        bo = join_match("Bo").value_or(0xFFFFFFFFu);
        const ackee::MatchPlayer bo_player = match_player(bo).value_or(ackee::MatchPlayer{});
        bo_name = bo_player.name;
        bo_team = bo_player.team.value_or("");
        scored_waiting = add_score(ada, 5);
        possessed = possess(ada, me);
        pawn_is_me = pawn_of(ada) == me;
        no_pawn = !pawn_of(7).has_value();
        killed = player_killed(bo, ada);
        killed_again = player_killed(bo, ada);
        const ackee::MatchPlayer bo_after = match_player(bo).value_or(ackee::MatchPlayer{});
        bo_deaths = bo_after.deaths;
        bo_alive = bo_after.alive;
        ada_kills = match_player(ada).value_or(ackee::MatchPlayer{}).kills;
        no_player = !match_player(9).has_value();
        // Values kept across scene changes.
        const std::string hero = "a name kept across levels: " + std::string(60, 'n');
        persist("run.coins", std::int64_t{42});
        persist("run.hard", true);
        persist("run.speed", 2.5);
        persist("run.hero", hero);
        if (const auto v = persisted("run.coins"); v && std::holds_alternative<std::int64_t>(*v)) {
            kept_coins = std::get<std::int64_t>(*v);
        }
        kept_hard = persisted("run.hard") == ackee::PersistValue{true};
        if (const auto v = persisted("run.speed"); v && std::holds_alternative<double>(*v)) {
            kept_speed = std::get<double>(*v);
        }
        if (const auto v = persisted("run.hero"); v && std::holds_alternative<std::string>(*v)) {
            kept_hero = std::get<std::string>(*v);
        }
        forgot = forget_persisted("run.coins");
        forgot_again = forget_persisted("run.coins");
        coins_gone = !persisted("run.coins").has_value();
        // A typed record.
        const std::vector<std::string> visited{"docks", "mill"};
        saved = save_record(schema, "slot1",
                            {{"hero", std::string("Ada ") + std::string(300, 'h')},
                             {"hard", true},
                             {"coins", std::int64_t{42}},
                             {"speed", 2.25},
                             {"visited", visited}});
        saved_wrong = save_record(schema, "slot2",
                                  {{"hero", std::string("Bo")},
                                   {"hard", true},
                                   {"coins", 1.0},
                                   {"speed", 2.25},
                                   {"visited", visited}});
        if (const std::optional<ackee::Record> record = load_record(schema, "slot1")) {
            written_at = record->written_at;
            record_fields = static_cast<std::int32_t>(record->fields.size());
            for (const auto& [name, value] : record->fields) {
                if (name == "coins" && std::holds_alternative<std::int64_t>(value)) {
                    record_coins = std::get<std::int64_t>(value);
                } else if (name == "visited" && std::holds_alternative<std::vector<std::string>>(value)) {
                    std::string joined;
                    for (const std::string& item : std::get<std::vector<std::string>>(value)) {
                        joined += joined.empty() ? item : "|" + item;
                    }
                    record_visited = joined;
                } else if (name == "speed" && std::holds_alternative<double>(value)) {
                    record_speed = std::get<double>(value);
                } else if (name == "hard" && std::holds_alternative<bool>(value)) {
                    record_hard = std::get<bool>(value);
                } else if (name == "hero" && std::holds_alternative<std::string>(value)) {
                    record_hero = std::get<std::string>(value);
                }
            }
        }
        no_slot = !load_record(schema, "missing").has_value();
        // The senses.
        sense_team = sense_code(perception_sense(me, told));
        sense_touch = sense_code(perception_sense(me, toucher));
    }

    void middle() {
        const ackee::Entity me = entity();
        state_first = current_state(me).value_or("");
        sent = send_state_event(me, "alert");
        std::string all;
        while (const std::optional<ackee::AbilityCue> cue = next_ability_cue(me)) {
            all += cue->ability + "#" + std::to_string(cue->serial) + "#" + cue->cue + "#" +
                   (cue->predicted ? "true" : "false") + ";";
            ++cue_count;
        }
        cues = all;
        scored = add_score(ada, 5);
        phase_playing = phase_code(match_phase());
        ada_score = match_player(ada).value_or(ackee::MatchPlayer{}).score;
    }

    void finish() {
        state_after = current_state(entity()).value_or("");
        stranger_state = !current_state(stranger).has_value();
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(begin), ACKEE_FUNCTION(middle), ACKEE_FUNCTION(finish))
};
ACKEE_REGISTER(CppReferee);

// Every ABI 1.51 mix desk call, like `MixDesk` in the Rust probe.
class CppMixDesk : public ackee::Component {
    ACKEE_COMPONENT(CppMixDesk)
public:
    ACKEE_PROPERTY(bool, has) = false;
    ACKEE_PROPERTY(bool, set) = false;
    ACKEE_PROPERTY(bool, set_wrong) = false;
    ACKEE_PROPERTY(bool, gated) = false;
    ACKEE_PROPERTY(bool, gate_wrong) = false;
    ACKEE_PROPERTY(float, duck) = 0.0f;
    ACKEE_PROPERTY(bool, no_control) = false;
    ACKEE_PROPERTY(std::uint32_t, beat) = 0;
    ACKEE_PROPERTY(std::uint32_t, beat_refused) = 0;
    ACKEE_PROPERTY(std::uint32_t, curve) = 0;
    ACKEE_PROPERTY(bool, no_curve) = false;
    ACKEE_PROPERTY(std::uint32_t, hum) = 0;
    ACKEE_PROPERTY(std::uint32_t, click) = 0;
    ACKEE_PROPERTY(bool, shaped) = false;
    ACKEE_PROPERTY(bool, shape_refused) = false;
    ACKEE_PROPERTY(bool, binaural) = false;
    ACKEE_PROPERTY(std::uint32_t, posted) = 0;
    ACKEE_PROPERTY(std::uint32_t, global) = 0;
    ACKEE_PROPERTY(bool, no_post) = false;

    void mix() {
        has = has_mix_desk();
        set = set_control("duck", 0.5f);
        set_wrong = set_control("swell", 0.5f);
        gated = gate_control("swell", true);
        gate_wrong = gate_control("duck", true);
        duck = control("duck").value_or(-1.0f);
        no_control = !control("nothing").has_value();
        beat = play_on_beat(ackee::Bus::Ambience, "sounds/hit.wav", 0.8f, ackee::Quantize::Bar).handle;
        beat_refused = play_on_beat(ackee::Bus::Sfx, "sounds/hit.wav", std::numeric_limits<float>::quiet_NaN(),
                                    ackee::Quantize::Beat)
                           .handle;
        const std::optional<ackee::Rolloff> found = find_audio_curve("probe_muffled");
        curve = found ? static_cast<std::uint32_t>(*found) : 0;
        no_curve = !find_audio_curve("no_such_curve").has_value();
        ackee::Spatial bed;
        bed.rolloff = found.value_or(ackee::Rolloff::Inverse);
        const ackee::Sound sound = play_sound_at("sounds/hum.ogg", {0.0f, 0.0f, -4.0f}, 0.5f, bed.looped());
        hum = sound.handle;
        ackee::Spatial near = ackee::Spatial::range(2.0f, 20.0f);
        near.rolloff = ackee::Rolloff::Logarithmic;
        click = play_sound_at("sounds/click.wav", {0.0f, 0.0f, 0.0f}, 1.0f, near).handle;
        shaped = set_sound_shape(sound, ackee::SoundShape::box({1.0f, 2.0f, 3.0f}));
        shape_refused = !set_sound_shape(ackee::Sound{}, ackee::SoundShape::sphere(1.0f));
        set_headphones(true);
        binaural = headphones();
        posted = post_middleware_event("event:/Hum", entity()).value_or(0);
        global = post_middleware_event("event:/Music").value_or(0);
        no_post = !post_middleware_event("").has_value();
        set_middleware_parameter("Speed", 0.25f, entity());
        stop_middleware_event(posted, 0.5f);
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(mix))
};
ACKEE_REGISTER(CppMixDesk);

// Every ABI 1.51 spline call, like `Rambler` in the Rust probe.
class CppRambler : public ackee::Component {
    ACKEE_COMPONENT(CppRambler)
public:
    ACKEE_PROPERTY(ackee::Entity, road);
    ACKEE_PROPERTY(ackee::Entity, rock);
    ACKEE_PROPERTY(bool, has) = false;
    ACKEE_PROPERTY(float, length) = 0.0f;
    ACKEE_PROPERTY(bool, no_length) = false;
    ACKEE_PROPERTY(ackee::Vec3, at);
    ACKEE_PROPERTY(ackee::Vec3, forward);
    ACKEE_PROPERTY(ackee::Vec3, right);
    ACKEE_PROPERTY(ackee::Vec3, up);
    ACKEE_PROPERTY(ackee::Vec3, start);
    ACKEE_PROPERTY(bool, no_frame) = false;
    ACKEE_PROPERTY(bool, nan_refused) = false;
    ACKEE_PROPERTY(float, nearest) = 0.0f;
    ACKEE_PROPERTY(bool, no_nearest) = false;

    void ramble() {
        has = has_splines();
        length = spline_length(road).value_or(-2.0f);
        no_length = !spline_length(rock).has_value();
        if (const auto frame = spline_at(road, 5.0f)) {
            at = frame->position;
            forward = frame->forward;
            right = frame->right;
            up = frame->up;
        }
        const auto first = spline_at(road, -3.0f);
        start = first ? first->position : ackee::Vec3{};
        no_frame = !spline_at(rock, 1.0f).has_value();
        nan_refused = !spline_at(road, std::numeric_limits<float>::quiet_NaN()).has_value();
        nearest = spline_nearest(road, {12.0f, 0.0f, -5.0f}).value_or(-2.0f);
        no_nearest = !spline_nearest(rock, {}).has_value();
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(ramble))
};
ACKEE_REGISTER(CppRambler);

// Every ABI 1.51 animators' call, like `Choreographer` in the Rust probe.
class CppChoreographer : public ackee::Component {
    ACKEE_COMPONENT(CppChoreographer)
public:
    ACKEE_PROPERTY(ackee::Entity, hero);
    ACKEE_PROPERTY(ackee::Entity, matcher);
    ACKEE_PROPERTY(ackee::Entity, rock);
    ACKEE_PROPERTY(bool, has) = false;
    ACKEE_PROPERTY(float, glow) = 0.0f;
    ACKEE_PROPERTY(bool, no_curve) = false;
    ACKEE_PROPERTY(bool, rock_no_curve) = false;
    ACKEE_PROPERTY(bool, trail_open) = false;
    ACKEE_PROPERTY(bool, hit_open) = false;
    ACKEE_PROPERTY(bool, linked) = false;
    ACKEE_PROPERTY(bool, link_refused) = false;
    ACKEE_PROPERTY(bool, unlinked) = false;
    ACKEE_PROPERTY(bool, unlink_refused) = false;
    ACKEE_PROPERTY(bool, warped) = false;
    ACKEE_PROPERTY(bool, warp_refused) = false;
    ACKEE_PROPERTY(bool, cleared) = false;
    ACKEE_PROPERTY(bool, clear_refused) = false;
    ACKEE_PROPERTY(bool, has_swing) = false;
    ACKEE_PROPERTY(bool, no_fly) = false;
    ACKEE_PROPERTY(bool, rock_no_clip) = false;
    ACKEE_PROPERTY(bool, first_match) = false;
    ACKEE_PROPERTY(bool, matched) = false;
    ACKEE_PROPERTY(ackee::String, match_clip);
    ACKEE_PROPERTY(float, match_time) = 0.0f;
    ACKEE_PROPERTY(float, match_cost) = 0.0f;
    ACKEE_PROPERTY(bool, match_searched) = false;
    ACKEE_PROPERTY(bool, match_switched) = false;
    ACKEE_PROPERTY(bool, hero_no_match) = false;

    void observe() {
        has = has_animators();
        glow = animation_curve(hero, "Glow").value_or(-1.0f);
        no_curve = !animation_curve(hero, "Nothing").has_value();
        rock_no_curve = !animation_curve(rock, "Glow").has_value();
        trail_open = animation_notify_active(hero, "Trail");
        hit_open = animation_notify_active(hero, "Hit");
        linked = link_animation_layer(hero, "Guarded");
        link_refused = !link_animation_layer(hero, "NoSuchLayer");
        unlinked = unlink_animation_layer(hero, "Guarded");
        unlink_refused = !unlink_animation_layer(hero, "Guarded");
        warped = set_warp_target(hero, "Vault", {1.0f, 0.0f, -3.0f}, 0.75f);
        warp_refused = !set_warp_target(hero, "Vault", {std::numeric_limits<float>::quiet_NaN(), 0.0f, 0.0f}, 1.0f) &&
                       !set_warp_target(hero, "Ledge", {}, 0.0f) && !set_warp_target(rock, "Vault", {}, 1.0f);
        cleared = clear_warp(hero, "Vault");
        clear_refused = !clear_warp(hero, "Vault");
        has_swing = has_clip(hero, "Swing");
        no_fly = !has_clip(hero, "Fly");
        rock_no_clip = !has_clip(rock, "Swing");
        first_match = motion_match_state(matcher).has_value();
    }

    void read_match() {
        if (const auto choice = motion_match_state(matcher)) {
            matched = true;
            match_clip = choice->clip;
            match_time = choice->time;
            match_cost = choice->cost;
            match_searched = choice->searched;
            match_switched = choice->switched;
        }
        hero_no_match = !motion_match_state(hero).has_value();
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(observe), ACKEE_FUNCTION(read_match))
};
ACKEE_REGISTER(CppChoreographer);

// Every ABI 1.51 procedural call, like `Groundskeeper` in the Rust probe.
class CppGroundskeeper : public ackee::Component {
    ACKEE_COMPONENT(CppGroundskeeper)
public:
    ACKEE_PROPERTY(ackee::Entity, meadow);
    ACKEE_PROPERTY(ackee::Entity, walker);
    ACKEE_PROPERTY(bool, has) = false;
    ACKEE_PROPERTY(bool, asked) = false;
    ACKEE_PROPERTY(bool, ask_refused) = false;
    ACKEE_PROPERTY(std::uint32_t, cells) = 0;
    ACKEE_PROPERTY(std::int32_t, first_x) = 0;
    ACKEE_PROPERTY(std::int32_t, last_x) = 0;
    ACKEE_PROPERTY(std::uint64_t, first_hash) = 0;
    ACKEE_PROPERTY(std::uint64_t, last_hash) = 0;
    ACKEE_PROPERTY(bool, no_cells) = false;
    ACKEE_PROPERTY(std::uint32_t, near) = 0;
    ACKEE_PROPERTY(ackee::Entity, nearest);
    ACKEE_PROPERTY(ackee::Entity, farthest);
    ACKEE_PROPERTY(std::uint64_t, key) = 0;
    ACKEE_PROPERTY(bool, no_key) = false;
    ACKEE_PROPERTY(bool, removed) = false;
    ACKEE_PROPERTY(bool, remove_refused) = false;
    ACKEE_PROPERTY(bool, followed) = false;
    ACKEE_PROPERTY(bool, follow_refused) = false;

    void ask() {
        has = has_procedural();
        asked = request_procedural_cells(meadow, {ackee::CellXZ{0, 0}, ackee::CellXZ{1, 0}});
        ask_refused = !request_procedural_cells(walker, {ackee::CellXZ{0, 0}});
    }

    void look() {
        const std::vector<ackee::ProceduralCell> held = procedural_cells(meadow);
        cells = static_cast<std::uint32_t>(held.size());
        if (!held.empty()) {
            first_x = held.front().cell.x;
            last_x = held.back().cell.x;
            first_hash = held.front().hash;
            last_hash = held.back().hash;
        }
        no_cells = procedural_cells(walker).empty();
        const std::vector<ackee::Entity> found = procedural_near(meadow, {8.0f, 0.0f, 8.0f}, 6.0f);
        near = static_cast<std::uint32_t>(found.size());
        nearest = found.empty() ? ackee::Entity{} : found.front();
        farthest = found.empty() ? ackee::Entity{} : found.back();
        key = procedural_key(nearest).value_or(0);
        no_key = !procedural_key(walker).has_value();
        removed = procedural_remove(meadow, key);
        remove_refused = !procedural_remove(meadow, 0) && !procedural_remove(walker, key) &&
                         procedural_near(walker, {}, 100.0f).empty();
        followed = follow_streaming_sources(meadow);
        follow_refused = !follow_streaming_sources(walker);
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(ask), ACKEE_FUNCTION(look))
};
ACKEE_REGISTER(CppGroundskeeper);

// A spawned prefab's component for `CppQuartermaster`, like `Bolt` in the Rust probe.
class CppBolt : public ackee::Component {
    ACKEE_COMPONENT(CppBolt)
public:
    ACKEE_PROPERTY(float, dir_x) = 0.0f;
    ACKEE_PROPERTY(ackee::String, owner);
    ACKEE_PROPERTY(std::int32_t, hp) = 0;
    ACKEE_PROPERTY(float, seen_dir_x) = 0.0f;
    ACKEE_PROPERTY(ackee::String, seen_owner);
    ACKEE_PROPERTY(std::int32_t, seen_hp) = 0;

    void on_begin_play() override {
        seen_dir_x = dir_x.get();
        seen_owner = std::string(owner->view());
        seen_hp = hp.get();
    }
};
ACKEE_REGISTER(CppBolt);

// ABI 1.51's `prefab_spawn_with`, like `Quartermaster` in the Rust probe.
class CppQuartermaster : public ackee::Component {
    ACKEE_COMPONENT(CppQuartermaster)
public:
    ACKEE_PROPERTY(ackee::String, bolt_type);
    ACKEE_PROPERTY(bool, has) = false;
    ACKEE_PROPERTY(ackee::Entity, spawned);
    ACKEE_PROPERTY(bool, no_type) = false;
    ACKEE_PROPERTY(bool, no_field) = false;
    ACKEE_PROPERTY(bool, wrong_value) = false;

    void spawn() {
        const std::string bolt(bolt_type->view());
        const ackee::Transform at = ackee::Transform::from_translation({3.0f, 0.0f, 0.0f});
        has = has_spawn_with();
        spawned = spawn_prefab_with("prefabs/bolt.ron", at,
                                    {{bolt, "dir_x", 0.5f},
                                     {bolt, "owner", std::string_view{"ranger"}},
                                     {bolt, "hp", std::int32_t{3}}});
        const ackee::Entity none{};
        no_type = spawn_prefab_with("prefabs/bolt.ron", at, {{"NoSuchType", "hp", std::int32_t{1}}}) == none;
        no_field = spawn_prefab_with("prefabs/bolt.ron", at, {{bolt, "speed", 1.0f}}) == none;
        wrong_value = spawn_prefab_with("prefabs/bolt.ron", at, {{bolt, "hp", 1.0f}}) == none;
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(spawn))
};
ACKEE_REGISTER(CppQuartermaster);

// Every ABI 1.51 cinematics call from gameplay code, like `Cinematographer` in the Rust probe.
class CppCinematographer : public ackee::Component {
    ACKEE_COMPONENT(CppCinematographer)
public:
    ACKEE_PROPERTY(ackee::Entity, lamp);
    ACKEE_PROPERTY(ackee::Entity, stand_in);
    ACKEE_PROPERTY(ackee::Entity, rig);
    ACKEE_PROPERTY(std::uint32_t, cut) = 0;
    ACKEE_PROPERTY(std::uint32_t, shot) = 0;
    ACKEE_PROPERTY(bool, has) = false;
    ACKEE_PROPERTY(bool, no_path) = false;
    ACKEE_PROPERTY(bool, bound) = false;
    ACKEE_PROPERTY(bool, no_shot) = false;
    ACKEE_PROPERTY(float, fade_before) = 0.0f;
    ACKEE_PROPERTY(bool, rail_set) = false;
    ACKEE_PROPERTY(bool, arm_set) = false;
    ACKEE_PROPERTY(bool, rig_refused) = false;
    ACKEE_PROPERTY(float, rail) = 0.0f;
    ACKEE_PROPERTY(bool, no_rig) = false;
    ACKEE_PROPERTY(bool, looked) = false;
    ACKEE_PROPERTY(bool, focused) = false;
    ACKEE_PROPERTY(float, focus_offset) = 0.0f;
    ACKEE_PROPERTY(bool, look_refused) = false;
    ACKEE_PROPERTY(bool, recording) = false;
    ACKEE_PROPERTY(bool, record_refused) = false;
    ACKEE_PROPERTY(bool, bind_late) = false;
    ACKEE_PROPERTY(float, time_before) = 0.0f;
    ACKEE_PROPERTY(bool, paused) = false;
    ACKEE_PROPERTY(bool, sought) = false;
    ACKEE_PROPERTY(float, sought_time) = 0.0f;
    ACKEE_PROPERTY(bool, seek_refused) = false;
    ACKEE_PROPERTY(bool, pause_refused) = false;
    ACKEE_PROPERTY(float, shot_time) = 0.0f;
    ACKEE_PROPERTY(float, fade) = 0.0f;
    ACKEE_PROPERTY(bool, shot_done) = false;
    ACKEE_PROPERTY(float, held_time) = 0.0f;
    ACKEE_PROPERTY(bool, resumed) = false;
    ACKEE_PROPERTY(bool, stop_refused) = false;
    ACKEE_PROPERTY(bool, stopped) = false;
    ACKEE_PROPERTY(bool, stop_again) = false;
    ACKEE_PROPERTY(float, fade_after) = 0.0f;

    void begin() {
        constexpr std::string_view path = "cutscenes/probe.sequence.ron";
        has = has_cinematics();
        cut = play_sequence(path).handle;
        const ackee::SequenceHandle sequence{cut};
        no_path = !bind_sequence(sequence, "Nobody", stand_in);
        bound = bind_sequence(sequence, "Lamp", stand_in);
        shot = play_shot(path, "close").handle;
        no_shot = !play_shot(path, "missing");
        fade_before = screen_fade();
        rail_set = set_cine_camera(rig, ackee::CineControl::Rail, 0.25f);
        arm_set = set_cine_camera(rig, ackee::CineControl::CraneArm, 3.0f);
        rig_refused = !set_cine_camera(lamp, ackee::CineControl::Rail, 0.5f) &&
                      !set_cine_camera(rig, ackee::CineControl::Rail, std::numeric_limits<float>::quiet_NaN());
        rail = cine_camera(rig, ackee::CineControl::Rail).value_or(-1.0f);
        no_rig = !cine_camera(lamp, ackee::CineControl::Rail);
        looked = cine_look_at(rig, "Stand-in", 0.5f);
        focused = cine_focus_on(rig, "Stand-in", 0.25f, 0.1f);
        focus_offset = cine_camera(rig, ackee::CineControl::FocusOffset).value_or(-1.0f);
        look_refused = !cine_look_at(rig, "Lamp", -1.0f) && !cine_focus_on(lamp, "Lamp", 0.0f, 0.0f);
        recording = record_take({"Stand-in"});
        record_refused = !record_take({});
    }

    void middle() {
        const ackee::SequenceHandle sequence{cut};
        const ackee::SequenceHandle shot_played{shot};
        bind_late = !bind_sequence(sequence, "Lamp", lamp);
        time_before = sequence_time(sequence).value_or(-1.0f);
        paused = pause_sequence(sequence, true);
        sought = seek_sequence(sequence, 0.4f);
        sought_time = sequence_time(sequence).value_or(-1.0f);
        seek_refused = !seek_sequence(sequence, -1.0f) && !seek_sequence(ackee::SequenceHandle{999}, 0.5f);
        pause_refused = !pause_sequence(ackee::SequenceHandle{999}, true);
        shot_time = sequence_time(shot_played).value_or(-1.0f);
        fade = screen_fade();
    }

    void finish() {
        const ackee::SequenceHandle sequence{cut};
        const ackee::SequenceHandle shot_played{shot};
        shot_done = !sequence_time(shot_played);
        held_time = sequence_time(sequence).value_or(-1.0f);
        resumed = pause_sequence(sequence, false);
        stop_refused = !stop_take("../escape.sequence.ron") && !stop_take("takes/probe.ron");
        stopped = stop_take("takes/probe.sequence.ron");
        stop_again = !stop_take("takes/probe.sequence.ron");
        fade_after = screen_fade();
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(begin), ACKEE_FUNCTION(middle), ACKEE_FUNCTION(finish))
};
ACKEE_REGISTER(CppCinematographer);

// Every ABI 1.51 UI designer call from gameplay code, like `Designer` in the Rust probe: the C++
// SDK's own `Ui` and `Screens` and the engine's layouts and screens, drawing the same.
namespace designer {
constexpr std::string_view designed = "ui/parity.ui.ron";
constexpr std::array<std::string_view, 7> ids{"tabs", "play", "subtitles", "volume", "difficulty", "name", "pick"};
constexpr std::array<std::string_view, 3> screen_ids{"play", "options", "quit"};
} // namespace designer

class CppDesigner : public ackee::Component {
    ACKEE_COMPONENT(CppDesigner)
public:
    ACKEE_PROPERTY(std::uint32_t, text_length) = 0;
    ACKEE_PROPERTY(bool, missing) = false;
    ACKEE_PROPERTY(bool, escape) = false;
    ACKEE_PROPERTY(bool, binary) = false;
    ACKEE_PROPERTY(std::uint64_t, generation) = 0;
    ACKEE_PROPERTY(bool, no_generation) = false;
    ACKEE_PROPERTY(bool, loaded) = false;
    ACKEE_PROPERTY(bool, no_load) = false;
    ACKEE_PROPERTY(std::uint32_t, layout) = 0;
    ACKEE_PROPERTY(bool, no_layout) = false;
    ACKEE_PROPERTY(bool, set_all) = false;
    ACKEE_PROPERTY(bool, set_refused) = false;
    ACKEE_PROPERTY(bool, themed) = false;
    ACKEE_PROPERTY(bool, played) = false;
    ACKEE_PROPERTY(bool, no_animation) = false;
    ACKEE_PROPERTY(bool, went) = false;
    ACKEE_PROPERTY(bool, no_state) = false;
    ACKEE_PROPERTY(double, number) = 0.0;
    ACKEE_PROPERTY(bool, no_number) = false;
    ACKEE_PROPERTY(ackee::String, text);
    ACKEE_PROPERTY(bool, local_back) = false;
    ACKEE_PROPERTY(ackee::String, local_fired);
    ACKEE_PROPERTY(double, local_subtitles) = 0.0;
    ACKEE_PROPERTY(bool, engine_back) = false;
    ACKEE_PROPERTY(ackee::String, engine_fired);
    ACKEE_PROPERTY(double, engine_subtitles) = 0.0;
    ACKEE_PROPERTY(bool, reloaded) = false;
    ACKEE_PROPERTY(std::uint64_t, generation_after) = 0;
    ACKEE_PROPERTY(bool, reload_again) = false;
    ACKEE_PROPERTY(std::uint32_t, menu) = 0;
    ACKEE_PROPERTY(std::uint32_t, confirm) = 0;
    ACKEE_PROPERTY(bool, pushed) = false;
    ACKEE_PROPERTY(bool, push_refused) = false;
    ACKEE_PROPERTY(ackee::String, top);
    ACKEE_PROPERTY(ackee::String, local_closed);
    ACKEE_PROPERTY(ackee::String, top_after);
    ACKEE_PROPERTY(bool, popped) = false;
    ACKEE_PROPERTY(bool, pop_empty) = false;
    ACKEE_PROPERTY(bool, top_none) = false;
    ACKEE_PROPERTY(bool, closed_on_stack) = false;
    ACKEE_PROPERTY(bool, close_again) = false;

    void open() {
        using ackee::layout::Ui;
        const std::optional<std::string> source = read_asset_text(designer::designed);
        text_length = source ? static_cast<std::uint32_t>(source->size()) : 0u;
        missing = !read_asset_text("ui/missing.ui.ron");
        escape = !read_asset_text("../escape.ui.ron");
        binary = !read_asset_text("ui/binary.ui.ron");
        generation = asset_generation(designer::designed).value_or(0);
        no_generation = !asset_generation("ui/missing.ui.ron");
        ui_ = Ui::load(*this, designer::designed);
        loaded = ui_.has_value();
        no_load = !Ui::load(*this, "ui/missing.ui.ron") && !Ui::load(*this, "ui/binary.ui.ron");
        layout = open_layout(designer::designed).handle;
        no_layout = !open_layout("ui/missing.ui.ron") && !open_layout("ui/binary.ui.ron");
        const ackee::LayoutHandle h{layout};
        const ackee::LayoutHandle gone{999};
        bool all = true;
        const std::array<std::pair<std::string_view, double>, 7> numbers{{
            {"score", 1234.0},
            {"hp", 0.456},
            {"lives", 3.0},
            {"volume", 0.5},
            {"difficulty", 1.0},
            {"scroll", 10.0},
            {"fade", 0.75},
        }};
        for (const auto& [name, value] : numbers) {
            all = set_layout_number(h, name, value) && all;
            if (ui_) {
                ui_->set(name, value);
            }
        }
        all = set_layout_text(h, "name", "Ada") && all;
        const std::array<std::pair<std::string_view, bool>, 3> flags{{
            {"subtitles", true},
            {"alive", true},
            {"debug", false},
        }};
        for (const auto& [name, value] : flags) {
            all = set_layout_bool(h, name, value) && all;
            if (ui_) {
                ui_->set(name, value);
            }
        }
        set_all = all;
        set_refused = !set_layout_number(h, "", 1.0) && !set_layout_text(gone, "name", "x") &&
                      !set_layout_bool(gone, "alive", true);
        themed = set_layout_theme(h, "contrast") && !set_layout_theme(gone, "contrast");
        played = play_layout_animation(h, "intro");
        no_animation = !play_layout_animation(h, "nope");
        went = go_to_layout_state(h, "open");
        no_state = !go_to_layout_state(h, "nope");
        if (ui_) {
            ui_->set("name", "Ada");
            ui_->theme = "contrast";
            ui_->play("intro");
            ui_->go_to("open");
        }
        number = layout_number(h, "score").value_or(-1.0);
        no_number = !layout_number(gone, "score");
        text = layout_text(h, "name");
    }

    void draw_local(float dt) {
        if (!ui_) {
            return;
        }
        ui_->update(dt);
        local_back = ui_->draw(*this);
        std::string fired;
        for (std::string_view id : designer::ids) {
            if (ui_->fired(id)) {
                fired += fired.empty() ? std::string(id) : "," + std::string(id);
            }
        }
        local_fired = fired;
        local_subtitles = ui_->number("subtitles");
    }

    void draw_engine() {
        const ackee::LayoutHandle h{layout};
        engine_back = draw_layout(h);
        std::string fired;
        for (std::string_view id : designer::ids) {
            if (layout_fired(h, id)) {
                fired += fired.empty() ? std::string(id) : "," + std::string(id);
            }
        }
        engine_fired = fired;
        engine_subtitles = layout_number(h, "subtitles").value_or(-1.0);
    }

    void reload() {
        if (!ui_) {
            return;
        }
        reloaded = ui_->reload_if_changed(*this);
        generation_after = asset_generation(designer::designed).value_or(0);
        reload_again = ui_->reload_if_changed(*this);
    }

    void screens_open() {
        using ackee::layout::Ui;
        menu = open_layout("ui/menu.ui.ron").handle;
        confirm = open_layout("ui/confirm.ui.ron").handle;
        const ackee::LayoutHandle menu_layout{menu};
        const ackee::LayoutHandle confirm_layout{confirm};
        std::optional<Ui> menu_ui = Ui::load(*this, "ui/menu.ui.ron");
        std::optional<Ui> confirm_ui = Ui::load(*this, "ui/confirm.ui.ron");
        if (!menu_ui || !confirm_ui) {
            return;
        }
        screens_.push(*this, "menu", std::move(*menu_ui));
        pushed = push_screen(menu_layout, "menu");
        push_refused = !push_screen(menu_layout, "again") && !push_screen(confirm_layout, "") &&
                       !push_screen(ackee::LayoutHandle{999}, "gone");
        screens_.push(*this, "confirm", std::move(*confirm_ui));
        pushed = push_screen(confirm_layout, "confirm") && pushed;
        top = top_screen().value_or("");
    }

    void screens_local() {
        local_closed = screens_.draw(*this).value_or("");
        std::string fired;
        if (ackee::layout::Screen* m = screens_.get(std::string_view("menu"))) {
            for (std::string_view id : designer::screen_ids) {
                if (m->ui.fired(id)) {
                    fired += fired.empty() ? std::string(id) : "," + std::string(id);
                }
            }
        }
        local_fired = fired;
    }

    void screens_engine() {
        const ackee::LayoutHandle menu_layout{menu};
        engine_back = draw_screens();
        top_after = top_screen().value_or("");
        std::string fired;
        for (std::string_view id : designer::screen_ids) {
            if (layout_fired(menu_layout, id)) {
                fired += fired.empty() ? std::string(id) : "," + std::string(id);
            }
        }
        engine_fired = fired;
    }

    void screens_close() {
        const ackee::LayoutHandle menu_layout{menu};
        const ackee::LayoutHandle confirm_layout{confirm};
        popped = pop_screen();
        pop_empty = !pop_screen();
        top_none = !top_screen();
        closed_on_stack = push_screen(confirm_layout, "confirm") && close_layout(confirm_layout) && !top_screen();
        close_again = !close_layout(confirm_layout) && close_layout(menu_layout);
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(open), ACKEE_FUNCTION(draw_local, ackee::params("dt")), ACKEE_FUNCTION(draw_engine),
                    ACKEE_FUNCTION(reload), ACKEE_FUNCTION(screens_open), ACKEE_FUNCTION(screens_local),
                    ACKEE_FUNCTION(screens_engine), ACKEE_FUNCTION(screens_close))

private:
    std::optional<ackee::layout::Ui> ui_;
    ackee::layout::Screens screens_;
};
ACKEE_REGISTER(CppDesigner);

// Every ABI 1.51 low latency call, like `Pacer` in the Rust probe.
class CppPacer : public ackee::Component {
    ACKEE_COMPONENT(CppPacer)
public:
    ACKEE_PROPERTY(bool, has) = false;
    ACKEE_PROPERTY(ackee::String, technology);
    ACKEE_PROPERTY(ackee::String, reason);
    ACKEE_PROPERTY(std::uint32_t, mode_before) = 0;
    ACKEE_PROPERTY(bool, set_on) = false;
    ACKEE_PROPERTY(std::uint32_t, mode_on) = 0;
    ACKEE_PROPERTY(bool, set_boost) = false;
    ACKEE_PROPERTY(std::uint32_t, mode_boost) = 0;
    ACKEE_PROPERTY(bool, reported) = false;
    ACKEE_PROPERTY(std::uint64_t, frame) = 0;
    ACKEE_PROPERTY(std::uint32_t, driver_frames) = 0;
    ACKEE_PROPERTY(float, input_to_present_ms) = 0.0f;
    ACKEE_PROPERTY(float, driver_total_ms) = 0.0f;
    ACKEE_PROPERTY(float, driver_game_ms) = 0.0f;
    ACKEE_PROPERTY(float, driver_render_ms) = 0.0f;
    ACKEE_PROPERTY(float, simulation_ms) = 0.0f;
    ACKEE_PROPERTY(float, render_submit_ms) = 0.0f;
    ACKEE_PROPERTY(float, present_ms) = 0.0f;
    ACKEE_PROPERTY(float, driver_ms) = 0.0f;
    ACKEE_PROPERTY(float, os_render_queue_ms) = 0.0f;
    ACKEE_PROPERTY(float, gpu_render_ms) = 0.0f;

    void pace() {
        const auto number = [](ackee::LowLatencyMode mode) { return static_cast<std::uint32_t>(mode); };
        has = has_low_latency();
        const std::optional<ackee::LatencyTechnology> found = low_latency_technology();
        technology = found ? ackee::latency_technology_name(*found) : std::string_view{};
        reason = low_latency_reason().value_or(std::string{});
        mode_before = number(low_latency());
        set_on = set_low_latency(ackee::LowLatencyMode::On);
        mode_on = number(low_latency());
        set_boost = set_low_latency(ackee::LowLatencyMode::Boost);
        mode_boost = number(low_latency());
        const std::optional<ackee::LatencyReport> read = latency_report();
        reported = read.has_value();
        const ackee::LatencyReport report = read.value_or(ackee::LatencyReport{});
        const ackee::DriverLatency driver = report.driver.value_or(ackee::DriverLatency{});
        frame = report.frame;
        driver_frames = driver.frames;
        input_to_present_ms = report.input_to_present_ms;
        driver_total_ms = driver.total_ms;
        driver_game_ms = driver.game_ms;
        driver_render_ms = driver.render_ms;
        simulation_ms = driver.simulation_ms;
        render_submit_ms = driver.render_submit_ms;
        present_ms = driver.present_ms;
        driver_ms = driver.driver_ms;
        os_render_queue_ms = driver.os_render_queue_ms;
        gpu_render_ms = driver.gpu_render_ms;
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(pace))
};
ACKEE_REGISTER(CppPacer);

// ----- end of the ABI 1.51 probes -----

// Every ABI 1.31 call from gameplay code, like `Agent` in the Rust probe.
class CppAgent : public ackee::Component {
    ACKEE_COMPONENT(CppAgent)
public:
    ACKEE_PROPERTY(float, alarm) = -1.0f;
    ACKEE_PROPERTY(bool, wrong_type) = false;
    ACKEE_PROPERTY(bool, missing) = false;
    ACKEE_PROPERTY(bool, alert) = false;
    ACKEE_PROPERTY(float, home_z) = -1.0f;
    ACKEE_PROPERTY(bool, target_set) = false;
    ACKEE_PROPERTY(bool, mood_ok) = false;
    ACKEE_PROPERTY(bool, cleared) = false;
    ACKEE_PROPERTY(bool, started) = false;
    ACKEE_PROPERTY(bool, task_ok) = false;
    ACKEE_PROPERTY(bool, finished) = false;
    ACKEE_PROPERTY(bool, perceived_self) = false;
    ACKEE_PROPERTY(std::int32_t, sense) = -1;
    ACKEE_PROPERTY(bool, forgot) = false;
    ACKEE_PROPERTY(std::int32_t, query_count) = -1;
    ACKEE_PROPERTY(float, best_x) = 0.0f;
    ACKEE_PROPERTY(float, best_score) = 0.0f;
    ACKEE_PROPERTY(bool, no_query) = false;
    // What `survey` found (Phase 45d), like `Agent` in the Rust probe.
    ACKEE_PROPERTY(std::int32_t, grid_count) = -1;
    ACKEE_PROPERTY(std::int64_t, grid_hash) = 0;
    ACKEE_PROPERTY(std::int32_t, cover_count) = -1;
    ACKEE_PROPERTY(std::int64_t, cover_hash) = 0;

    // Runs `ai/grid.query.ron` and `ai/cover.query.ron` against the engine's own agents.
    void survey() {
        const ackee::Entity me = entity();
        const auto grid = env_query(me, "ai/grid.query.ron").value_or(std::vector<ackee::QueryItem>{});
        grid_count = static_cast<std::int32_t>(grid.size());
        grid_hash = query_hash(grid);
        const auto cover = env_query(me, "ai/cover.query.ron").value_or(std::vector<ackee::QueryItem>{});
        cover_count = static_cast<std::int32_t>(cover.size());
        cover_hash = query_hash(cover);
    }

    void think() {
        const ackee::Entity me = entity();
        set_blackboard_float(me, "alarm", 0.75f);
        alarm = blackboard_float(me, "alarm").value_or(-1.0f);
        wrong_type = !blackboard_int(me, "alarm").has_value() && !set_blackboard_int(me, "alarm", 3);
        missing = !blackboard_bool(me, "missing").has_value();
        alert = set_blackboard_bool(me, "alert", true) && blackboard_bool(me, "alert") == true;
        set_blackboard_vector(me, "home", ackee::Vec3{1.0f, 2.0f, 3.0f});
        const auto home = blackboard_vector(me, "home");
        home_z = home ? home->z : -1.0f;
        target_set = set_blackboard_entity(me, "target", me) && blackboard_is_set(me, "target") &&
                     blackboard_entity(me, "target") == me;
        mood_ok = set_blackboard_name(me, "mood", "wary") && blackboard_name(me, "mood") == "wary";
        cleared = clear_blackboard_key(me, "target") && !blackboard_is_set(me, "target");
        started = start_behaviour(me, "ai/hound.behaviour.ron") && behaviour_running(me) &&
                  set_behaviour_running(me, true);
        task_ok = behaviour_task(me) == "bark";
        finished = finish_behaviour_task(me, "bark", true) && !finish_behaviour_task(me, "bark", true) &&
                   !behaviour_task(me).has_value();
        report_noise(ackee::Vec3{4.0f, 0.0f, 0.0f}, 12.0f, me);
        report_damage(me, std::nullopt, 5.0f);
        perceived_self = perception_target(me) == me;
        const auto seen = perception_sense(me, me);
        sense = seen ? static_cast<std::int32_t>(*seen) : 0;
        forgot = forget_perception(me) && !perception_target(me).has_value();
        const auto items = env_query(me, "ai/cover.query.ron").value_or(std::vector<ackee::QueryItem>{});
        query_count = static_cast<std::int32_t>(items.size());
        best_x = items.empty() ? 0.0f : items[0].position.x;
        best_score = items.empty() ? 0.0f : items[0].score;
        no_query = !env_query(me, "ai/missing.query.ron").has_value();
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(think), ACKEE_FUNCTION(survey))

private:
    // FNV-1a over each item's position and score, by their bits, in order, as the Rust
    // probe's `query_hash`.
    static std::int64_t query_hash(const std::vector<ackee::QueryItem>& items) {
        std::uint64_t hash = 0xcbf29ce484222325ull;
        for (const ackee::QueryItem& item : items) {
            for (const float value : {item.position.x, item.position.y, item.position.z, item.score}) {
                std::uint32_t bits = 0;
                std::memcpy(&bits, &value, sizeof bits);
                for (int byte = 0; byte < 4; ++byte) {
                    hash = (hash ^ ((bits >> (8 * byte)) & 0xffu)) * 0x100000001b3ull;
                }
            }
        }
        return static_cast<std::int64_t>(hash);
    }
};
ACKEE_REGISTER(CppAgent);

// Writes its entity's `alarm` key every fixed step (Phase 45b): the step's count, which
// `AlarmReader` in the Rust probe and a behaviour graph read later in the same step.
class CppAlarmWriter : public ackee::Component {
    ACKEE_COMPONENT(CppAlarmWriter)
public:
    ACKEE_PROPERTY(std::int32_t, ticks) = 0;

    // Raises `alarm` on even ticks and clears it on odd ones, so a decorator that checks it
    // lets its task in every other step and blocks it in between.
    void on_fixed_tick(float) override {
        ++ticks;
        if (ticks % 2 == 0) {
            set_blackboard_int(entity(), "alarm", ticks);
        } else {
            clear_blackboard_key(entity(), "alarm");
        }
    }
};
ACKEE_REGISTER(CppAlarmWriter);

// Every ABI 1.32 call from gameplay code, like `Mechanic` in the Rust probe.
class CppMechanic : public ackee::Component {
    ACKEE_COMPONENT(CppMechanic)
public:
    ACKEE_PROPERTY(bool, set) = false;
    ACKEE_PROPERTY(bool, refused) = false;
    ACKEE_PROPERTY(std::int32_t, gear) = -9;
    ACKEE_PROPERTY(std::int32_t, wheel_count) = -1;
    ACKEE_PROPERTY(float, wheel_y) = 0.0f;
    ACKEE_PROPERTY(bool, no_wheel) = false;

    void inspect() {
        const ackee::Entity me = entity();
        ackee::VehicleInput input;
        input.throttle = 0.5f;
        input.steer = -1.0f;
        input.handbrake = true;
        set = set_vehicle_input(me, input);
        const ackee::Entity rock = find_entity("Rock").value_or(ackee::Entity{});
        refused = !set_vehicle_input(rock, input) && !vehicle_state(rock).has_value();
        const ackee::VehicleState state = vehicle_state(me).value_or(ackee::VehicleState{});
        gear = state.gear;
        wheel_count = static_cast<std::int32_t>(state.wheel_count);
        const auto wheel = vehicle_wheel(me, 0);
        wheel_y = wheel ? wheel->position.y : -1.0f;
        no_wheel = !vehicle_wheel(me, 9).has_value();
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(inspect))
};
ACKEE_REGISTER(CppMechanic);

// Every ABI 1.33 call from gameplay code, like `Skywatcher` in the Rust probe.
class CppSkywatcher : public ackee::Component {
    ACKEE_COMPONENT(CppSkywatcher)
public:
    ACKEE_PROPERTY(bool, taken) = false;

    void change_sky() {
        taken = sky_set("skies/noon.sky.ron") && sky_blend("skies/dusk.sky.ron", 3.0f) && sky_blend("", 0.0f);
        sky_rotation(45.0f);
        sky_exposure(-1.0f);
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(change_sky))
};
ACKEE_REGISTER(CppSkywatcher);

// Every ABI 1.41 call from gameplay code, like `Couch` in the Rust probe.
class CppCouch : public ackee::Component {
    ACKEE_COMPONENT(CppCouch)
public:
    ACKEE_PROPERTY(std::int32_t, count) = 0;
    ACKEE_PROPERTY(bool, keyboard) = false;
    ACKEE_PROPERTY(std::int32_t, second_pad) = 0;
    ACKEE_PROPERTY(std::int32_t, second_family) = 0;
    ACKEE_PROPERTY(bool, jumped) = false;
    ACKEE_PROPERTY(bool, keyboard_jumped) = false;
    ACKEE_PROPERTY(float, moving) = 0.0f;
    ACKEE_PROPERTY(bool, rumbled) = false;
    ACKEE_PROPERTY(bool, keyboard_rumbled) = false;
    ACKEE_PROPERTY(bool, motion) = false;
    ACKEE_PROPERTY(float, gyro_y) = 0.0f;
    ACKEE_PROPERTY(bool, trigger_set) = false;
    ACKEE_PROPERTY(bool, haptic) = false;
    ACKEE_PROPERTY(bool, deck) = false;
    ACKEE_PROPERTY(bool, steam_pad) = false;
    ACKEE_PROPERTY(bool, player_pad_steam) = false;
    ACKEE_PROPERTY(bool, empty_slot_steam) = false;
    ACKEE_PROPERTY(std::int32_t, events) = 0;
    ACKEE_PROPERTY(bool, rebound) = false;
    ACKEE_PROPERTY(bool, pad_rebound) = false;
    ACKEE_PROPERTY(bool, jumps_rebound) = false;
    ACKEE_PROPERTY(bool, menu_pushed) = false;
    ACKEE_PROPERTY(float, look_x) = 0.0f;
    ACKEE_PROPERTY(bool, popped) = false;
    ACKEE_PROPERTY(bool, popped_again) = false;
    ACKEE_PROPERTY(float, look_after) = 0.0f;
    ACKEE_PROPERTY(bool, pushed) = false;
    ACKEE_PROPERTY(bool, removed) = false;

    void play() {
        set_players_joining(true);
        count = static_cast<std::int32_t>(player_count());
        const auto first = player_info(0);
        keyboard = first && !first->pad;
        const auto second = player_info(1);
        second_pad = second && second->pad ? static_cast<std::int32_t>(second->pad->raw()) : -1;
        second_family = second && second->family ? static_cast<std::int32_t>(*second->family) - 1 : -1;
        jumped = player_action_down(1, "Jump");
        keyboard_jumped = player_action_down(0, "Jump");
        moving = player_axis(0, "MoveRight");
        rumbled = player_rumble(1, 0.5f, 0.5f, 0.1f);
        keyboard_rumbled = player_rumble(0, 0.5f, 0.5f, 0.1f);
        const ackee::Pad pad = ackee::Pad::slot(1);
        motion = pad_capabilities(pad).motion;
        const auto sensed = pad_motion(pad);
        gyro_y = sensed ? sensed->gyro.y : 0.0f;
        trigger_set = set_trigger_effect(pad, true, ackee::TriggerEffect{ackee::TriggerEffect::Kind::Feedback, 0.3f, 0.0f, 0.7f});
        haptic = haptic_pulse(pad, false, 1.0f, 0.1f);
        deck = on_steam_deck();
        // ABI 1.53: Steam Input reads slot 7, and nothing on it has been pressed.
        steam_pad = pad_steam_input(ackee::Pad::slot(7));
        player_pad_steam = pad_steam_input();
        empty_slot_steam = pad_steam_input(ackee::Pad::slot(4));
        events = static_cast<std::int32_t>(player_events().size());
        // The keyboard pressed D this frame: Jump is D for player 0 now. The pad pressed
        // nothing new, so player 1 has nothing to rebind to.
        rebound = player_rebind(0, "", "Jump");
        pad_rebound = player_rebind(1, "", "Jump");
        jumps_rebound = player_action_down(0, "Jump");
        // Player 0's menu has a Look vector, read while it is open.
        menu_pushed = player_push_context(0, "Menu");
        look_x = player_vector(0, "Look").x;
        popped = player_pop_context(0, "Menu");
        popped_again = player_pop_context(0, "Menu");
        look_after = player_vector(0, "Look").x;
        pushed = player_push_context(1, "Menu");
        removed = remove_player(1);
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(play))
};
ACKEE_REGISTER(CppCouch);

// Every ABI 1.42 call from gameplay code, like `Lifeline` in the Rust probe.
class CppLifeline : public ackee::Component {
    ACKEE_COMPONENT(CppLifeline)
public:
    ACKEE_PROPERTY(bool, talking) = false;
    ACKEE_PROPERTY(bool, quiet) = false;
    ACKEE_PROPERTY(bool, sending) = false;
    ACKEE_PROPERTY(bool, reconnecting) = false;
    ACKEE_PROPERTY(std::int32_t, events) = 0;
    ACKEE_PROPERTY(std::int32_t, rejoined_old) = 0;
    ACKEE_PROPERTY(std::int32_t, rejoined_new) = 0;
    ACKEE_PROPERTY(std::int32_t, successor) = 0;
    ACKEE_PROPERTY(bool, became_host) = false;

    void play() {
        voice_set_mode(ackee::TalkMode::PushToTalk);
        voice_set_push_to_talk(true);
        voice_set_muted(false);
        voice_mute_player(3, true);
        voice_set_volume(2, 1.5f);
        voice_set_range(20.0f);
        voice_set_range(std::nullopt);
        talking = voice_talking(2);
        quiet = !voice_talking(3);
        sending = voice_sending();
        reconnecting = net_reconnecting();
        const auto happened = connection_events();
        events = static_cast<std::int32_t>(happened.size());
        for (const ackee::ConnectionEvent& event : happened) {
            switch (event.kind) {
                case ackee::ConnectionEvent::Kind::Rejoined:
                    rejoined_old = static_cast<std::int32_t>(event.client);
                    rejoined_new = static_cast<std::int32_t>(event.new_client);
                    break;
                case ackee::ConnectionEvent::Kind::HostLeft:
                    successor = static_cast<std::int32_t>(event.client);
                    break;
                case ackee::ConnectionEvent::Kind::BecameHost:
                    became_host = true;
                    break;
                default:
                    break;
            }
        }
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(play))
};
ACKEE_REGISTER(CppLifeline);

// Every ABI 1.45 call from gameplay code, like `Synthesist` in the Rust probe.
class CppSynthesist : public ackee::Component {
    ACKEE_COMPONENT(CppSynthesist)
public:
    ACKEE_PROPERTY(std::int32_t, engine) = 0;
    ACKEE_PROPERTY(bool, missing) = false;
    ACKEE_PROPERTY(std::int32_t, horn) = 0;
    ACKEE_PROPERTY(bool, moved) = false;
    ACKEE_PROPERTY(bool, revved) = false;
    ACKEE_PROPERTY(bool, unknown) = false;
    ACKEE_PROPERTY(float, rpm) = 0.0f;
    ACKEE_PROPERTY(bool, fired) = false;
    ACKEE_PROPERTY(bool, playing) = false;
    ACKEE_PROPERTY(bool, stopped) = false;

    void play() {
        const auto started = play_synth("engine.synth.ron", 0.8f);
        engine = started ? static_cast<std::int32_t>(started->handle) : -1;
        missing = !play_synth("nope.synth.ron", 1.0f);
        const auto honk = play_synth_at("horn.synth.ron", ackee::Vec3{3.0f, 0.0f, 1.0f}, 1.0f);
        horn = honk ? static_cast<std::int32_t>(honk->handle) : -1;
        moved = honk && set_synth_position(*honk, ackee::Vec3{0.0f, 0.0f, 9.0f});
        const ackee::SynthHandle synth = started.value_or(ackee::SynthHandle{});
        revved = set_synth_parameter(synth, "rpm", 2500.0f);
        unknown = set_synth_parameter(synth, "load", 1.0f);
        rpm = synth_parameter(synth, "rpm").value_or(-1.0f);
        fired = fire_synth_trigger(synth, "backfire");
        playing = synth_playing(synth);
        stopped = stop_synth(synth, 0.5f);
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(play))
};
ACKEE_REGISTER(CppSynthesist);

// Every ABI 1.46 call from gameplay code, like `Reacher` in the Rust probe.
class CppReacher : public ackee::Component {
    ACKEE_COMPONENT(CppReacher)
public:
    ACKEE_PROPERTY(bool, reached) = false;
    ACKEE_PROPERTY(bool, turned) = false;
    ACKEE_PROPERTY(bool, unknown) = false;
    ACKEE_PROPERTY(bool, elsewhere) = false;
    ACKEE_PROPERTY(bool, pinned) = false;
    ACKEE_PROPERTY(bool, cleared) = false;
    ACKEE_PROPERTY(bool, stiffened) = false;
    ACKEE_PROPERTY(bool, no_joint) = false;
    ACKEE_PROPERTY(bool, leaning) = false;
    ACKEE_PROPERTY(float, error) = 0.0f;
    ACKEE_PROPERTY(bool, unsolved) = false;

    void play(ackee::Entity hero) {
        const ackee::Vec3 ledge{0.5f, 1.5f, 0.0f};
        reached = set_effector(hero, "left_hand", ledge, std::nullopt, 1.0f);
        turned = set_effector(hero, "head", ackee::Vec3{0.0f, 1.75f, 0.0f}, ackee::Quat::identity(), 0.5f);
        unknown = set_effector(hero, "tail", ackee::Vec3{}, std::nullopt, 1.0f);
        elsewhere = set_effector(entity(), "left_hand", ledge, std::nullopt, 1.0f);
        pinned = pin_effector(hero, "left_foot", 1.0f);
        cleared = clear_effector(hero, "head");
        stiffened = set_ik_joint(hero, "spine", 0.5f, 30.0f);
        no_joint = set_ik_joint(hero, "tail", 0.5f, 30.0f);
        leaning = set_ik_body(hero, 0.25f, 0.75f);
        error = effector_error(hero, "left_hand").value_or(-1.0f);
        unsolved = !effector_error(hero, "head");
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(play, ackee::params("hero")))
};
ACKEE_REGISTER(CppReacher);

// Every ABI 1.47 call from gameplay code, like `Observer` in the Rust probe.
class CppObserver : public ackee::Component {
    ACKEE_COMPONENT(CppObserver)
public:
    ACKEE_PROPERTY(bool, required) = false;
    ACKEE_PROPERTY(bool, chained) = false;
    ACKEE_PROPERTY(bool, itself) = false;
    ACKEE_PROPERTY(bool, unknown) = false;
    ACKEE_PROPERTY(bool, added) = false;
    ACKEE_PROPERTY(bool, removed) = false;
    ACKEE_PROPERTY(bool, event) = false;
    ACKEE_PROPERTY(bool, no_function) = false;
    ACKEE_PROPERTY(bool, no_subject) = false;
    ACKEE_PROPERTY(bool, elsewhere) = false;
    ACKEE_PROPERTY(bool, stopped) = false;
    ACKEE_PROPERTY(bool, stale) = false;
    ACKEE_PROPERTY(bool, triggered) = false;
    ACKEE_PROPERTY(bool, unnamed) = false;
    ACKEE_PROPERTY(std::int32_t, seen) = 0;
    ACKEE_PROPERTY(std::int32_t, heard) = 0;
    ACKEE_PROPERTY(std::int32_t, lost) = 0;
    ACKEE_PROPERTY(ackee::Entity, subject);

    void play(ackee::Entity hero) {
        required = require_component("Ward", "Shield");
        chained = require_component("Shield", "CppObserver");
        itself = require_component("Ward", "Ward");
        unknown = require_component("Ward", "Nothing");
        const ackee::Entity me = entity();
        added = observe(me, "CppObserver", "on_seen", ackee::Observe::added, "Shield").has_value();
        removed = observe(me, "CppObserver", "on_lost", ackee::Observe::removed, "Shield").has_value();
        event = observe(me, "CppObserver", "on_heard", ackee::Observe::event, "ping").has_value();
        no_function = !observe(me, "CppObserver", "nothing", ackee::Observe::added, "Shield");
        no_subject = !observe(me, "CppObserver", "on_seen", ackee::Observe::added, "Nothing");
        elsewhere = !observe(hero, "CppObserver", "on_seen", ackee::Observe::added, "Shield");
        const std::optional<std::uint32_t> changed =
            observe(me, "CppObserver", "on_seen", ackee::Observe::changed, "Ward");
        stopped = changed && stop_observing(*changed);
        stale = changed && !stop_observing(*changed);
        triggered = trigger_event(hero, "ping");
        unnamed = trigger_event(hero, "");
    }
    void on_seen(ackee::Entity who) {
        seen += 1;
        subject = who;
    }
    void on_heard(ackee::Entity who) {
        heard += 1;
        subject = who;
    }
    void on_lost(ackee::Entity who) {
        lost += 1;
        subject = who;
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(play, ackee::params("hero")),
                    ACKEE_FUNCTION(on_seen, ackee::params("subject")),
                    ACKEE_FUNCTION(on_heard, ackee::params("subject")),
                    ACKEE_FUNCTION(on_lost, ackee::params("subject")))
};
ACKEE_REGISTER(CppObserver);

// Every ABI 1.49 call from gameplay code, like `FollowUp` in the Rust probe.
class CppFollowUp : public ackee::Component {
    ACKEE_COMPONENT(CppFollowUp)
public:
    ACKEE_PROPERTY(bool, migration_took) = false;
    ACKEE_PROPERTY(bool, migration_on) = false;
    ACKEE_PROPERTY(std::int32_t, reason_length) = 0;
    ACKEE_PROPERTY(bool, deleted) = false;
    ACKEE_PROPERTY(bool, deleted_again) = false;
    ACKEE_PROPERTY(bool, bus_eq) = false;
    ACKEE_PROPERTY(bool, sound_eq) = false;
    ACKEE_PROPERTY(bool, silent_eq) = false;
    ACKEE_PROPERTY(bool, lens_before) = false;
    ACKEE_PROPERTY(bool, lens_after) = false;
    ACKEE_PROPERTY(std::int32_t, bindings_before) = 0;
    ACKEE_PROPERTY(bool, first_is_space) = false;
    ACKEE_PROPERTY(bool, bound) = false;
    ACKEE_PROPERTY(std::int32_t, bindings_after) = 0;
    ACKEE_PROPERTY(float, axis_threshold) = 0.0f;
    ACKEE_PROPERTY(bool, other_key_refused) = false;
    ACKEE_PROPERTY(bool, depth_set) = false;
    ACKEE_PROPERTY(bool, no_canvas) = false;
    ACKEE_PROPERTY(float, near_band) = 0.0f;
    ACKEE_PROPERTY(float, mid) = 0.0f;
    ACKEE_PROPERTY(float, cull) = 0.0f;
    ACKEE_PROPERTY(bool, bands_set) = false;
    ACKEE_PROPERTY(bool, bands_refused) = false;
    ACKEE_PROPERTY(bool, impostor_set) = false;
    ACKEE_PROPERTY(bool, impostor_cleared) = false;
    ACKEE_PROPERTY(std::int32_t, particles) = 0;
    ACKEE_PROPERTY(bool, hash_matches) = false;

    void play(ackee::Entity crowd, ackee::Entity canvas) {
        migration_took = net_set_host_migration(true);
        migration_on = net_host_migration();
        const std::optional<std::string> reason = platform_services_reason();
        reason_length = reason ? static_cast<std::int32_t>(reason->size()) : -1;
        deleted = delete_save("slot1");
        deleted_again = delete_save("slot1");
        sky_image_weight(0.25f);
        sky_night(2.0f, true);
        bus_eq = set_bus_eq(ackee::Bus::Music, ackee::EqBand::Peak, 3000.0f, -6.0f, 1.4f, 0.5f);
        sound_eq = set_sound_eq(ackee::Sound{7}, ackee::EqBand::HighShelf, 8000.0f, 3.0f, 0.7f, 0.0f);
        silent_eq = set_sound_eq(ackee::Sound{}, ackee::EqBand::LowShelf, 100.0f, 0.0f, 1.0f, 0.0f);
        lens_before = lens_drops();
        set_lens_drops(false);
        lens_after = lens_drops();
        const std::vector<ackee::InputBinding> before = input_bindings("", "Jump");
        bindings_before = static_cast<std::int32_t>(before.size());
        first_is_space = !before.empty() && before.front() == ackee::InputBinding::key(ackee::Key::Space);
        const std::array<ackee::InputBinding, 2> two{ackee::InputBinding::key(ackee::Key::Up),
                                                     ackee::InputBinding::pad_axis(ackee::PadAxis::LeftY, true, 0.25f)};
        bound = set_input_bindings("", "Jump", two);
        const std::vector<ackee::InputBinding> after = input_bindings("", "Jump");
        bindings_after = static_cast<std::int32_t>(after.size());
        axis_threshold = after.size() > 1 && after[1].kind == ackee::InputBinding::Kind::PadAxis ? after[1].threshold
                                                                                                 : -1.0f;
        const std::array<ackee::InputBinding, 1> other{ackee::InputBinding::other_key()};
        other_key_refused = !set_input_bindings("", "Jump", other);
        ui_accessible(ackee::AccessRole::Slider, "Volume: 80%", true);
        depth_set = set_world_canvas_depth_test(canvas, true);
        no_canvas = !set_world_canvas_depth_test(entity(), true);
        const ackee::CrowdBands bands = crowd_bands(crowd).value_or(ackee::CrowdBands{});
        near_band = bands.near_distance;
        mid = bands.mid_distance;
        cull = bands.cull_distance;
        bands_set = set_crowd_bands(crowd, ackee::CrowdBands{10.0f, 40.0f, 0.0f});
        bands_refused = !set_crowd_bands(crowd, ackee::CrowdBands{50.0f, 40.0f, 0.0f});
        impostor_set = set_impostor(crowd, ackee::Impostor{});
        impostor_cleared = clear_impostor(crowd);
        particles = static_cast<std::int32_t>(particle_count(crowd));
        hash_matches = particle_state_hash(crowd) == 0x1234'5678'9abc'def0ull;
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(play, ackee::params("crowd", "canvas")))
};
ACKEE_REGISTER(CppFollowUp);

// ABI 1.49 (Phase 66a): what a component requires, said in the module, like `Patient`.
class CppPatient : public ackee::Component {
    ACKEE_COMPONENT(CppPatient)
public:
    ACKEE_PROPERTY(std::int32_t, ticks) = 0;
};
ACKEE_REGISTER(CppPatient);
ACKEE_REQUIRE(CppPatient, "CppMedic", "Shield");

// What a `CppPatient` brings with it.
class CppMedic : public ackee::Component {
    ACKEE_COMPONENT(CppMedic)
public:
    ACKEE_PROPERTY(std::int32_t, visits) = 0;
};
ACKEE_REGISTER(CppMedic);

// A requirement on a module loaded later, like `Waiter`.
class CppWaiter : public ackee::Component {
    ACKEE_COMPONENT(CppWaiter)
public:
    ACKEE_PROPERTY(std::int32_t, ticks) = 0;
};
ACKEE_REGISTER(CppWaiter);
ACKEE_REQUIRE(CppWaiter, "later.Wanted");

// Every ABI 1.48 call from gameplay code, like `Crowder` in the Rust probe.
class CppCrowder : public ackee::Component {
    ACKEE_COMPONENT(CppCrowder)
public:
    ACKEE_PROPERTY(std::int32_t, agents) = 0;
    ACKEE_PROPERTY(std::int32_t, arrived) = 0;
    ACKEE_PROPERTY(std::int32_t, added) = 0;
    ACKEE_PROPERTY(bool, refused) = false;
    ACKEE_PROPERTY(float, x) = 0.0f;
    ACKEE_PROPERTY(float, height) = 0.0f;
    ACKEE_PROPERTY(float, z) = 0.0f;
    ACKEE_PROPERTY(float, pace) = 0.0f;
    ACKEE_PROPERTY(float, goal_z) = 0.0f;
    ACKEE_PROPERTY(bool, there) = false;
    ACKEE_PROPERTY(std::int32_t, band) = 0;
    ACKEE_PROPERTY(bool, missing) = false;
    ACKEE_PROPERTY(bool, sent) = false;
    ACKEE_PROPERTY(bool, removed) = false;
    ACKEE_PROPERTY(bool, stale) = false;

    void play(ackee::Entity crowd) {
        agents = static_cast<std::int32_t>(crowd_agent_count(crowd));
        arrived = static_cast<std::int32_t>(crowd_arrived_count(crowd));
        const std::optional<std::uint32_t> agent =
            add_crowd_agent(crowd, ackee::Vec3{0.0f, 5.0f, -5.0f}, ackee::Vec3{20.0f, 0.0f, 10.0f});
        added = agent ? static_cast<std::int32_t>(*agent) : -1;
        refused = !add_crowd_agent(entity(), ackee::Vec3{}, ackee::Vec3{});
        const ackee::CrowdAgent walker = crowd_agent(crowd, 3).value_or(ackee::CrowdAgent{});
        x = walker.position.x;
        height = walker.position.y;
        z = walker.position.z;
        pace = walker.velocity.x;
        goal_z = walker.goal.z;
        there = walker.arrived;
        band = static_cast<std::int32_t>(walker.band);
        missing = !crowd_agent(crowd, 30);
        sent = set_crowd_agent_goal(crowd, 3, ackee::Vec3{-20.0f, 1.0f, 10.0f});
        removed = remove_crowd_agent(crowd, 3);
        stale = !remove_crowd_agent(crowd, 30);
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(play, ackee::params("crowd")))
};
ACKEE_REGISTER(CppCrowder);

// Every ABI 1.44 call from gameplay code, like `Crowded` in the Rust probe.
class CppCrowded : public ackee::Component {
    ACKEE_COMPONENT(CppCrowded)
public:
    ACKEE_PROPERTY(std::int32_t, members) = 0;
    ACKEE_PROPERTY(std::int32_t, clip) = 0;
    ACKEE_PROPERTY(float, speed) = 0.0f;
    ACKEE_PROPERTY(bool, placed) = false;
    ACKEE_PROPERTY(std::int32_t, added) = 0;
    ACKEE_PROPERTY(bool, played) = false;
    ACKEE_PROPERTY(float, strength) = 0.0f;
    ACKEE_PROPERTY(bool, tuned) = false;
    ACKEE_PROPERTY(bool, missing) = false;
    ACKEE_PROPERTY(bool, disabled) = false;

    void play(ackee::Entity crowd) {
        members = static_cast<std::int32_t>(crowd_member_count(crowd));
        const ackee::CrowdMember member = crowd_member(crowd, 4).value_or(ackee::CrowdMember{});
        clip = static_cast<std::int32_t>(member.clip);
        speed = member.speed;
        ackee::CrowdMember walker = member;
        walker.clip = 2;
        walker.speed = 0.5f;
        placed = set_crowd_member(crowd, 3, walker);
        ackee::CrowdMember newcomer = walker;
        newcomer.position = ackee::Vec3{4.0f, 0.0f, 0.0f};
        const auto index = add_crowd_member(crowd, newcomer);
        added = index ? static_cast<std::int32_t>(*index) : -1;
        played = play_crowd_clip(crowd, 5, "wave", 0.5f, 2.0f);
        const auto value = post_effect_parameter("vignette", "strength");
        strength = value ? (*value)[0] : -1.0f;
        tuned = set_post_effect_parameter("vignette", "strength", {0.7f, 0.0f, 0.0f, 1.0f});
        missing = !post_effect_parameter("grain", "amount");
        disabled = enable_post_effect("vignette", false);
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(play, ackee::params("crowd")))
};
ACKEE_REGISTER(CppCrowded);

// Every ABI 1.43 call from gameplay code, like `Rubble` in the Rust probe.
class CppRubble : public ackee::Component {
    ACKEE_COMPONENT(CppRubble)
public:
    ACKEE_PROPERTY(std::int32_t, area) = 0;
    ACKEE_PROPERTY(std::int32_t, hit) = 0;
    ACKEE_PROPERTY(std::int32_t, shattered) = 0;
    ACKEE_PROPERTY(std::int32_t, pieces_off) = 0;
    ACKEE_PROPERTY(std::int32_t, hash_low) = 0;
    ACKEE_PROPERTY(bool, pushed) = false;
    ACKEE_PROPERTY(float, volume) = 0.0f;
    ACKEE_PROPERTY(bool, softened) = false;

    void play(ackee::Entity wall, ackee::Entity jelly) {
        area = static_cast<std::int32_t>(destruction_damage_at(ackee::Vec3{0.0f, 2.0f, 0.0f}, 1.5f, 400.0f));
        hit = static_cast<std::int32_t>(destructible_damage(wall, ackee::Vec3{}, 1.0f, 50.0f));
        shattered = static_cast<std::int32_t>(destructible_shatter(wall));
        const auto state = destructible_state(wall);
        pieces_off = state ? static_cast<std::int32_t>(state->pieces_off) : -1;
        hash_low = static_cast<std::int32_t>(static_cast<std::uint32_t>(destructible_hash(wall)));
        pushed = soft_body_impulse(jelly, ackee::Vec3{}, 0.5f, ackee::Vec3{0.0f, 9.0f, 0.0f});
        volume = soft_body_volume(jelly).value_or(-1.0f);
        softened = soft_body_set_compliance(jelly, 0.01f, 0.0f);
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(play, ackee::params("wall", "jelly")))
};
ACKEE_REGISTER(CppRubble);

// The widget kit through a scripted run, like `Menus` in the Rust probe: the log and the
// draws must match.
class CppMenus : public ackee::Component {
    ACKEE_COMPONENT(CppMenus)
public:
    ACKEE_PROPERTY(ackee::String, log);

    void play() {
        using ackee::Rect;
        using ackee::Vec2;
        using ackee::WidgetInput;
        ackee::Widgets ui;
        bool subtitles = false;
        int difficulty = 0;
        float volume = 0.5f;
        std::size_t picked = 0;
        std::size_t first = 0;
        std::size_t tab = 0;
        std::string name;
        bool waiting = false;
        const std::array<std::string_view, 5> items{"Ash", "Birch", "Cedar", "Dogwood", "Elm"};
        const std::array<std::string_view, 2> tab_names{"Game", "Audio"};
        const std::optional<Vec2> slider = Vec2{305.0f, 197.0f};
        const std::optional<Vec2> list = Vec2{100.0f, 240.0f};
        const std::optional<Vec2> field = Vec2{300.0f, 318.0f};
        std::vector<WidgetInput> script(18);
        script[1].down = true;
        script[2].accept = true;
        script[3].down = script[3].right = true;
        script[4].down = script[4].right = true;
        script[5].mouse = slider;
        script[5].click = script[5].held = true;
        for (int f = 6; f <= 8; ++f) {
            script[f].mouse = slider;
            script[f].down = true;
        }
        script[9].mouse = slider;
        script[9].accept = true;
        script[10].mouse = list;
        script[10].wheel = 1.0f;
        script[11].mouse = list;
        script[11].next_tab = true;
        script[12].mouse = field;
        script[12].click = script[12].held = true;
        script[12].typed = "Ada";
        script[13].mouse = field;
        script[13].erase = true;
        script[14].mouse = field;
        script[14].down = script[14].accept = true;
        script[15].mouse = field;
        script[15].back = script[15].accept = true;
        script[16].mouse = field;
        script[16].down = true;
        script[17].mouse = field;
        script[17].up = true;
        std::string out;
        for (std::size_t frame = 0; frame < script.size(); ++frame) {
            const bool back = ui.begin_with(script[frame], waiting);
            std::string line = std::format("{}:", frame);
            if (back) {
                line += " back";
                waiting = false;
            }
            ui.panel(*this, Rect{20.0f, 10.0f, 440.0f, 420.0f});
            if (const auto t = ui.tabs(*this, Rect{40.0f, 20.0f, 400.0f, 30.0f}, tab_names, tab)) {
                tab = *t;
                line += std::format(" tab={}", *t);
            }
            if (ui.button(*this, Rect{40.0f, 60.0f, 400.0f, 36.0f}, "Play", true)) {
                line += " play";
            }
            if (const auto on = ui.toggle(*this, Rect{40.0f, 100.0f, 400.0f, 36.0f}, "Subtitles", subtitles)) {
                subtitles = *on;
                line += std::format(" sub={}", *on ? 1 : 0);
            }
            const std::array<std::string_view, 3> levels{"Easy", "Normal", "Hard"};
            const int step = ui.cycle(*this, Rect{40.0f, 140.0f, 400.0f, 36.0f}, "Difficulty",
                                      levels[static_cast<std::size_t>(difficulty)], true);
            if (step != 0) {
                difficulty = ((difficulty + step) % 3 + 3) % 3;
                line += std::format(" diff={}", difficulty);
            }
            const std::string percent = std::format("{}%", static_cast<int>(std::round(volume * 100.0f)));
            if (const auto v = ui.slider(*this, Rect{40.0f, 180.0f, 400.0f, 36.0f}, "Volume", volume, percent)) {
                volume = *v;
                line += std::format(" vol={}", static_cast<int>(std::round(*v * 1000.0f)));
            }
            if (const auto i = ui.list(*this, Rect{40.0f, 220.0f, 400.0f, 72.0f}, items, picked, first)) {
                picked = *i;
                line += std::format(" pick={}", *i);
            }
            if (ui.text_field(*this, Rect{40.0f, 300.0f, 400.0f, 36.0f}, "Name", name, 8)) {
                line += std::format(" name={}", name);
            }
            if (ui.rebind(*this, Rect{40.0f, 340.0f, 400.0f, 36.0f}, "Jump", "Space", waiting)) {
                waiting = true;
                line += " rebind";
            }
            if (ui.button(*this, Rect{40.0f, 380.0f, 400.0f, 36.0f}, "Locked", false)) {
                line += " locked";
            }
            line += std::format(" focus={} first={}", ui.focus, first);
            if (ui.clicked) {
                line += " c";
            }
            if (ui.hovered) {
                line += " h";
            }
            out += line;
            out += ";";
        }
        log = out;
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(play))
};
ACKEE_REGISTER(CppMenus);

// A text field's editing (Phase 70d) through a scripted session, like `Typist` in the Rust
// probe: the logs and the draws must match.
class CppTypist : public ackee::Component {
    ACKEE_COMPONENT(CppTypist)
public:
    ACKEE_PROPERTY(ackee::String, log);

    void play() {
        using ackee::Composition;
        using ackee::Rect;
        using ackee::Vec2;
        using ackee::WidgetInput;
        ackee::Widgets ui;
        std::string text;
        const std::optional<Vec2> field = Vec2{300.0f, 38.0f};
        std::vector<WidgetInput> script(18);
        for (auto& input : script) {
            input.mouse = field;
        }
        script[0].click = script[0].held = true;
        script[0].typed = "hello world";
        script[1].left = script[1].word = script[1].select = true;
        script[2].copy = true;
        script[3].typed = "there";
        script[4].home = true;
        script[5].paste = true;
        script[6].undo = true;
        script[7].undo = true;
        script[8].redo = true;
        script[9].select_all = script[9].cut = true;
        script[10].paste = true;
        script[11].composing = Composition{"\xE3\x81\xAB\xE3\x81\xBB", 6};
        script[12].composing = Composition{"\xE6\x97\xA5\xE6\x9C\xAC", 3};
        script[13].typed = "\xE6\x97\xA5\xE6\x9C\xAC";
        script[14].left = true;
        script[15].delete_ = true;
        script[16].erase = true;
        script[17].right = script[17].select = true;
        std::string out;
        for (std::size_t number = 0; number < script.size(); ++number) {
            ui.begin_with(script[number], false);
            const bool changed = ui.text_field(*this, Rect{40.0f, 20.0f, 400.0f, 36.0f}, "Name", text, 24);
            const int ime = ui.ime_area ? static_cast<int>(std::round(ui.ime_area->x * 100.0f)) : -1;
            out += std::format("{}:{}|{}|{}|{}|{}|{}|{};", number, text, ui.edit.caret, ui.edit.anchor, ui.clipboard,
                               ui.copied ? 1 : 0, changed ? 1 : 0, ime);
        }
        log = out;
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(play))
};
ACKEE_REGISTER(CppTypist);

// Every ABI 1.40 call from gameplay code, like `Placard` in the Rust probe.
class CppPlacard : public ackee::Component {
    ACKEE_COMPONENT(CppPlacard)
public:
    ACKEE_PROPERTY(ackee::String, coins);
    ACKEE_PROPERTY(ackee::String, greeting);
    ACKEE_PROPERTY(ackee::String, missing);
    ACKEE_PROPERTY(ackee::String, locale);
    ACKEE_PROPERTY(bool, captioned) = false;
    ACKEE_PROPERTY(bool, on_canvas) = false;
    ACKEE_PROPERTY(bool, on_nothing) = false;
    ACKEE_PROPERTY(bool, hit) = false;

    void play() {
        const ackee::Entity me = entity();
        const ackee::Rect r{10.0f, 10.0f, 100.0f, 40.0f};
        const ackee::Color white = ackee::Color::white();
        const ackee::Color black = ackee::Color::black();
        ui_rounded_rect(r, 8.0f, white);
        ui_border(r, 2.0f, 8.0f, black);
        ui_linear_gradient(r, 0.0f, white, black);
        ui_radial_gradient(r, white, black);
        ui_nine_slice(r, "ui/panel.png", ackee::Rect{0.25f, 0.25f, 0.25f, 0.25f}, ackee::Rect{8.0f, 8.0f, 8.0f, 8.0f},
                      white);
        ui_quad({60.0f, 30.0f}, {20.0f, 20.0f}, 0.5f, white);
        ui_rich_text({10.0f, 60.0f}, 20.0f, "[b]Go[/b] [color=#ff0000]now[/color]", white, ackee::Align::Left);
        coins = text_count("hud.coins", 1);
        greeting = text("hud.greet", {{"name", "Ada"}});
        missing = text("no.such.key");
        locale = ackee::Component::locale();
        captioned = show_caption("ada", "line.hello", 2.0f);
        on_canvas = ui_on_world(me, [&] { ui_rounded_rect(r, 4.0f, white); });
        const auto floor = find_entity("floor");
        on_nothing = floor && ui_world_target(*floor);
        hit = ui_world_hit(me).has_value();
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(play))
};
ACKEE_REGISTER(CppPlacard);

// Every ABI 1.39 call from gameplay code, like `Plateau` in the Rust probe.
class CppPlateau : public ackee::Component {
    ACKEE_COMPONENT(CppPlateau)
public:
    ACKEE_PROPERTY(bool, found) = false;
    ACKEE_PROPERTY(float, speed) = 0.0f;
    ACKEE_PROPERTY(bool, pushed) = false;
    ACKEE_PROPERTY(float, hit_distance) = 0.0f;
    ACKEE_PROPERTY(bool, hit_other) = false;
    ACKEE_PROPERTY(bool, moved) = false;
    ACKEE_PROPERTY(std::int32_t, tile) = 0;
    ACKEE_PROPERTY(bool, empty) = false;
    ACKEE_PROPERTY(bool, tile_set) = false;
    ACKEE_PROPERTY(std::int32_t, terrain) = 0;
    ACKEE_PROPERTY(bool, played) = false;
    ACKEE_PROPERTY(bool, lit) = false;

    void play() {
        const ackee::Entity me = entity();
        found = body2d_velocity(me).has_value();
        set_body2d_velocity(me, {3.0f, 0.0f}, 0.0f);
        const auto velocity = body2d_velocity(me);
        speed = velocity ? velocity->linear.x : 0.0f;
        pushed = body2d_impulse(me, {0.0f, 1.0f});
        const auto hit = raycast_2d({5.0f, 10.0f}, {0.0f, -1.0f}, 50.0f, me);
        hit_distance = hit ? hit->distance : -1.0f;
        hit_other = hit && hit->entity != me;
        moved = move_character_2d(me, {1.0f, 0.0f}).moved;
        const auto at = ackee::Component::tile(me, "ground", 0, 0);
        tile = at ? static_cast<std::int32_t>(*at) : -1;
        empty = !ackee::Component::tile(me, "ground", 9, 9).has_value();
        tile_set = set_tile(me, "ground", 1, 0, 2u);
        paint_terrain(me, "ground", "water", 5, 5);
        const auto painted = ackee::Component::tile(me, "ground", 5, 5);
        terrain = painted ? static_cast<std::int32_t>(*painted) : -1;
        played = play_skeleton_2d(me, "walk");
        lit = set_light_2d(me, {1.0f, 0.5f, 0.0f}, 2.0f, 7.0f);
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(play))
};
ACKEE_REGISTER(CppPlateau);

// Every ABI 1.38 call from gameplay code, like `Wayfarer` in the Rust probe.
class CppWayfarer : public ackee::Component {
    ACKEE_COMPONENT(CppWayfarer)
public:
    ACKEE_PROPERTY(bool, floating) = false;
    ACKEE_PROPERTY(double, origin_x) = 0.0;
    ACKEE_PROPERTY(std::int32_t, epoch) = 0;
    ACKEE_PROPERTY(double, absolute_x) = 0.0;
    ACKEE_PROPERTY(bool, asked) = false;

    void travel() {
        const ackee::WorldOrigin origin = world_origin();
        floating = origin.floating;
        origin_x = origin.x;
        epoch = static_cast<std::int32_t>(origin.epoch);
        absolute_x = origin.x + 10.0;
        asked = rebase_world_origin(8192.0, 0.0, 0.0);
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(travel))
};
ACKEE_REGISTER(CppWayfarer);

// Every ABI 1.37 call from gameplay code, like `Ruler` in the Rust probe.
class CppRuler : public ackee::Component {
    ACKEE_COMPONENT(CppRuler)
public:
    ACKEE_PROPERTY(bool, has_status) = false;
    ACKEE_PROPERTY(float, speed) = 0.0f;
    ACKEE_PROPERTY(float, health_hit) = 0.0f;
    ACKEE_PROPERTY(float, health_rolled) = 0.0f;
    ACKEE_PROPERTY(std::int32_t, effect_id) = 0;
    ACKEE_PROPERTY(float, damage) = 0.0f;
    ACKEE_PROPERTY(std::int32_t, label_length) = 0;
    ACKEE_PROPERTY(std::int32_t, rows) = 0;
    ACKEE_PROPERTY(std::int32_t, slots) = 0;
    ACKEE_PROPERTY(float, slot_yaw) = 0.0f;
    ACKEE_PROPERTY(bool, claimed) = false;
    ACKEE_PROPERTY(bool, pushed) = false;
    ACKEE_PROPERTY(float, steer) = 0.0f;
    ACKEE_PROPERTY(bool, rebound) = false;

    void rule() {
        const ackee::Entity me = entity();
        add_tag(me, "Status.Burning");
        has_status = has_tag(me, "Status") && !has_tag(me, "Weapon");
        set_attribute_base(me, "health", 90.0f);
        const auto haste = apply_effect(me, "effects/haste.effect.ron");
        effect_id = haste ? static_cast<std::int32_t>(*haste) : -1;
        speed = attribute(me, "speed").value_or(-1.0f);
        const auto hit = apply_effect(me, "effects/hit.effect.ron", true);
        health_hit = attribute(me, "health").value_or(-1.0f);
        if (hit) {
            settle_effect(me, *hit, false);
        }
        health_rolled = attribute(me, "health").value_or(-1.0f);
        const std::string_view table = "tables/weapons.table.ron";
        const auto cell = table_cell(table, "rifle", "damage");
        damage = cell ? static_cast<float>(cell->number) : -1.0f;
        const auto label = table_cell(table, "rifle", "label");
        label_length = label && label->kind == ackee::CellKind::Text ? static_cast<std::int32_t>(label->text.size()) : -1;
        rows = static_cast<std::int32_t>(table_rows(table).size());
        const auto found = find_smart_slots("Furniture, !Status.Broken", ackee::Vec3{}, 10.0f);
        slots = static_cast<std::int32_t>(found.size());
        if (!found.empty()) {
            slot_yaw = found.front().yaw;
            claimed = claim_slot(found.front().object, found.front().slot, me);
        }
        pushed = push_input_context("Vehicle");
        steer = input_vector("Steer").x;
        rebound = rebind_action("", "Jump");
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(rule))
};
ACKEE_REGISTER(CppRuler);

// Every ABI 1.36 call from gameplay code, like `Forecaster` in the Rust probe.
class CppForecaster : public ackee::Component {
    ACKEE_COMPONENT(CppForecaster)
public:
    ACKEE_PROPERTY(float, inside_temperature) = 0.0f;
    ACKEE_PROPERTY(std::int32_t, inside_kind) = 0;
    ACKEE_PROPERTY(float, visibility) = 0.0f;
    ACKEE_PROPERTY(float, outside_temperature) = 0.0f;
    ACKEE_PROPERTY(std::int32_t, storm_id) = 0;
    ACKEE_PROPERTY(std::int32_t, storms) = 0;
    ACKEE_PROPERTY(float, storm_x) = 0.0f;
    ACKEE_PROPERTY(bool, forecast_stopped) = false;
    ACKEE_PROPERTY(bool, forecast_missing) = false;
    ACKEE_PROPERTY(std::int32_t, season) = 0;

    void forecast() {
        if (const auto inside = weather_at(ackee::Vec3{0.0f, 10.0f, 0.0f})) {
            inside_temperature = inside->temperature;
            inside_kind = static_cast<std::int32_t>(inside->kind);
            visibility = inside->visibility;
        }
        const auto outside = weather_at(ackee::Vec3{500.0f, 10.0f, 0.0f});
        outside_temperature = outside ? outside->temperature : -100.0f;
        ackee::StormCell cell;
        cell.radius = 300.0f;
        const auto id = spawn_storm(ackee::Vec3{-200.0f, 0.0f, 0.0f}, cell);
        storm_id = id ? static_cast<std::int32_t>(*id) : -1;
        // The properties `storms` and `season` hide the calls of those names.
        const auto all = ackee::Component::storms();
        storms = static_cast<std::int32_t>(all.size());
        storm_x = all.empty() ? 0.0f : all.front().position.x;
        forecast_stopped = set_forecast("");
        forecast_missing = !set_forecast("weather/none.forecast.ron");
        const auto now = ackee::Component::season();
        season = now ? static_cast<std::int32_t>(now->season) : -1;
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(forecast))
};
ACKEE_REGISTER(CppForecaster);

// Every ABI 1.35 call from gameplay code, like `Diver` in the Rust probe.
class CppDiver : public ackee::Component {
    ACKEE_COMPONENT(CppDiver)
public:
    ACKEE_PROPERTY(float, height) = 0.0f;
    ACKEE_PROPERTY(float, depth) = 0.0f;
    ACKEE_PROPERTY(float, flow_x) = 0.0f;
    ACKEE_PROPERTY(bool, dry_found) = false;
    ACKEE_PROPERTY(bool, buoyed) = false;
    ACKEE_PROPERTY(bool, wet) = false;

    void dive() {
        const ackee::Vec3 at{10.0f, 0.0f, 0.0f};
        height = water_height_at(at).value_or(-1.0f);
        depth = water_depth_at(at).value_or(-1.0f);
        const auto flow = water_flow_at(at);
        flow_x = flow ? flow->x : -1.0f;
        dry_found = water_height_at(ackee::Vec3{500.0f, 0.0f, 500.0f}).has_value();
        buoyed = set_buoyancy(entity(), 1025.0f, 0.8f, 0.3f);
        wet = in_water(entity());
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(dive))
};
ACKEE_REGISTER(CppDiver);

// Every ABI 1.34 call from gameplay code, like `Forager` in the Rust probe.
class CppForager : public ackee::Component {
    ACKEE_COMPONENT(CppForager)
public:
    ACKEE_PROPERTY(std::int32_t, biome) = 0;
    ACKEE_PROPERTY(std::int32_t, biome_name_length) = 0;
    ACKEE_PROPERTY(std::int32_t, ferns) = 0;
    ACKEE_PROPERTY(float, nearest_x) = 0.0f;
    ACKEE_PROPERTY(float, nearest_z) = 0.0f;

    void forage() {
        const ackee::Vec3 here{4.0f, 0.0f, -6.0f};
        if (const auto found = terrain_biome_at(here)) {
            biome = static_cast<std::int32_t>(found->index);
            biome_name_length = static_cast<std::int32_t>(found->name.size());
        } else {
            biome = -1;
        }
        const auto points = terrain_scatter_near("ferns", here, 12.0f);
        ferns = static_cast<std::int32_t>(points.size());
        if (!points.empty()) {
            nearest_x = points.front().position.x;
            nearest_z = points.front().position.z;
        }
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(forage))
};
ACKEE_REGISTER(CppForager);

// Tests (ABI 1.30), like `FailsOnFrame` and `PassesQuietly` in the Rust probe.
class CppFailsOnFrame : public ackee::Component {
    ACKEE_COMPONENT(CppFailsOnFrame)
public:
    int ticks = 0;
    void on_tick(float) override {
        if (++ticks == 5) {
            check(false, "the door is shut");
        }
    }
};
ACKEE_REGISTER(CppFailsOnFrame);
ACKEE_TEST(CppFailsOnFrame, "level.ron", 30);

class CppPassesQuietly : public ackee::Component {
    ACKEE_COMPONENT(CppPassesQuietly)
};
ACKEE_REGISTER(CppPassesQuietly);
ACKEE_TEST(CppPassesQuietly, "level.ron", 10);

// Every ABI 1.27 call from gameplay code, like `Heard` in the Rust probe.
class CppHeard : public ackee::Component {
    ACKEE_COMPONENT(CppHeard)
public:
    ACKEE_PROPERTY(std::int32_t, bus) = 0;
    ACKEE_PROPERTY(bool, filter_ok) = false;
    ACKEE_PROPERTY(bool, snapshot_ok) = false;
    ACKEE_PROPERTY(bool, missing_ok) = false;
    ACKEE_PROPERTY(std::int32_t, voice) = 0;
    ACKEE_PROPERTY(std::int32_t, placed) = 0;
    ACKEE_PROPERTY(bool, voice_filter_ok) = false;
    ACKEE_PROPERTY(bool, music_ok) = false;
    ACKEE_PROPERTY(bool, stinger_ok) = false;

    void mix() {
        const auto dialogue = find_bus("dialogue");
        bus = dialogue ? static_cast<std::int32_t>(*dialogue) : -1;
        filter_ok = dialogue && set_bus_filter(*dialogue, 800.0f, 100.0f, 0.5f);
        snapshot_ok = blend_snapshot("underwater", 1.0f, 1.0f);
        missing_ok = blend_snapshot("pause", 1.0f, 0.0f);
        const ackee::Sound sound = play_container("sounds/steps.sound.ron", 0.9f);
        voice = static_cast<std::int32_t>(sound.handle);
        placed = static_cast<std::int32_t>(
            play_container_at("sounds/shot.sound.ron", ackee::Vec3{1.0f, 2.0f, 3.0f}, 1.0f).handle);
        voice_filter_ok = set_sound_filter(sound, 900.0f, 0.0f, 0.25f);
        music_ok = play_music("music/explore.music.ron", ackee::Quantize::Bar, 1.5f);
        stinger_ok = music_stinger("music/hit.wav", ackee::Quantize::Beat, 0.8f);
        set_music_intensity(0.6f, 2.0f);
        stop_music(ackee::Quantize::Now, 0.5f);
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(mix))
};
ACKEE_REGISTER(CppHeard);

// Every ABI 1.20 window mode and monitor call, like `Screener` in the Rust probe.
class CppScreener : public ackee::Component {
    ACKEE_COMPONENT(CppScreener)
public:
    ACKEE_PROPERTY(bool, has_window) = false;
    ACKEE_PROPERTY(std::int32_t, mode) = 0;
    ACKEE_PROPERTY(std::int32_t, monitor) = 0;
    ACKEE_PROPERTY(std::int32_t, width) = 0;
    ACKEE_PROPERTY(std::int32_t, height) = 0;
    ACKEE_PROPERTY(std::int32_t, refresh) = 0;
    ACKEE_PROPERTY(std::int32_t, monitors) = 0;
    ACKEE_PROPERTY(std::int32_t, modes) = 0;
    ACKEE_PROPERTY(bool, name_ok) = false;
    ACKEE_PROPERTY(bool, primary) = false;
    ACKEE_PROPERTY(std::int32_t, fastest) = 0;
    ACKEE_PROPERTY(bool, set_ok) = false;

    void read(std::string_view name) {
        const std::optional<ackee::WindowState> state = window_mode();
        has_window = state.has_value();
        if (state) {
            mode = static_cast<std::int32_t>(state->mode);
            monitor = state->monitor ? static_cast<std::int32_t>(*state->monitor) : -1;
            width = static_cast<std::int32_t>(state->width);
            height = static_cast<std::int32_t>(state->height);
            refresh = static_cast<std::int32_t>(state->refresh_millihertz);
        }
        const std::vector<ackee::Monitor> found = monitors_list();
        monitors = static_cast<std::int32_t>(found.size());
        name_ok = !found.empty() && found[0].name == name;
        primary = !found.empty() && found[0].primary && found[0].has_window;
        const std::vector<ackee::DisplayMode> listed = display_modes(0);
        modes = static_cast<std::int32_t>(listed.size());
        std::int32_t best = 0;
        for (const ackee::DisplayMode& m : listed) {
            best = std::max(best, static_cast<std::int32_t>(m.refresh_millihertz));
        }
        fastest = best;
    }

    void ask(std::int32_t which, std::int32_t on, std::int32_t w, std::int32_t h) {
        const std::optional<std::uint32_t> where =
            on >= 0 ? std::optional<std::uint32_t>(static_cast<std::uint32_t>(on)) : std::nullopt;
        set_ok = which >= 0 && which <= 3 &&
                 set_window_mode(static_cast<ackee::WindowMode>(which), where, static_cast<std::uint32_t>(w),
                                 static_cast<std::uint32_t>(h));
    }

    void fullscreen(std::int32_t on, std::int32_t w, std::int32_t h, std::int32_t hz) {
        const std::optional<std::uint32_t> where =
            on >= 0 ? std::optional<std::uint32_t>(static_cast<std::uint32_t>(on)) : std::nullopt;
        set_ok = set_fullscreen_mode(where, ackee::DisplayMode{static_cast<std::uint32_t>(w),
                                                               static_cast<std::uint32_t>(h),
                                                               static_cast<std::uint32_t>(hz)});
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(read, ackee::params("name")),
                    ACKEE_FUNCTION(ask, ackee::params("mode", "monitor", "width", "height")),
                    ACKEE_FUNCTION(fullscreen, ackee::params("monitor", "width", "height", "refresh")))

private:
    // `monitors` is the property's name here, as it is the Rust probe's.
    [[nodiscard]] std::vector<ackee::Monitor> monitors_list() const { return ackee::Component::monitors(); }
};
ACKEE_REGISTER(CppScreener);

// Every ABI 1.21 consent call, like `Steward` in the Rust probe.
class CppSteward : public ackee::Component {
    ACKEE_COMPONENT(CppSteward)
public:
    ACKEE_PROPERTY(bool, has) = false;
    ACKEE_PROPERTY(std::int32_t, crash) = 0;
    ACKEE_PROPERTY(std::int32_t, telemetry) = 0;
    ACKEE_PROPERTY(std::int32_t, pending) = 0;
    ACKEE_PROPERTY(bool, set_ok) = false;

    void read() {
        has = has_consent();
        crash = code(consent(ackee::Sharing::CrashReports));
        telemetry = code(consent(ackee::Sharing::Telemetry));
        pending = static_cast<std::int32_t>(crash_reports_pending());
    }

    void answer(bool for_telemetry, bool granted) {
        set_ok = set_consent(for_telemetry ? ackee::Sharing::Telemetry : ackee::Sharing::CrashReports, granted);
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(read),
                    ACKEE_FUNCTION(answer, ackee::params("telemetry", "granted")))

private:
    [[nodiscard]] static std::int32_t code(ackee::Consent consent) {
        switch (consent) {
        case ackee::Consent::Granted:
            return 1;
        case ackee::Consent::Refused:
            return 0;
        default:
            return -1;
        }
    }
};
ACKEE_REGISTER(CppSteward);

// Every ABI 1.22 call from gameplay code, and the SDK's easing, like `Concierge` in the Rust
// probe: the same sounds, the same text and debug lines, the same answers.
class CppConcierge : public ackee::Component {
    ACKEE_COMPONENT(CppConcierge)
public:
    ACKEE_PROPERTY(bool, has) = false;
    ACKEE_PROPERTY(std::uint32_t, shot) = 0;
    ACKEE_PROPERTY(std::uint32_t, hum) = 0;
    ACKEE_PROPERTY(bool, attached) = false;
    ACKEE_PROPERTY(std::uint32_t, font) = 0;
    ACKEE_PROPERTY(float, measured_width) = 0.0f;
    ACKEE_PROPERTY(float, measured_height) = 0.0f;
    ACKEE_PROPERTY(ackee::String, typed);
    ACKEE_PROPERTY(ackee::String, label);
    ACKEE_PROPERTY(std::uint32_t, ease_fingerprint) = 0;
    ACKEE_PROPERTY(float, eased) = 0.0f;

    static constexpr std::string_view words = "你好 world, the quick brown fox";

    void sounds() {
        has = has_spatial_sound() && has_fonts() && has_text_input() && has_debug_lines();
        shot = play_sound_at("sounds/shot.wav", {4.0f, 0.0f, -2.0f}, 0.8f, ackee::Spatial{}).handle;
        ackee::Spatial bed;
        bed.min_distance = 2.0f;
        bed.max_distance = 12.0f;
        bed.rolloff = ackee::Rolloff::Linear;
        bed.bus = ackee::Bus::Ambience;
        bed.looping = true;
        const ackee::Sound sound = play_sound_at("sounds/hum.ogg", {0.0f, 0.0f, 0.0f}, 0.5f, bed);
        hum = sound.handle;
        attached = attach_sound(sound, entity());
    }

    void text() {
        const ackee::Font loaded = ui_font("NotoSansSC-subset.otf");
        font = loaded.id;
        const ackee::Vec2 size = ui_measure_text(loaded, 20.0f, words, 120.0f);
        measured_width = size.x;
        measured_height = size.y;
        ui_set_clip(ackee::Rect{10.0f, 10.0f, 200.0f, 100.0f});
        ui_text_box(loaded, {12.0f, 12.0f}, 20.0f, 120.0f, words, ackee::Color::white(), ackee::Align::Left);
        ui_set_clip(std::nullopt);
    }

    void typing() {
        typed = input_text();
        label = key_label(ackee::Key::W);
        set_text_capture(true);
    }

    void draw() {
        const ackee::Color red = ackee::Color::rgb(1.0f, 0.0f, 0.0f);
        debug_line({0.0f, 0.0f, 0.0f}, {1.0f, 2.0f, 3.0f}, red, true);
        const ackee::Quat turn{0.0f, 0.38268343f, 0.0f, 0.9238795f};
        debug_box({1.0f, 0.5f, -1.0f}, {0.5f, 0.25f, 1.5f}, turn, red, false);
        debug_sphere({0.0f, 1.0f, 0.0f}, 0.75f, ackee::Color::white(), false);
        debug_capsule({0.3f, 0.0f, 0.1f}, {0.7f, 1.8f, -0.2f}, 0.4f, ackee::Color::white(), true);
        debug_arrow({-1.0f, 0.2f, 0.0f}, {2.0f, 1.1f, 0.7f}, ackee::Color::rgba(0.2f, 0.9f, 0.2f, 0.5f), false);
    }

    void easing() {
        ease_fingerprint = ackee::ease::fingerprint();
        eased = ackee::ease::lerp(2.0f, 7.0f, ackee::ease::bounce_out(0.3f));
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(sounds), ACKEE_FUNCTION(text), ACKEE_FUNCTION(typing), ACKEE_FUNCTION(draw),
                    ACKEE_FUNCTION(easing))
};
ACKEE_REGISTER(CppConcierge);

// Every ABI 1.23 call from gameplay code, like `Timekeeper` in the Rust probe: the same clock
// and the same preloads left behind, the same answers.
class CppTimekeeper : public ackee::Component {
    ACKEE_COMPONENT(CppTimekeeper)
public:
    ACKEE_PROPERTY(bool, has) = false;
    ACKEE_PROPERTY(bool, paused_ok) = false;
    ACKEE_PROPERTY(bool, was_paused) = false;
    ACKEE_PROPERTY(bool, unpaused_ok) = false;
    ACKEE_PROPERTY(bool, half_ok) = false;
    ACKEE_PROPERTY(bool, negative_ok) = false;
    ACKEE_PROPERTY(float, scale) = 0.0f;
    ACKEE_PROPERTY(float, real_dt) = 0.0f;
    ACKEE_PROPERTY(std::uint32_t, taken) = 0;
    ACKEE_PROPERTY(std::uint32_t, states) = 0;
    ACKEE_PROPERTY(float, progress) = 0.0f;
    ACKEE_PROPERTY(bool, refused) = false;

    static constexpr std::array<std::string_view, 3> asked{"prefabs/boss.ron", "models/boss.glb", ""};
    static constexpr std::array<std::string_view, 4> listed{"done.ron", "broken.ron", "prefabs/boss.ron",
                                                            "nobody.ron"};

    void clock() {
        has = has_time_control() && has_preload();
        paused_ok = set_paused(true);
        was_paused = paused();
        unpaused_ok = set_paused(false);
        half_ok = set_time_scale(0.5f);
        negative_ok = set_time_scale(-1.0f);
        scale = time_scale();
        real_dt = ackee::Component::real_dt();
        set_paused(true);
    }

    void loading() {
        taken = preload(asked);
        std::uint32_t packed = 0;
        for (std::size_t i = 0; i < listed.size(); ++i) {
            packed += static_cast<std::uint32_t>(asset_state(listed[i])) << (4 * i);
        }
        states = packed;
        progress = preload_progress(listed);
    }

    void networked() { refused = !set_paused(false) && !set_time_scale(1.0f); }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(clock), ACKEE_FUNCTION(loading), ACKEE_FUNCTION(networked))
};
ACKEE_REGISTER(CppTimekeeper);

// Every ABI 1.24 call from gameplay code, like `Strider` in the Rust probe: the same feet left
// behind, the same answers.
class CppStrider : public ackee::Component {
    ACKEE_COMPONENT(CppStrider)
public:
    ACKEE_PROPERTY(bool, has) = false;
    ACKEE_PROPERTY(bool, all_on) = false;
    ACKEE_PROPERTY(bool, stride_on) = false;
    ACKEE_PROPERTY(bool, lock_off) = false;
    ACKEE_PROPERTY(bool, refused) = false;
    ACKEE_PROPERTY(std::uint32_t, left_features) = 0;
    ACKEE_PROPERTY(std::uint32_t, right_features) = 0;
    ACKEE_PROPERTY(bool, missing) = false;
    ACKEE_PROPERTY(bool, locked) = false;
    ACKEE_PROPERTY(float, pinned_x) = 0.0f;
    ACKEE_PROPERTY(float, pinned_y) = 0.0f;
    ACKEE_PROPERTY(float, pinned_z) = 0.0f;
    ACKEE_PROPERTY(float, roll) = 0.0f;
    ACKEE_PROPERTY(float, ratio) = 0.0f;

    void toggle() {
        using ackee::FootFeatures;
        const ackee::Entity me = entity();
        has = has_foot_features();
        all_on = set_foot_features(me, {}, FootFeatures::lock() | FootFeatures::toe_roll(), true);
        stride_on = set_foot_features(me, "left_leg", FootFeatures::stride_warp(), true);
        lock_off = set_foot_features(me, "right_leg", FootFeatures::lock(), false);
        refused = !set_foot_features(me, "tail", FootFeatures::lock(), true) &&
                  !set_foot_features(me, {}, FootFeatures{8}, true);
        const auto left = foot_state(me, "left_leg");
        const auto right = foot_state(me, "right_leg");
        left_features = left ? left->features.bits : 99u;
        right_features = right ? right->features.bits : 99u;
        missing = !foot_state(me, "tail").has_value();
    }

    void observe() {
        if (const auto state = foot_state(entity(), "left_leg")) {
            locked = state->locked;
            pinned_x = state->pinned_at.x;
            pinned_y = state->pinned_at.y;
            pinned_z = state->pinned_at.z;
            roll = state->toe_roll;
            ratio = state->stride_ratio;
        }
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(toggle), ACKEE_FUNCTION(observe))
};
ACKEE_REGISTER(CppStrider);

// Every ABI 1.25 call from gameplay code, like `Listener` in the Rust probe: a handler bound to
// another entity's event, and components found, added and removed by type. Each call of the
// handler takes the next number of the world's `seq` global.
class CppListener : public ackee::Component {
    ACKEE_COMPONENT(CppListener)
public:
    ACKEE_PROPERTY(std::int32_t, heard) = 0;
    ACKEE_PROPERTY(std::int32_t, calls) = 0;
    ACKEE_PROPERTY(double, seq) = 0.0;
    ACKEE_PROPERTY(bool, bound) = false;
    ACKEE_PROPERTY(bool, has_inventory) = false;
    ACKEE_PROPERTY(std::int32_t, with_inventory) = 0;

    void on_rang(std::int32_t count) {
        heard += count;
        calls += 1;
        seq = global("seq");
        set_global("seq", seq + 1.0);
    }

    void listen(ackee::Entity source, std::string_view event, bool bind) {
        bound = bind ? bind_event(source, event, entity(), "CppListener", "on_rang")
                     : unbind_event(source, event, entity(), "CppListener", "on_rang");
    }

    void survey(ackee::Entity other) {
        has_inventory = has_component(other, "CppInventory");
        with_inventory = static_cast<std::int32_t>(entities_with("CppInventory").size());
    }

    bool equip(ackee::Entity other, bool add) {
        return add ? add_component(other, "CppInventory") : remove_component(other, "CppInventory");
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(on_rang, ackee::params("count")),
                    ACKEE_FUNCTION(listen, ackee::params("source", "event", "bind")),
                    ACKEE_FUNCTION(survey, ackee::params("other")), ACKEE_FUNCTION(equip, ackee::params("other", "add")))
};
ACKEE_REGISTER(CppListener);

// A type whose ticks run on several threads at once (ABI 1.9), like `Parallel` in the Rust
// probe. Must give the same report as it does, and the same on any thread count.
class CppParallel : public ackee::Component {
    ACKEE_COMPONENT(CppParallel)

    ACKEE_PROPERTY(std::int32_t, ticks) = 0;
    ACKEE_PROPERTY(std::int32_t, fixed_ticks) = 0;
    ACKEE_PROPERTY(float, own_y) = 0.0f;
    ACKEE_PROPERTY(bool, refused) = false;

    void on_tick(float) override {
        ticks += 1;
        own_y = get_transform().translation.y;
        // Spawning changes the world's shape, which a parallel tick may not do: the call
        // returns a default and the host logs it once for the type.
        const auto spawned = spawn();
        if (!is_alive(spawned)) {
            refused = true;
        }
    }

    void on_fixed_tick(float) override { fixed_ticks += 1; }
};
ACKEE_REGISTER(CppParallel, ackee::parallel);

// Every ABI 1.14 character call from gameplay code, like `Actor` in the Rust probe. Must give
// the same report as it does on the same character, in the same order.
class CppActor : public ackee::Component {
    ACKEE_COMPONENT(CppActor)
public:
    ACKEE_PROPERTY(float, speed) = 0.0f;
    ACKEE_PROPERTY(bool, moving) = false;
    ACKEE_PROPERTY(ackee::String, weapon);
    ACKEE_PROPERTY(ackee::String, state);
    ACKEE_PROPERTY(bool, graph_swapped) = false;
    ACKEE_PROPERTY(bool, reached) = false;
    ACKEE_PROPERTY(bool, looked) = false;
    ACKEE_PROPERTY(bool, feet) = false;
    ACKEE_PROPERTY(float, socket_x) = 0.0f;
    ACKEE_PROPERTY(float, socket_y) = 0.0f;
    ACKEE_PROPERTY(float, socket_z) = 0.0f;
    ACKEE_PROPERTY(float, socket_w) = 0.0f;
    ACKEE_PROPERTY(float, morph) = 0.0f;
    ACKEE_PROPERTY(float, face) = 0.0f;
    ACKEE_PROPERTY(bool, variant) = false;
    ACKEE_PROPERTY(bool, missing_is_refused) = false;
    // How many `Footstep` notifies `watch` has seen, counted the way a footstep handler counts.
    ACKEE_PROPERTY(std::int32_t, footsteps) = 0;
    // The same tally from `animation_event_fired`, which must agree with it.
    ACKEE_PROPERTY(std::int32_t, footsteps_by_name) = 0;
    // Which clip the last footstep came from.
    ACKEE_PROPERTY(ackee::String, footstep_clip);
    // The wind `blow` read back, and whether one that is not finite was refused. The weather
    // belongs to the world rather than to this character, which is why it takes no entity.
    ACKEE_PROPERTY(float, wind_x) = 0.0f;
    ACKEE_PROPERTY(float, wind_y) = 0.0f;
    ACKEE_PROPERTY(float, wind_z) = 0.0f;
    ACKEE_PROPERTY(bool, wind_refused) = false;

    void perform() {
        const ackee::Entity me = entity();
        set_animation_parameter(me, "speed", 3.5f);
        set_animation_parameter(me, "is_moving", true);
        set_animation_parameter(me, "weapon", "Rifle");
        const auto read_speed = animation_parameter(me, "speed");
        speed = read_speed ? read_speed->as_float().value_or(-1.0f) : -1.0f;
        const auto read_moving = animation_parameter(me, "is_moving");
        moving = read_moving && read_moving->as_bool().value_or(false);
        const auto read_weapon = animation_parameter(me, "weapon");
        weapon = std::string(read_weapon ? read_weapon->as_text().value_or("") : "");
        state = animation_state(me, "Locomotion").value_or(std::string());
        graph_swapped = play_animation_graph(me, "hero.animgraph.ron");

        reached = ik_target(me, "left_arm", {0.4f, 1.2f, -0.3f}, std::nullopt, 1.0f);
        looked = look_at(me, "head", {0.0f, 1.6f, -5.0f}, 1.0f);
        feet = set_foot_placement(me, true);

        const auto grip = socket_transform(me, "Grip");
        socket_x = grip ? grip->position.x : 0.0f;
        socket_y = grip ? grip->position.y : 0.0f;
        socket_z = grip ? grip->position.z : 0.0f;
        socket_w = grip ? grip->rotation.w : 1.0f;

        set_morph_weight(me, "jawOpen", 0.25f);
        face = set_face_weight(me, "eyeBlinkLeft", 0.8f) ? 1.0f : 0.0f;
        variant = set_character_variant(me, "Formal");

        // Names nothing has: every one of them is refused rather than quietly accepted.
        missing_is_refused = !set_animation_parameter(me, "nope", 1.0f) &&
                             !animation_parameter(me, "nope") && !animation_state(me, "NoSuchMachine") &&
                             !ik_target(me, "tail", {}, std::nullopt, 1.0f) && !clear_ik_target(me, "tail") &&
                             !socket_transform(me, "NoSuchSocket") &&
                             !set_face_weight(me, "notAnArkitShape", 0.5f) &&
                             !set_character_variant(me, "NoSuchVariant");
    }

    // Reads back what only shows after a step: a blendshape held on the face's manual layer is
    // written into the entity's weights when the faces are advanced, not when it is set.
    void observe() {
        const ackee::Entity me = entity();
        morph = morph_weight(me, "jawOpen");
        state = animation_state(me, "Locomotion").value_or(std::string());
    }

    // Polls this entity's clip events the way a footstep handler does, once for each step the
    // test takes. The two tallies are kept apart so that a test can see the list and the by-name
    // question agree on how many footsteps there were.
    void watch() {
        const ackee::Entity me = entity();
        for (const ackee::AnimationEvent& event : animation_events(me)) {
            if (event.name == "Footstep") {
                footsteps = footsteps + 1;
                footstep_clip = event.clip;
            }
        }
        if (animation_event_fired(me, "Footstep")) {
            footsteps_by_name = footsteps_by_name + 1;
        }
    }

    void release() {
        const ackee::Entity me = entity();
        clear_ik_target(me, "left_arm");
        clear_look_at(me, "head");
        set_foot_placement(me, false);
        set_morph_weight(me, "jawOpen", -1.0f);
        stop_face(me);
    }

    bool hold(ackee::Entity other) { return ik_target_socket(entity(), "right_arm", other, "Grip", 1.0f); }

    bool speak(std::string_view path) { return play_face_performance(entity(), path, false); }

    // Sets the wind the world's hair and cloth feel, refuses one that is not a vector, and
    // reads back what stuck.
    void blow() {
        set_wind({-0.5f, 0.0f, 2.2f});
        wind_refused = !set_wind({std::numeric_limits<float>::infinity(), 0.0f, 0.0f});
        const ackee::Vec3 blowing = wind();
        wind_x = blowing.x;
        wind_y = blowing.y;
        wind_z = blowing.z;
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(perform), ACKEE_FUNCTION(observe), ACKEE_FUNCTION(watch),
                    ACKEE_FUNCTION(release), ACKEE_FUNCTION(hold, ackee::params("other")),
                    ACKEE_FUNCTION(speak, ackee::params("path")), ACKEE_FUNCTION(blow))
};
ACKEE_REGISTER(CppActor);

// Every ABI 1.15 weather, clock and looping-sound call from gameplay code. `Weatherman` in the
// Rust probe does exactly the same, in the same order, so the two report the same numbers about
// the same weather.
class CppWeather : public ackee::Component {
    ACKEE_COMPONENT(CppWeather)
public:
    // What `read` saw of the state in force.
    ACKEE_PROPERTY(float, cloud) = 0.0f;
    ACKEE_PROPERTY(float, wind_speed) = 0.0f;
    ACKEE_PROPERTY(float, temperature) = 0.0f;
    ACKEE_PROPERTY(float, hours) = 0.0f;
    ACKEE_PROPERTY(std::int32_t, date) = 0;
    ACKEE_PROPERTY(bool, snowing) = false;
    // The sun's direction.
    ACKEE_PROPERTY(float, sun_x) = 0.0f;
    ACKEE_PROPERTY(float, sun_y) = 0.0f;
    ACKEE_PROPERTY(float, sun_z) = 0.0f;
    // What the setters answered.
    ACKEE_PROPERTY(bool, set_ok) = false;
    ACKEE_PROPERTY(bool, preset_ok) = false;
    ACKEE_PROPERTY(bool, clock_ok) = false;
    // Whether a field that is not a number was refused, and a preset that is not there.
    ACKEE_PROPERTY(bool, refused) = false;
    // The loop `listen` started.
    ACKEE_PROPERTY(bool, loop_started) = false;
    ACKEE_PROPERTY(std::int32_t, loop_handle) = 0;
    // This step's events, as a component that flinches at thunder counts them.
    ACKEE_PROPERTY(std::int32_t, changes) = 0;
    ACKEE_PROPERTY(std::int32_t, strikes) = 0;
    ACKEE_PROPERTY(float, nearest_strike) = 0.0f;
    ACKEE_PROPERTY(std::int32_t, strike_tick) = 0;

    // Reads the state, the clock and the sun. Every machine may do this, client or not.
    void read() {
        const ackee::Weather weather = this->weather().value_or(ackee::Weather{});
        cloud = weather.cloud_cover;
        wind_speed = weather.wind_speed;
        temperature = weather.temperature;
        date = static_cast<std::int32_t>(weather.date);
        snowing = weather.precipitation == ackee::Precipitation::Snow;
        hours = time_of_day();
        const ackee::Vec3 sun = sun_direction();
        sun_x = sun.x;
        sun_y = sun.y;
        sun_z = sun.z;
    }

    // Asks for a storm: reads the state, changes the four fields a storm is, and sets it back
    // over `seconds`. The fields it says nothing about ask for what they already have.
    void brew(float seconds) {
        ackee::Weather storm = this->weather().value_or(ackee::Weather{});
        storm.cloud_cover = 1.0f;
        storm.precipitation_intensity = 0.8f;
        storm.wind_speed = 18.0f;
        storm.lightning_rate = 240.0f;
        set_ok = set_weather(storm, seconds);
        // A field that is not a number sets nothing at all, rather than half of it.
        storm.temperature = std::numeric_limits<float>::quiet_NaN();
        const bool nan_refused = !set_weather(storm, seconds);
        const bool nonesuch_refused = !set_weather_preset("nonesuch", 1.0f);
        refused = nan_refused && nonesuch_refused;
    }

    // Applies a preset by name and moves the clock.
    void settle(std::string_view preset, float hours_of_day) {
        preset_ok = set_weather_preset(preset, 0.0f);
        clock_ok = set_time_of_day(hours_of_day);
    }

    // Polls this step's weather events the way a component that flinches at thunder does.
    void watch_sky() {
        for (const ackee::WeatherEvent& event : weather_events()) {
            if (event.kind == ackee::WeatherEventKind::Lightning) {
                strikes = strikes + 1;
                nearest_strike = event.distance;
                strike_tick = static_cast<std::int32_t>(event.tick);
            } else {
                changes = changes + 1;
            }
        }
    }

    // Starts an ambience loop, turns it down and stops it with a fade.
    void listen() {
        const ackee::Sound bed = play_loop("wind.wav", 0.4f);
        loop_started = bed.is_valid();
        loop_handle = static_cast<std::int32_t>(bed.handle);
        set_loop_volume(bed, 0.9f);
        stop_loop(bed, 1.5f);
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(read), ACKEE_FUNCTION(brew, ackee::params("seconds")),
                    ACKEE_FUNCTION(settle, ackee::params("preset", "hours_of_day")),
                    ACKEE_FUNCTION(watch_sky), ACKEE_FUNCTION(listen))
};
ACKEE_REGISTER(CppWeather);

// Every ABI 1.17 gamepad call from gameplay code. `Gamer` in the Rust probe does exactly the
// same, in the same order, so the two report the same pad the same way.
class CppGamer : public ackee::Component {
    ACKEE_COMPONENT(CppGamer)
public:
    ACKEE_PROPERTY(std::int32_t, count) = 0;
    ACKEE_PROPERTY(bool, connected) = false;
    // Slot 2 by number, and slot 5, which is empty.
    ACKEE_PROPERTY(bool, slot2) = false;
    ACKEE_PROPERTY(bool, slot5) = false;
    ACKEE_PROPERTY(bool, south_down) = false;
    ACKEE_PROPERTY(bool, north_pressed) = false;
    ACKEE_PROPERTY(bool, east_released) = false;
    ACKEE_PROPERTY(bool, trigger_down) = false;
    ACKEE_PROPERTY(float, trigger) = 0.0f;
    ACKEE_PROPERTY(float, stick_x) = 0.0f;
    ACKEE_PROPERTY(float, stick_y) = 0.0f;
    ACKEE_PROPERTY(float, look_x) = 0.0f;
    // ACKEE_PAD_FAMILY_*.
    ACKEE_PROPERTY(std::int32_t, family) = 0;
    ACKEE_PROPERTY(bool, on_pad) = false;
    // The input map's names for "Jump" on each device, and how many "Move" has on the pad.
    ACKEE_PROPERTY(bool, jump_pad) = false;
    ACKEE_PROPERTY(bool, jump_keys) = false;
    ACKEE_PROPERTY(std::int32_t, move_pad) = 0;
    ACKEE_PROPERTY(bool, rumbled) = false;
    ACKEE_PROPERTY(bool, rumbled_nothing) = false;
    // The wheel this frame.
    ACKEE_PROPERTY(float, wheel_y) = 0.0f;

    // Reads the player's pad and one by its slot.
    void read() {
        count = static_cast<std::int32_t>(pad_count());
        connected = pad_connected();
        slot2 = pad_connected(ackee::Pad::slot(2));
        slot5 = pad_connected(ackee::Pad::slot(5));
        south_down = pad_down(ackee::PadButton::South);
        north_pressed = pad_pressed(ackee::PadButton::North);
        east_released = pad_released(ackee::PadButton::East, ackee::Pad::slot(2));
        trigger_down = pad_down(ackee::PadButton::RightTrigger);
        trigger = pad_axis(ackee::PadAxis::RightTrigger);
        const ackee::Vec2 stick = pad_stick(ackee::PadStick::Left);
        stick_x = stick.x;
        stick_y = stick.y;
        look_x = pad_axis(ackee::PadAxis::RightX);
        const std::optional<ackee::PadFamily> kind = pad_family();
        family = kind ? static_cast<std::int32_t>(*kind) : 0;
        on_pad = last_input_device() == ackee::InputDevice::Gamepad;
        jump_pad = binding_names("Jump", ackee::InputDevice::Gamepad) ==
                   std::vector<std::string>{"PadSouth"};
        jump_keys = binding_names("Jump", ackee::InputDevice::KeyboardMouse) ==
                    std::vector<std::string>{"Space"};
        move_pad = static_cast<std::int32_t>(binding_names("Move", ackee::InputDevice::Gamepad).size());
        wheel_y = mouse_wheel().y;
    }

    // Rumbles the player's pad and one that is not there, and widens the deadzones.
    void shake() {
        rumbled = rumble(0.75f, 0.25f, 0.2f);
        rumbled_nothing = rumble(1.0f, 1.0f, 1.0f, ackee::Pad::slot(5));
        set_pad_deadzones(0.2f, 0.4f);
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(read), ACKEE_FUNCTION(shake))
};
ACKEE_REGISTER(CppGamer);

// Phase 80a: hears a character's notify states through the event calls ABI 1.14 already has, a
// fixed tick at a time, exactly as `Notifier` in the Rust probe does.
class CppNotifier : public ackee::Component {
    ACKEE_COMPONENT(CppNotifier)
public:
    ACKEE_PROPERTY(std::int32_t, ticks) = 0;
    ACKEE_PROPERTY(ackee::String, log);
    ACKEE_PROPERTY(std::int32_t, inside) = 0;
    ACKEE_PROPERTY(std::int32_t, open) = 0;

    void listen() {
        ticks = ticks + 1;
        const ackee::Entity me = entity();
        std::string written(log.get().view());
        const auto ends_with = [](const std::string& text, std::string_view suffix) {
            return text.size() >= suffix.size() &&
                   text.compare(text.size() - suffix.size(), suffix.size(), suffix) == 0;
        };
        for (const ackee::AnimationEvent& event : animation_events(me)) {
            if (ends_with(event.name, ":tick")) {
                inside = inside + 1;
                continue;
            }
            if (ends_with(event.name, ":begin")) {
                open = open + 1;
            } else if (ends_with(event.name, ":end")) {
                open = open - 1;
            } else {
                continue;
            }
            written += std::to_string(ticks) + " " + event.name + ";";
        }
        log = written;
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(listen))
};
ACKEE_REGISTER(CppNotifier);

#include <bit>

// UI layouts (Phase 82), like `Layouts` in the Rust probe: a layout laid out at a screen size after
// some seconds of its animations, a scripted run of its widgets, and a scripted stack of screens.
// The rectangles must match the engine's to the bit, and the logs and draws the Rust probe's.
namespace layouts_probe {

inline std::uint32_t bits(float f) { return std::bit_cast<std::uint32_t>(f); }

inline std::string describe_placed(const std::vector<ackee::layout::Placed>& placed) {
    std::string out;
    for (const ackee::layout::Placed& p : placed) {
        out += std::format("{}.{}:{:08x},{:08x},{:08x},{:08x}", p.node, p.copy, bits(p.rect.v[0]), bits(p.rect.v[1]),
                           bits(p.rect.v[2]), bits(p.rect.v[3]));
        if (p.clip) {
            out += std::format("/{:08x},{:08x},{:08x},{:08x}", bits(p.clip->v[0]), bits(p.clip->v[1]),
                               bits(p.clip->v[2]), bits(p.clip->v[3]));
        }
        out += std::format("@{:08x};", bits(p.opacity));
    }
    return out;
}

inline std::string describe_values(const ackee::layout::Values& values) {
    std::string out;
    bool first = true;
    for (const auto& [k, v] : values) {
        if (!first) {
            out += ',';
        }
        first = false;
        out += k + "=" + ackee::layout::format_value(v, "");
    }
    return out;
}

inline std::string join(const std::vector<std::string>& parts, std::string_view by) {
    std::string out;
    for (std::size_t i = 0; i < parts.size(); ++i) {
        if (i > 0) {
            out += by;
        }
        out += parts[i];
    }
    return out;
}

inline std::optional<ackee::Vec2> centre_of(const ackee::layout::Ui& ui, ackee::Vec2 screen, std::string_view id) {
    const std::optional<std::size_t> node = ui.layout.find(id);
    if (!node) {
        return std::nullopt;
    }
    for (const ackee::layout::Placed& p : ui.lay_out(screen)) {
        if (p.node == *node) {
            const float half_w = p.rect.v[2] * 0.5f;
            const float half_h = p.rect.v[3] * 0.5f;
            return ackee::Vec2{p.rect.v[0] + half_w, p.rect.v[1] + half_h};
        }
    }
    return std::nullopt;
}

inline bool has(std::string_view fired, std::string_view id) {
    std::size_t start = 0;
    for (;;) {
        const std::size_t comma = fired.find(',', start);
        const std::string_view part = fired.substr(start, comma == std::string_view::npos ? fired.npos : comma - start);
        if (part == id) {
            return true;
        }
        if (comma == std::string_view::npos) {
            return false;
        }
        start = comma + 1;
    }
}

} // namespace layouts_probe

class CppLayouts : public ackee::Component {
    ACKEE_COMPONENT(CppLayouts)
public:
    ACKEE_PROPERTY(ackee::String, rects);
    ACKEE_PROPERTY(ackee::String, log);

    void lay_out(std::string_view source, float width, float height, float seconds) {
        using namespace ackee::layout;
        Error error;
        const std::optional<Layout> layout = Layout::parse(source, &error);
        if (!layout) {
            rects = std::format("error: line {}: {}", error.line, error.message);
            return;
        }
        Animator animator;
        if (layout->states.contains("open")) {
            animator.go_to(*layout, "open");
        }
        for (const auto& [name, animation] : layout->animations) {
            (void)animation;
            animator.play(*layout, name);
        }
        const int steps = static_cast<int>(std::round(seconds * 60.0f));
        for (int i = 0; i < steps; ++i) {
            animator.update(1.0f / 60.0f);
        }
        Frame frame;
        frame.screen[0] = width;
        frame.screen[1] = height;
        frame.safe[0] = width * 0.03f;
        frame.safe[1] = height * 0.04f;
        frame.safe[2] = width * 0.03f;
        frame.safe[3] = height * 0.04f;
        rects = layouts_probe::describe_placed(ackee::layout::lay_out(*layout, frame, layout->preview, animator));
    }

    void draw(std::string_view source) {
        using namespace ackee::layout;
        using layouts_probe::centre_of;
        Error error;
        std::optional<Ui> parsed = Ui::parse(source, &error);
        if (!parsed) {
            log = std::format("error: line {}: {}", error.line, error.message);
            return;
        }
        Ui& ui = *parsed;
        ui.values = ui.layout.preview;
        const ackee::Vec2 screen = ui_screen_size();
        std::string out;
        for (int frame = 0; frame < 12; ++frame) {
            ackee::WidgetInput input;
            switch (frame) {
            case 1:
            case 5: input.down = true; break;
            case 2:
            case 7: input.accept = true; break;
            case 3:
            case 6: input.right = true; break;
            case 4:
                input.mouse = centre_of(ui, screen, "play");
                input.click = input.held = true;
                break;
            case 8:
                input.mouse = centre_of(ui, screen, "scroll");
                input.wheel = -1.0f;
                break;
            case 9:
                input.mouse = centre_of(ui, screen, "name");
                input.click = input.held = true;
                input.typed = "Ada";
                break;
            case 10:
                input.mouse = centre_of(ui, screen, "name");
                input.erase = true;
                break;
            case 11: input.back = true; break;
            default: break;
            }
            if (frame == 7) {
                ui.theme = "contrast";
            }
            ui.update(1.0f / 60.0f);
            const bool back = ui.draw_with(*this, std::move(input));
            out += std::format("{}:{}|focus={}|{}{};", frame, layouts_probe::join(ui.events(), ","), ui.widgets.focus,
                               layouts_probe::describe_values(ui.values), back ? "|back" : "");
        }
        log = out;
    }

    void screens(std::string_view menu, std::string_view options, std::string_view confirm) {
        using namespace ackee::layout;
        using layouts_probe::centre_of;
        using layouts_probe::has;
        std::optional<Ui> menu_ui = Ui::parse(menu);
        if (!menu_ui || !Ui::parse(options) || !Ui::parse(confirm)) {
            log = std::string("error: a screen's layout");
            return;
        }
        const ackee::Vec2 screen = ui_screen_size();
        Screens stack;
        stack.push(*this, "menu", std::move(*menu_ui));
        std::string out;
        for (int frame = 0; frame < 12; ++frame) {
            ackee::WidgetInput input;
            switch (frame) {
            case 1:
                input.mouse = stack.top() ? centre_of(stack.top()->ui, screen, "options") : std::nullopt;
                input.click = input.held = true;
                break;
            case 2:
            case 9: input.down = true; break;
            case 3: {
                // Where the menu's quit button is, under the options: the menu must not hear it.
                Screen* under = stack.get("menu");
                input.mouse = under ? centre_of(under->ui, screen, "quit") : std::nullopt;
                input.click = input.held = true;
                break;
            }
            case 4:
            case 11: input.back = true; break;
            case 5:
            case 7:
                input.mouse = stack.top() ? centre_of(stack.top()->ui, screen, "quit") : std::nullopt;
                input.click = input.held = true;
                break;
            case 6:
            case 10: input.accept = true; break;
            default: break;
            }
            const std::optional<std::string> closed = stack.draw_with(*this, std::move(input));
            const std::string fired = stack.top() ? layouts_probe::join(stack.top()->ui.events(), ",") : std::string();
            out += std::format("{}:{}|{}|{}", frame, layouts_probe::join(stack.names(), ">"), fired,
                               closed ? *closed : std::string("-"));
            // The game's side: what the menus' buttons do.
            if (has(fired, "options")) {
                stack.push(*this, "options", std::move(*Ui::parse(options)));
            }
            if (has(fired, "quit")) {
                stack.push(*this, "confirm", std::move(*Ui::parse(confirm)));
            }
            if (has(fired, "no") || has(fired, "yes")) {
                stack.pop(*this);
                if (has(fired, "yes")) {
                    out += "|quit";
                }
            }
            out += ";";
        }
        log = out;
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(lay_out, ackee::params("source", "width", "height", "seconds")),
                    ACKEE_FUNCTION(draw, ackee::params("source")),
                    ACKEE_FUNCTION(screens, ackee::params("menu", "options", "confirm")))
};
ACKEE_REGISTER(CppLayouts);
