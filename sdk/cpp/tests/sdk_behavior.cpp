// Exercises the C++ SDK against a fake engine implemented in this file: module
// description, reflection offsets, construction, callbacks, transform write-back,
// exception containment and logging. Runs in every C++ standard the CI matrix builds.
#include <ackee/ackee.hpp>

#include <algorithm>
#include <array>
#include <cstdint>
#include <optional>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <limits>
#include <map>
#include <memory>
#include <source_location>
#include <span>
#include <stdexcept>
#include <string>
#include <string_view>
#include <vector>

extern "C" const AckeeModuleDesc* ackee_module_init(const AckeeApi* api) noexcept;

// ----- Components under test -----------------------------------------------------------

class Mover : public ackee::Component {
    ACKEE_COMPONENT(Mover)
public:
    ACKEE_PROPERTY(float, speed) = 2.0f;
    ACKEE_PROPERTY(std::int32_t, ticks) = 0;
    ACKEE_PROPERTY(bool, explode) = false;
    ACKEE_PROPERTY(ackee::Vec3, direction) = ackee::Vec3{1.0f, 0.0f, 0.0f};
    ACKEE_PROPERTY(double, elapsed_seen) = 0.0;

    std::string name = "a heap-allocating string member, longer than any small-string buffer";

    void on_begin_play() override { transform()->translation.y = 10.0f; }

    void on_tick(float dt) override {
        ticks += 1;
        elapsed_seen = elapsed();
        if (explode) {
            throw std::runtime_error("boom");
        }
        auto t = transform();
        t->translation += direction.get() * (speed * dt);
    }

    void on_end_play() override { despawn(entity()); }
};
ACKEE_REGISTER(Mover);

// Exercises the ABI 1.1 gameplay functions through the SDK wrappers.
class Gameplay : public ackee::Component {
    ACKEE_COMPONENT(Gameplay)
public:
    ACKEE_PROPERTY(bool, ok) = false;

    void on_tick(float dt) override {
        const auto player = find_entity("Player");
        const auto hit = raycast({0, 0, 0}, {0, 0, -1}, 10.0f);
        const auto move = move_character({1.0f, 0.0f, 0.0f}, dt);
        const auto touching = overlaps();
        set_global("score", global("score") + 1.0);
        set_status("status line");
        play_sound("sounds/pickup.wav", 0.5f);
        ok = player && entity_name(*player) == "Player" && !find_entity("Nobody") && action_pressed("Jump") &&
             !action_down("Fire") && axis("MoveForward") == 0.5f && velocity(*player)->y == 2.0f && hit &&
             hit->entity.index() == 9 && hit->distance == 4.0f && move && move->grounded &&
             move->translation.x == 1.0f && touching.size() == 1 && touching[0] == *player &&
             spawn_prefab("prefabs/crate.ron", ackee::Transform{}).index() == 12;
        save_game("slot");

        // ABI 1.2
        bool media = false;
        {
            const auto scope = profile("media");
            const auto mouse = mouse_position();
            ui_rect({10.0f, 20.0f, 30.0f, 40.0f}, ackee::Color::rgb(1.0f, 0.5f, 0.0f));
            ui_text({0.0f, 0.0f}, 24.0f, "Score", ackee::Color::white(), ackee::Align::Right);
            media = mouse && mouse->x == 640.0f && mouse_down(ackee::MouseButton::Left) &&
                    !mouse_pressed(ackee::MouseButton::Right) && random() == 0.25 &&
                    random_range(2.0f, 4.0f) == 2.5f && ui_screen_size() == ackee::Vec2{1280.0f, 720.0f} &&
                    ui_image({0, 0, 1, 1}, "textures/a.png") && burst_particles(entity(), 12) &&
                    set_particles_emitting(entity(), false) && play_animation(entity(), "Walk") &&
                    set_animation_speed(entity(), 2.0f) && animation_time(entity()) == 0.5f &&
                    !animation_time(ackee::Entity{AckeeEntity{8, 1}}) && play_sprite(entity(), "Run") &&
                    set_sprite_frame(entity(), 3) && set_sprite_color(entity(), ackee::Color::black()) &&
                    !set_sprite_flip(entity(), true, false) && ackee::text_width("héllo", 10.0f) > 30.1f &&
                    ackee::text_width("héllo", 10.0f) < 30.11f;
        }
        media_ok = media;

        // ABI 1.5
        const auto spin = angular_velocity(entity());
        const auto masked = raycast_layers({0, 0, 0}, {0, 0, -1}, 10.0f, std::nullopt, layer_mask("enemy"));
        const auto cast = shape_cast(ackee::Shape::capsule(1.0f, 0.5f), {0, 5, 0}, ackee::Quat::identity(), {0, -1, 0},
                                     10.0f);
        physics_ok = add_force(entity(), {1, 0, 0}) && add_force_at_point(entity(), {1, 0, 0}, {0, 0.5f, 0}) &&
                     add_torque(entity(), {0, 1, 0}) && apply_impulse_at_point(entity(), {1, 0, 0}, {0, 0.5f, 0}) &&
                     apply_torque_impulse(entity(), {0, 1, 0}) && spin && spin->y == 3.0f &&
                     set_angular_velocity(entity(), {0, 0, 0}) && layer_mask("enemy").bits == 4 &&
                     layer_mask({"enemy", "nope"}) == ackee::LayerMask{4} && masked && masked->entity.index() == 9 &&
                     !raycast_layers({0, 0, 0}, {0, 0, -1}, 10.0f, std::nullopt, ackee::LayerMask::none()) &&
                     overlaps_layers(ackee::LayerMask::all()).size() == 2 &&
                     overlaps_of(*player, ackee::LayerMask{4}).size() == 1 && cast && cast->distance == 2.5f &&
                     cast->started_inside && cast->normal.y == 1.0f &&
                     !shape_cast(ackee::Shape::ball(1.0f), {}, {}, {0, -1, 0}, 10.0f) &&
                     joint_position(entity(), ackee::JointAxis::AngularX) == 1.25f &&
                     !joint_position(entity(), ackee::JointAxis::LinearX) &&
                     set_joint_motor_target(entity(), ackee::JointAxis::AngularX, 90.0f, 0.0f) &&
                     !set_joint_motor_target(entity(), ackee::JointAxis::AngularY, 90.0f, 0.0f);

        // ABI 1.6
        const auto state = ragdoll_state(entity());
        const auto bone = ragdoll_bone_transform(entity(), 2);
        const auto shot = raycast_bone({0, 0, 0}, {0, 0, -1}, 10.0f);
        // ABI 1.8
        const auto height = terrain_height_at(1.0f, 3.0f);
        const auto normal = terrain_normal_at(1.0f, 3.0f);
        const auto layer = terrain_layer_at(1.0f, 3.0f);
        const auto long_layer = terrain_layer_at(60.0f, 3.0f);
        terrain_ok = height == 5.0f && normal && normal->y == 1.0f && layer && layer->index == 1u &&
                     layer->name == "sand" && long_layer && long_layer->index == 3u &&
                     long_layer->name == std::string(100, 'g') && !terrain_height_at(200.0f, 0.0f) &&
                     !terrain_normal_at(200.0f, 0.0f) && !terrain_layer_at(200.0f, 0.0f);

        ragdoll_ok = ragdoll_set_mode(entity(), ackee::RagdollMode::Dynamic, 0.5f) &&
                     ragdoll_set_mode(entity(), ackee::RagdollMode::Partial, 0.1f, "spine") &&
                     !ragdoll_set_mode(entity(), ackee::RagdollMode::Partial, 0.1f) && state &&
                     state->mode == ackee::RagdollMode::Powered && state->bone_count == 11 && state->blend == 0.75f &&
                     state->getting_up && ragdoll_apply_impulse(entity(), 3, {1, 0, 0}, {0, 0.5f, 0}) &&
                     !ragdoll_apply_impulse(entity(), 99, {1, 0, 0}, {0, 0.5f, 0}) &&
                     ragdoll_set_strength(entity(), 0.5f, 0.25f) && bone && bone->translation.y == 0.9f &&
                     ragdoll_bone_index(entity(), "head") == 2u && !ragdoll_bone_index(entity(), "tail") &&
                     ragdoll_get_up(entity(), 0.5f) && shot && shot->hit.entity.index() == 9 && shot->bone == 4u;
    }
    bool media_ok = false;
    bool physics_ok = false;
    bool ragdoll_ok = false;
    bool terrain_ok = false;
};
ACKEE_REGISTER(Gameplay);

// Exercises the ABI 1.7 networking wrappers.
class Networked : public ackee::Component {
    ACKEE_COMPONENT(Networked)
    ACKEE_FUNCTIONS(ACKEE_RPC(fire, ackee::server, ackee::reliable, ackee::params("power")),
                    ACKEE_RPC(hop, ackee::multicast), ACKEE_FUNCTION(plain))
public:
    void fire(float power) { fired += power; }
    void hop() { hops += 1; }
    void plain() {}

    void on_tick(float) override {
        const auto owner = net_owner(entity());
        const auto spawned = net_spawn("prefabs/pawn.ron", {1, 2, 3}, 5);
        ok = net_mode() == ackee::NetMode::ListenServer && net_is_server() && !net_local_client() &&
             net_has_authority(entity()) && !net_is_locally_controlled(entity()) && owner == 4u &&
             !net_owner(ackee::Entity{AckeeEntity{2, 1}}) && net_set_owner(entity(), ackee::net_server) &&
             !net_set_owner(entity(), 3) && spawned && spawned->index() == 11 &&
             !net_spawn("prefabs/other.ron", {1, 2, 3}, 5) && rpc(&Networked::fire, 2.5f) && fired == 0.0f &&
             rpc(&Networked::hop) && hops == 1 && !rpc(&Networked::plain) &&
             net_call_rpc(entity(), "Other", "remote", 1.0f) == std::optional<bool>{false};
    }
    void on_rep_notify(std::string_view field) override { notified = std::string(field); }
    void on_client_connected(std::uint32_t client) override { connected = client; }
    void on_client_disconnected(std::uint32_t client) override { disconnected = client; }

    float fired = 0.0f;
    int hops = 0;
    bool ok = false;
    std::string notified;
    std::uint32_t connected = 0;
    std::uint32_t disconnected = 0;
};
ACKEE_REGISTER(Networked);

class Empty : public ackee::Component {
    ACKEE_COMPONENT(Empty)
};
ACKEE_REGISTER(Empty);

// Exercises the ABI 1.3 fixed-step and hierarchy wrappers.
class Rigged : public ackee::Component {
    ACKEE_COMPONENT(Rigged)
public:
    ACKEE_PROPERTY(std::int32_t, fixed_ticks) = 0;
    bool hierarchy_ok = false;

    void on_fixed_tick(float step) override {
        fixed_ticks += 1;
        const ackee::Entity child{AckeeEntity{5, 1}};
        const auto local = get_local_transform(child);
        const auto kids = children_of(entity());
        hierarchy_ok = step == 0.02f && fixed_tick() == 77 && fixed_step() == 0.02f && local &&
                       local->translation == ackee::Vec3{1.0f, 2.0f, 3.0f} &&
                       set_local_transform(child, ackee::Transform{}) && parent_of(child) == entity() &&
                       !parent_of(entity()) && set_parent(child, entity()) && !set_parent(child, std::nullopt, false) &&
                       kids.size() == 2 && kids[1].index() == 11;
    }
};
ACKEE_REGISTER(Rigged);
ACKEE_REQUIRE(Rigged, "Mover", "Transform");

// Exercises reflection v2 and the ABI 1.4 function and event registry.
enum class Level : std::int32_t { Low = 1, High = 5 };
ACKEE_ENUM(Level, Low, High);

struct Point {
    ACKEE_STRUCT(Point)
    ACKEE_PROPERTY(float, x, ackee::range(-1.0, 1.0)) = 0.5f;
    ACKEE_PROPERTY(ackee::String, label) = "origin";
};

using Triple = std::array<std::int32_t, 3>;

class Reflected : public ackee::Component {
    ACKEE_COMPONENT(Reflected)
public:
    ACKEE_PROPERTY(ackee::String, title, ackee::tooltip("Shown on top"), ackee::replicated) = "hello";
    ACKEE_PROPERTY(ackee::Array<ackee::String>, tags) = ackee::Array<ackee::String>{"a", "b"};
    ACKEE_PROPERTY(Level, level, ackee::notify("on_level")) = Level::High;
    ACKEE_PROPERTY(Point, point);
    ACKEE_PROPERTY(ackee::Array<Point>, points);
    ACKEE_PROPERTY(Triple, triple, ackee::transient) = Triple{1, 2, 3};
    ACKEE_PROPERTY(ackee::AssetPath, icon, ackee::category("Look")) = "textures/a.png";

    std::int32_t add(std::int32_t a, std::int32_t b) { return a + b; }
    Level raise(Level current) const { return current == Level::Low ? Level::High : Level::Low; }
    void greet(std::string_view who) {
        title = who;
        emit_event("greeted", who, level.get());
    }
    std::optional<std::int32_t> ask_other() {
        const auto result = call_function(ackee::Entity{AckeeEntity{3, 1}}, "Other", "answer", 1.5f);
        return result ? result->as<std::int32_t>() : std::nullopt;
    }

    ACKEE_FUNCTIONS(
        ACKEE_FUNCTION(add, ackee::pure, ackee::params("a", "b")),
        ACKEE_FUNCTION(raise, ackee::graph, ackee::params("current")),
        ACKEE_FUNCTION(greet, ackee::params("who")))
    ACKEE_EVENTS(ACKEE_EVENT(greeted, ackee::param<std::string_view>("who"), ackee::param<Level>("level")))
};
ACKEE_REGISTER(Reflected);

// Accessing the engine outside a callback must throw, not crash.
class OutsideAccess : public ackee::Component {
    ACKEE_COMPONENT(OutsideAccess)
public:
    OutsideAccess() { (void)entity(); }
};
ACKEE_REGISTER(OutsideAccess);

// ----- Fake engine ---------------------------------------------------------------------

namespace {

int g_failures = 0;

void check(bool ok, std::string_view what, std::source_location where = std::source_location::current()) {
    if (!ok) {
        std::fprintf(stderr, "%s:%u: check failed: %.*s\n", where.file_name(), static_cast<unsigned>(where.line()),
                     static_cast<int>(what.size()), what.data());
        ++g_failures;
    }
}

struct FakeEngine {
    AckeeTransform transform{{0, 0, 0}, {0, 0, 0, 1}, {1, 1, 1}};
    std::vector<std::string> logs;
    std::vector<AckeeEntity> despawned;
};
FakeEngine g_engine;

void fake_log(void*, std::uint32_t level, const char* message, std::size_t length) {
    g_engine.logs.push_back(std::to_string(level) + ":" + std::string(message, length));
}
double fake_elapsed(void* host) { return host != nullptr ? 42.5 : -1.0; }
bool fake_alive(void*, AckeeEntity) { return true; }
AckeeEntity fake_spawn(void*) { return AckeeEntity{99, 1}; }
AckeeStatus fake_despawn(void*, AckeeEntity e) {
    g_engine.despawned.push_back(e);
    return ACKEE_OK;
}
AckeeStatus fake_get_transform(void*, AckeeEntity, AckeeTransform* out) {
    *out = g_engine.transform;
    return ACKEE_OK;
}
AckeeStatus fake_set_transform(void*, AckeeEntity, const AckeeTransform* value) {
    g_engine.transform = *value;
    return ACKEE_OK;
}
bool fake_key(void*, std::uint32_t key) { return key == ACKEE_KEY_SPACE; }

// ABI 1.1
std::string g_status;
double g_score = 0.0;
AckeeEntity fake_find(void*, const char* name, std::size_t length) {
    return std::string_view(name, length) == "Player" ? AckeeEntity{5, 1} : AckeeEntity{};
}
std::size_t fake_entity_name(void*, AckeeEntity e, char* out, std::size_t capacity) {
    const std::string_view name = e.index == 5 ? "Player" : "";
    if (out != nullptr) {
        std::memcpy(out, name.data(), std::min(capacity, name.size()));
    }
    return name.size();
}
double fake_global_get(void*, const char*, std::size_t) { return g_score; }
void fake_global_set(void*, const char*, std::size_t, double value) { g_score = value; }
bool fake_action(void*, const char* name, std::size_t length) { return std::string_view(name, length) == "Jump"; }
float fake_axis(void*, const char*, std::size_t) { return 0.5f; }
AckeeStatus fake_velocity_get(void*, AckeeEntity, AckeeVec3* out) {
    *out = AckeeVec3{1.0f, 2.0f, 3.0f};
    return ACKEE_OK;
}
AckeeStatus fake_vector_op(void*, AckeeEntity, const AckeeVec3*) { return ACKEE_OK; }
AckeeStatus fake_move(void*, AckeeEntity, const AckeeVec3* desired, float, AckeeCharacterMove* out) {
    *out = AckeeCharacterMove{*desired, true};
    return ACKEE_OK;
}
bool fake_raycast(void*, const AckeeVec3*, const AckeeVec3*, float, AckeeEntity, AckeeRayHit* out) {
    *out = AckeeRayHit{AckeeEntity{9, 1}, 4.0f, {0.0f, 0.0f, -4.0f}, {0.0f, 0.0f, 1.0f}};
    return true;
}
std::uint32_t fake_overlaps(void*, AckeeEntity, AckeeEntity* out, std::uint32_t capacity) {
    if (capacity > 0) {
        out[0] = AckeeEntity{5, 1};
    }
    return 1;
}
AckeeStatus fake_path_op(void*, const char*, std::size_t, float) { return ACKEE_OK; }
void fake_status(void*, const char* text, std::size_t length) { g_status.assign(text, length); }
AckeeEntity fake_spawn_prefab(void*, const char*, std::size_t, const AckeeTransform*) { return AckeeEntity{12, 1}; }
AckeeStatus fake_slot(void*, const char*, std::size_t) { return ACKEE_OK; }

// ABI 1.2
struct FakeMedia {
    std::string text;
    AckeeRect rect{};
    AckeeColor color{};
    std::uint32_t align = 99;
    int profile_depth = 0;
    std::string animation;
    std::uint32_t burst = 0;
};
FakeMedia g_media;
bool fake_mouse_position(void*, AckeeVec2* out) {
    *out = AckeeVec2{640.0f, 360.0f};
    return true;
}
bool fake_mouse_button(void*, std::uint32_t button) { return button == ACKEE_MOUSE_LEFT; }
double fake_random(void*) { return 0.25; }
void fake_screen_size(void*, AckeeVec2* out) { *out = AckeeVec2{1280.0f, 720.0f}; }
void fake_ui_rect(void*, const AckeeRect* rect, const AckeeColor* color) {
    g_media.rect = *rect;
    g_media.color = *color;
}
void fake_ui_text(void*, float, float, float, const AckeeColor*, std::uint32_t align, const char* text,
                  std::size_t length) {
    g_media.text.assign(text, length);
    g_media.align = align;
}
AckeeStatus fake_ui_image(void*, const AckeeRect*, const AckeeColor*, const char*, std::size_t) { return ACKEE_OK; }
AckeeStatus fake_burst(void*, AckeeEntity, std::uint32_t count) {
    g_media.burst = count;
    return ACKEE_OK;
}
AckeeStatus fake_entity_flag(void*, AckeeEntity, bool) { return ACKEE_OK; }
AckeeStatus fake_animation_play(void*, AckeeEntity, const char* name, std::size_t length, float, bool) {
    g_media.animation.assign(name, length);
    return ACKEE_OK;
}
AckeeStatus fake_entity_float(void*, AckeeEntity, float) { return ACKEE_OK; }
float fake_animation_time(void*, AckeeEntity e) { return e.index == 7 ? 0.5f : -1.0f; }
AckeeStatus fake_sprite_play(void*, AckeeEntity, const char*, std::size_t) { return ACKEE_OK; }
AckeeStatus fake_sprite_frame(void*, AckeeEntity, std::uint32_t) { return ACKEE_OK; }
AckeeStatus fake_sprite_color(void*, AckeeEntity, const AckeeColor*) { return ACKEE_OK; }
AckeeStatus fake_sprite_flip(void*, AckeeEntity, bool, bool) { return ACKEE_ERROR; }
void fake_profile_begin(void*, const char*, std::size_t) { ++g_media.profile_depth; }
void fake_profile_end(void*) { --g_media.profile_depth; }

// ABI 1.3
std::uint64_t fake_fixed_tick(void*) { return 77; }
float fake_fixed_step(void*) { return 0.02f; }
AckeeStatus fake_get_local(void*, AckeeEntity, AckeeTransform* out) {
    *out = AckeeTransform{{1.0f, 2.0f, 3.0f}, {0.0f, 0.0f, 0.0f, 1.0f}, {1.0f, 1.0f, 1.0f}};
    return ACKEE_OK;
}
AckeeStatus fake_set_local(void*, AckeeEntity e, const AckeeTransform*) { return e.index == 5 ? ACKEE_OK : ACKEE_ERROR; }
AckeeEntity fake_get_parent(void*, AckeeEntity e) { return e.index == 5 ? AckeeEntity{7, 3} : AckeeEntity{}; }
AckeeStatus fake_set_parent(void*, AckeeEntity, AckeeEntity parent, bool keep_world) {
    return keep_world && parent.generation != 0 ? ACKEE_OK : ACKEE_ERROR;
}
std::uint32_t fake_child_count(void*, AckeeEntity) { return 2; }
AckeeEntity fake_child_at(void*, AckeeEntity, std::uint32_t index) { return AckeeEntity{10 + index, 1}; }

// ABI 1.4: a real allocator for strings and arrays, and recorded calls and events.
void fake_string_assign(void*, AckeeString* string, const char* data, std::size_t length) {
    if (length > string->capacity) {
        std::free(string->data);
        string->data = static_cast<char*>(std::malloc(length));
        string->capacity = static_cast<std::uint32_t>(length);
    }
    if (length > 0) {
        std::memmove(string->data, data, length);
    }
    string->length = static_cast<std::uint32_t>(length);
}
void fake_string_release(void*, AckeeString* string) {
    std::free(string->data);
    *string = AckeeString{};
}
AckeeStatus fake_array_resize(void*, AckeeArray* array, std::uint32_t size, std::uint32_t, std::uint32_t length) {
    if (length > array->capacity) {
        void* data = std::calloc(length, size);
        if (array->data != nullptr) {
            std::memcpy(data, array->data, std::size_t{array->length} * size);
            std::free(array->data);
        }
        array->data = data;
        array->capacity = length;
    } else if (length > array->length) {
        std::memset(static_cast<char*>(array->data) + std::size_t{array->length} * size, 0,
                    std::size_t{length - array->length} * size);
    }
    array->length = length;
    return ACKEE_OK;
}
void fake_array_release(void*, AckeeArray* array, std::uint32_t, std::uint32_t) {
    std::free(array->data);
    *array = AckeeArray{};
}
struct FakeCalls {
    std::string function;
    float argument = 0.0f;
    std::string event;
    std::string event_text;
    std::int32_t event_level = 0;
};
FakeCalls g_calls;
AckeeStatus fake_call_function(void*, AckeeEntity, AckeeStr component, AckeeStr function, const AckeeValue* args,
                               std::uint32_t count, AckeeValue* out) {
    g_calls.function = std::string(component.data, component.length) + "." + std::string(function.data, function.length);
    g_calls.argument = count == 1 && args[0].type_ == ACKEE_PROPERTY_F32 ? args[0].data.f32_ : -1.0f;
    out->type_ = ACKEE_PROPERTY_I32;
    out->data.i32_ = 42;
    return ACKEE_OK;
}
AckeeStatus fake_event_emit(void*, AckeeEntity, AckeeStr event, const AckeeValue* args, std::uint32_t count) {
    g_calls.event.assign(event.data, event.length);
    if (count == 2) {
        g_calls.event_text.assign(args[0].data.string.data, args[0].data.string.length);
        g_calls.event_level = args[1].data.i32_;
    }
    return ACKEE_OK;
}
AckeeStatus fake_get_field(void*, AckeeEntity, AckeeStr, AckeeStr, AckeeValue* out) {
    out->type_ = ACKEE_PROPERTY_BOOL;
    out->data.boolean = true;
    return ACKEE_OK;
}
AckeeStatus fake_set_field(void*, AckeeEntity, AckeeStr, AckeeStr, const AckeeValue*) { return ACKEE_ERROR; }

// ABI 1.5
AckeeStatus fake_vector_at_point(void*, AckeeEntity, const AckeeVec3*, const AckeeVec3* point) {
    return point->y == 0.5f ? ACKEE_OK : ACKEE_ERROR;
}
AckeeStatus fake_angular_get(void*, AckeeEntity, AckeeVec3* out) {
    *out = AckeeVec3{0.0f, 3.0f, 0.0f};
    return ACKEE_OK;
}
std::uint32_t fake_layer_mask(void*, const char* name, std::size_t length) {
    return std::string_view(name, length) == "enemy" ? 4u : 0u;
}
bool fake_raycast_layers(void*, const AckeeVec3*, const AckeeVec3*, float, AckeeEntity, std::uint32_t mask,
                         AckeeRayHit* out) {
    if (mask != 4) {
        return false;
    }
    *out = AckeeRayHit{AckeeEntity{9, 1}, 4.0f, {0.0f, 0.0f, -4.0f}, {0.0f, 0.0f, 1.0f}};
    return true;
}
std::uint32_t fake_overlaps_layers(void*, AckeeEntity, std::uint32_t mask, AckeeEntity* out, std::uint32_t capacity) {
    const std::uint32_t count = mask == ACKEE_LAYERS_ALL ? 2 : 1;
    for (std::uint32_t i = 0; i < count && i < capacity; ++i) {
        out[i] = AckeeEntity{5 + i, 1};
    }
    return count;
}
bool fake_shape_cast(void*, const AckeeShape* shape, const AckeeVec3*, const AckeeQuat*, const AckeeVec3*, float,
                     AckeeEntity, std::uint32_t, AckeeShapeHit* out) {
    if (shape->type_ != ACKEE_SHAPE_CAPSULE || shape->radius != 0.5f || shape->half_height != 1.0f) {
        return false;
    }
    *out = AckeeShapeHit{AckeeEntity{9, 1}, 2.5f, {0.0f, 0.0f, 0.0f}, {0.0f, 1.0f, 0.0f}, true};
    return true;
}
AckeeStatus fake_joint_position(void*, AckeeEntity, std::uint32_t axis, float* out) {
    if (axis != ACKEE_JOINT_AXIS_ANGULAR_X) {
        return ACKEE_ERROR;
    }
    *out = 1.25f;
    return ACKEE_OK;
}
AckeeStatus fake_joint_motor(void*, AckeeEntity, std::uint32_t axis, float position, float velocity) {
    return axis == ACKEE_JOINT_AXIS_ANGULAR_X && position == 90.0f && velocity == 0.0f ? ACKEE_OK : ACKEE_ERROR;
}

// ABI 1.6
AckeeStatus fake_ragdoll_mode(void*, AckeeEntity, std::uint32_t mode, const char* root, std::size_t length, float) {
    if (mode == ACKEE_RAGDOLL_PARTIAL) {
        return std::string_view(root, length) == "spine" ? ACKEE_OK : ACKEE_ERROR;
    }
    return ACKEE_OK;
}
AckeeStatus fake_ragdoll_state(void*, AckeeEntity, AckeeRagdollState* out) {
    *out = AckeeRagdollState{ACKEE_RAGDOLL_POWERED, 11, 0.75f, true};
    return ACKEE_OK;
}
AckeeStatus fake_ragdoll_impulse(void*, AckeeEntity, std::uint32_t bone, const AckeeVec3*, const AckeeVec3*) {
    return bone < 11 ? ACKEE_OK : ACKEE_ERROR;
}
AckeeStatus fake_ragdoll_strength(void*, AckeeEntity, float strength, float balance) {
    return strength == 0.5f && balance == 0.25f ? ACKEE_OK : ACKEE_ERROR;
}
AckeeStatus fake_ragdoll_bone(void*, AckeeEntity, std::uint32_t bone, AckeeTransform* out) {
    if (bone != 2) {
        return ACKEE_ERROR;
    }
    *out = AckeeTransform{{0.0f, 0.9f, 0.0f}, {0.0f, 0.0f, 0.0f, 1.0f}, {1.0f, 1.0f, 1.0f}};
    return ACKEE_OK;
}
std::int32_t fake_ragdoll_bone_index(void*, AckeeEntity, const char* name, std::size_t length) {
    return std::string_view(name, length) == "head" ? 2 : -1;
}
AckeeStatus fake_ragdoll_get_up(void*, AckeeEntity, float seconds) { return seconds > 0.0f ? ACKEE_OK : ACKEE_ERROR; }
bool fake_raycast_bone(void*, const AckeeVec3*, const AckeeVec3*, float, AckeeEntity, std::uint32_t, AckeeRayHit* out,
                       std::int32_t* bone) {
    *out = AckeeRayHit{AckeeEntity{9, 1}, 4.0f, {0.0f, 0.0f, -4.0f}, {0.0f, 0.0f, 1.0f}};
    *bone = 4;
    return true;
}

// ABI 1.7
std::string g_rpc_calls;
std::uint32_t fake_net_mode(void*) { return ACKEE_NET_LISTEN_SERVER; }
bool fake_net_is_server(void*) { return true; }
std::uint32_t fake_net_local_client(void*) { return ACKEE_NET_SERVER; }
bool fake_net_authority(void*, AckeeEntity) { return true; }
bool fake_net_controlled(void*, AckeeEntity) { return false; }
std::uint32_t fake_net_owner(void*, AckeeEntity e) { return e.index == 7 ? 4 : ACKEE_NET_NO_OWNER; }
AckeeStatus fake_net_set_owner(void*, AckeeEntity, std::uint32_t owner) {
    return owner == ACKEE_NET_SERVER ? ACKEE_OK : ACKEE_ERROR;
}
AckeeStatus fake_net_spawn(void*, const char* prefab, std::size_t length, const AckeeVec3* position,
                           std::uint32_t owner, AckeeEntity* out) {
    if (std::string_view(prefab, length) != "prefabs/pawn.ron" || position->y != 2.0f || owner != 5) {
        return ACKEE_ERROR;
    }
    *out = AckeeEntity{11, 1};
    return ACKEE_OK;
}
AckeeStatus fake_net_call_rpc(void*, AckeeEntity, AckeeStr component, AckeeStr function, const AckeeValue* args,
                              std::uint32_t count, bool* run_here) {
    const std::string name = std::string(component.data, component.length) + "." +
                             std::string(function.data, function.length);
    g_rpc_calls += name + ";";
    if (name == "Networked.fire") {
        *run_here = false;
        return count == 1 && args[0].type_ == ACKEE_PROPERTY_F32 && args[0].data.f32_ == 2.5f ? ACKEE_OK
                                                                                               : ACKEE_ERROR;
    }
    if (name == "Networked.hop") {
        *run_here = true;
        return count == 0 ? ACKEE_OK : ACKEE_ERROR;
    }
    if (name == "Other.remote") {
        *run_here = false;
        return ACKEE_OK;
    }
    return ACKEE_ERROR;
}

// ABI 1.8
bool fake_terrain_height(void*, float x, float z, float* out) {
    if (x > 100.0f) {
        return false;
    }
    *out = 2.0f + z;
    return true;
}
bool fake_terrain_normal(void*, float x, float, AckeeVec3* out) {
    if (x > 100.0f) {
        return false;
    }
    *out = AckeeVec3{0.0f, 1.0f, 0.0f};
    return true;
}
std::int32_t fake_terrain_layer(void*, float x, float, char* name, std::size_t capacity, std::size_t* length) {
    if (x > 100.0f) {
        return -1;
    }
    // Past 50 m a name longer than the SDK's first buffer, to take the second call.
    const std::string layer = x > 50.0f ? std::string(100, 'g') : "sand";
    if (name != nullptr) {
        std::memcpy(name, layer.data(), std::min(capacity, layer.size()));
    }
    if (length != nullptr) {
        *length = layer.size();
    }
    return x > 50.0f ? 3 : 1;
}

// ABI 1.10
struct FakeRender {
    float focus = 0.0f;
    float compensation = 0.0f;
    std::string parameter;
    std::array<float, 4> value{};
    bool has_camera = true;
};
FakeRender g_render;

AckeeStatus fake_camera_focus(void*, AckeeEntity, float metres) {
    if (!g_render.has_camera) {
        return ACKEE_ERROR;
    }
    g_render.focus = metres;
    return ACKEE_OK;
}
AckeeStatus fake_camera_compensation(void*, AckeeEntity, float stops) {
    if (!g_render.has_camera) {
        return ACKEE_ERROR;
    }
    g_render.compensation = stops;
    return ACKEE_OK;
}
AckeeStatus fake_parameter_set(void*, const char* name, std::size_t length, const float* value) {
    g_render.parameter.assign(name, length);
    std::memcpy(g_render.value.data(), value, sizeof(g_render.value));
    return ACKEE_OK;
}
AckeeStatus fake_parameter_get(void*, const char* name, std::size_t length, float* value) {
    if (g_render.parameter != std::string_view(name, length)) {
        // A parameter nobody has set reads as ones, which is what the host does.
        for (std::size_t i = 0; i < 4; ++i) {
            value[i] = 1.0f;
        }
        return ACKEE_OK;
    }
    std::memcpy(value, g_render.value.data(), sizeof(g_render.value));
    return ACKEE_OK;
}

// ABI 1.11 to 1.13: graphics settings and the window, mouse look, save slots, quitting, player
// settings and reloading the scene.
struct FakeFrontEnd {
    std::map<std::string, float, std::less<>> graphics{{"upscaler_available_fsr", 1.0f}};
    std::map<std::string, double, std::less<>> settings;
    AckeeVec2 resolution{1600.0f, 900.0f};
    bool has_window = true;
    bool captured = false;
    bool quit = false;
    bool reloaded = false;
    std::string scene_loaded;
};
FakeFrontEnd g_front;

float fake_graphics_get(void*, const char* name, std::size_t length) {
    const auto found = g_front.graphics.find(std::string_view(name, length));
    return found == g_front.graphics.end() ? 0.0f : found->second;
}
bool fake_graphics_set(void*, const char* name, std::size_t length, float value) {
    const std::string_view setting(name, length);
    // What the machine can do is read, never written.
    if (setting == "no_such_setting" || setting.starts_with("upscaler_available_")) {
        return false;
    }
    g_front.graphics[std::string(setting)] = value;
    return true;
}
void fake_resolution_get(void*, AckeeVec2* out) { *out = g_front.resolution; }
bool fake_resolution_set(void*, std::uint32_t width, std::uint32_t height) {
    if (!g_front.has_window) {
        return false;
    }
    g_front.resolution = AckeeVec2{static_cast<float>(width), static_cast<float>(height)};
    return true;
}
void fake_mouse_delta(void*, AckeeVec2* out) { *out = AckeeVec2{3.0f, -2.0f}; }
void fake_mouse_capture(void*, bool captured) { g_front.captured = captured; }
bool fake_save_peek(void*,
                    const char* slot,
                    std::size_t slot_length,
                    const char* name,
                    std::size_t name_length,
                    double* out) {
    // One slot holds a save, with one global in it.
    if (std::string_view(slot, slot_length) != "slot1") {
        return false;
    }
    if (out != nullptr) {
        *out = std::string_view(name, name_length) == "score" ? 4250.0 : 0.0;
    }
    return true;
}
void fake_quit(void*) { g_front.quit = true; }
bool fake_setting_get(void*, const char* name, std::size_t length, double* out) {
    const auto found = g_front.settings.find(std::string_view(name, length));
    if (found == g_front.settings.end()) {
        return false;
    }
    *out = found->second;
    return true;
}
void fake_setting_set(void*, const char* name, std::size_t length, double value) {
    // Not a number removes it, as the host does.
    if (std::isnan(value)) {
        g_front.settings.erase(std::string(name, length));
    } else {
        g_front.settings[std::string(name, length)] = value;
    }
}
void fake_scene_reload(void*) { g_front.reloaded = true; }
// ABI 1.15.
AckeeStatus fake_scene_load(void*, const char* path, size_t length) {
    if (path == nullptr || length == 0) {
        return ACKEE_ERROR;
    }
    g_front.scene_loaded.assign(path, length);
    return ACKEE_OK;
}

// ABI 1.17: one PlayStation pad in slot 2, the player's, with south held, north just pressed,
// east just released, the left stick pushed up and right, and the right trigger half pulled.
// The input map binds "Jump" to space and south and "Move" to W and the left stick.
struct FakePads {
    float stick_deadzone = 0.15f;
    float trigger_threshold = 0.3f;
    float strong = 0.0f;
    float weak = 0.0f;
    float seconds = 0.0f;
    std::uint32_t rumbled = 0;
};
FakePads g_pads;

bool fake_pad_here(std::uint32_t pad) { return pad == ACKEE_PAD_PLAYER || pad == 3; }
std::uint32_t fake_pad_count(void*) { return 1; }
bool fake_pad_connected(void*, std::uint32_t pad) { return fake_pad_here(pad); }
bool fake_pad_button_down(void*, std::uint32_t pad, std::uint32_t button) {
    return fake_pad_here(pad) &&
           (button == ACKEE_PAD_BUTTON_SOUTH || button == ACKEE_PAD_BUTTON_NORTH);
}
bool fake_pad_button_pressed(void*, std::uint32_t pad, std::uint32_t button) {
    return fake_pad_here(pad) && button == ACKEE_PAD_BUTTON_NORTH;
}
bool fake_pad_button_released(void*, std::uint32_t pad, std::uint32_t button) {
    return fake_pad_here(pad) && button == ACKEE_PAD_BUTTON_EAST;
}
float fake_pad_axis(void*, std::uint32_t pad, std::uint32_t axis) {
    if (!fake_pad_here(pad)) {
        return 0.0f;
    }
    switch (axis) {
    case ACKEE_PAD_AXIS_LEFT_X: return 0.6f;
    case ACKEE_PAD_AXIS_LEFT_Y: return 0.8f;
    case ACKEE_PAD_AXIS_RIGHT_TRIGGER: return 0.5f;
    default: return 0.0f;
    }
}
void fake_pad_stick(void*, std::uint32_t pad, std::uint32_t stick, AckeeVec2* out) {
    *out = fake_pad_here(pad) && stick == ACKEE_PAD_STICK_LEFT ? AckeeVec2{0.6f, 0.8f}
                                                                : AckeeVec2{0.0f, 0.0f};
}
std::uint32_t fake_pad_family(void*, std::uint32_t pad) {
    return fake_pad_here(pad) ? ACKEE_PAD_FAMILY_PLAYSTATION : ACKEE_PAD_FAMILY_NONE;
}
bool fake_pad_rumble(void*, std::uint32_t pad, float strong, float weak, float seconds) {
    if (!fake_pad_here(pad)) {
        return false;
    }
    g_pads.strong = strong;
    g_pads.weak = weak;
    g_pads.seconds = seconds;
    ++g_pads.rumbled;
    return true;
}
void fake_pad_set_deadzones(void*, float stick, float trigger) {
    g_pads.stick_deadzone = stick;
    g_pads.trigger_threshold = trigger;
}
std::uint32_t fake_last_input_device(void*) { return ACKEE_INPUT_DEVICE_GAMEPAD; }
void fake_mouse_wheel(void*, AckeeVec2* out) { *out = AckeeVec2{0.0f, -2.0f}; }

// ABI 1.18: a scene with two agent types, "hollow" (0) and "wisp" (1), and an area "water"
// (2). A path from anywhere to anywhere is three points: the start, a ladder link's foot
// (entity 9:1) and the goal, 40 points long when the goal is past x = 100 (to make the SDK
// ask again with room), and partial when the goal's y is below zero.
struct FakeNav {
    std::uint64_t version = 3;
    float water_cost = 1.0f;
    bool water_excluded = false;
    bool ladder_enabled = true;
    AckeeVec3 rebuild_min{};
    AckeeVec3 rebuild_max{};
    std::uint32_t path_calls = 0;
};
FakeNav g_nav;

std::int32_t fake_nav_agent(void*, const char* name, std::size_t length) {
    const std::string_view n(name, length);
    return n == "hollow" ? 0 : n == "wisp" ? 1 : -1;
}
std::uint32_t fake_nav_find_path(void*, std::int32_t agent, const AckeeVec3* from, const AckeeVec3* to,
                                 AckeeNavPoint* out, std::uint32_t capacity, std::uint32_t* count) {
    ++g_nav.path_calls;
    if (agent < 0 || agent > 1) {
        *count = 0;
        return ACKEE_NAV_PATH_NONE;
    }
    const std::uint32_t n = to->x > 100.0f ? 40 : 3;
    *count = n;
    for (std::uint32_t i = 0; i < n && i < capacity; ++i) {
        const float t = static_cast<float>(i) / static_cast<float>(n - 1);
        AckeeNavPoint point{};
        point.position = AckeeVec3{from->x + (to->x - from->x) * t, from->y + (to->y - from->y) * t,
                                   from->z + (to->z - from->z) * t};
        if (i == 0) {
            point.flags |= ACKEE_NAV_POINT_START;
        }
        if (i + 1 == n) {
            point.flags |= ACKEE_NAV_POINT_END;
        }
        if (i == 1) {
            point.flags |= ACKEE_NAV_POINT_LINK | (ACKEE_NAV_LINK_LADDER << ACKEE_NAV_LINK_KIND_SHIFT);
            point.link = AckeeEntity{9, 1};
        }
        out[i] = point;
    }
    return to->y < 0.0f ? ACKEE_NAV_PATH_PARTIAL : ACKEE_NAV_PATH_COMPLETE;
}
bool fake_nav_nearest_point(void*, std::int32_t agent, const AckeeVec3* point, const AckeeVec3*, AckeeVec3* out) {
    if (agent != 0) {
        return false;
    }
    *out = AckeeVec3{point->x, 0.0f, point->z};
    return true;
}
bool fake_nav_random_point(void*, std::int32_t agent, const AckeeVec3* center, float radius, std::uint64_t seed,
                           AckeeVec3* out) {
    if (agent != 0) {
        return false;
    }
    *out = AckeeVec3{center->x + radius * static_cast<float>(seed % 2), 0.0f, center->z};
    return true;
}
bool fake_nav_raycast(void*, std::int32_t agent, const AckeeVec3* from, const AckeeVec3* to, AckeeNavHit* out) {
    if (agent != 0 || to->x < 5.0f) {
        return false;
    }
    *out = AckeeNavHit{AckeeVec3{5.0f, from->y, from->z}, AckeeVec3{-1.0f, 0.0f, 0.0f},
                       (5.0f - from->x) / (to->x - from->x)};
    return true;
}
bool fake_nav_height(void*, std::int32_t agent, const AckeeVec3* point, float* out) {
    if (agent != 0) {
        return false;
    }
    *out = point->y > 2.0f ? 3.0f : 0.0f;
    return true;
}
std::int32_t fake_nav_area(void*, const char* name, std::size_t length) {
    const std::string_view n(name, length);
    return n == "walkable" ? 1 : n == "water" ? 2 : -1;
}
AckeeStatus fake_nav_set_area_cost(void*, std::int32_t agent, std::int32_t area, float cost) {
    if (agent != 0 || area != 2) {
        return ACKEE_ERROR;
    }
    g_nav.water_excluded = cost < 0.0f;
    if (cost >= 0.0f) {
        g_nav.water_cost = cost;
    }
    return ACKEE_OK;
}
AckeeStatus fake_nav_set_link_enabled(void*, AckeeEntity link, bool enabled) {
    if (link.index != 9 || link.generation != 1) {
        return ACKEE_ERROR;
    }
    g_nav.ladder_enabled = enabled;
    return ACKEE_OK;
}
AckeeStatus fake_nav_rebuild(void*, const AckeeVec3* min, const AckeeVec3* max) {
    g_nav.rebuild_min = *min;
    g_nav.rebuild_max = *max;
    ++g_nav.version;
    return ACKEE_OK;
}
std::uint64_t fake_nav_version(void*) { return g_nav.version; }
bool fake_nav_path_stale(void*, std::int32_t agent, const AckeeNavPoint* points, std::uint32_t count,
                         std::uint64_t version) {
    return agent == 0 && points != nullptr && count > 0 && version < g_nav.version;
}
std::size_t fake_input_binding_name(void*,
                                    const char* name,
                                    std::size_t length,
                                    std::uint32_t device,
                                    std::uint32_t index,
                                    char* out,
                                    std::size_t capacity) {
    const std::string_view action(name, length);
    std::string_view binding;
    if (action == "Jump") {
        binding = device == ACKEE_INPUT_DEVICE_GAMEPAD ? "PadSouth" : "Space";
    } else if (action == "Move") {
        binding = device == ACKEE_INPUT_DEVICE_GAMEPAD ? "PadLeftStick" : "KeyW";
    } else if (action == "Long") {
        // Longer than the SDK's first buffer, so that it has to ask again.
        binding = "PadAVeryLongBindingNameThatDoesNotFitInSixtyFourBytesOfBufferAtAll";
    }
    if (index != 0 || binding.empty()) {
        return 0;
    }
    std::memcpy(out, binding.data(), std::min(capacity, binding.size()));
    return binding.size();
}

// ABI 1.14: a character with one animation graph, one rig, one socket, blendshapes, a face and
// a variant. Entity 7 is the character; everything else has none of it, which is how the
// wrappers' "no such component" answers are checked.
struct FakeCharacter {
    std::map<std::string, AckeeValue, std::less<>> parameters;
    std::string graph = "characters/hero.animgraph.ron";
    std::string state = "Idle";
    std::string ik_chain;
    ackee::Vec3 ik_position{};
    bool ik_rotated = false;
    float ik_weight = 0.0f;
    std::string ik_socket;
    AckeeEntity ik_socket_other{};
    std::string look_chain;
    ackee::Vec3 look_target{};
    bool feet = false;
    std::map<std::string, float, std::less<>> morphs;
    std::map<std::string, float, std::less<>> face;
    std::string performance;
    bool performance_looping = false;
    std::string variant;
    // What the last evaluation of the graph fired, as (clip, name) in the order they fired.
    std::vector<std::pair<std::string, std::string>> events{{"Walk", "Footstep"}, {"Walk", "Shout"}};
    // The weather, which belongs to the world rather than to the character: still air to begin
    // with, as an engine nothing has set the wind on reports.
    AckeeVec3 wind{};
    // The text a `Text` parameter points at, kept alive as the engine keeps its own.
    std::string text;
};
FakeCharacter g_character;

bool is_character(AckeeEntity e) { return e.index == 7; }

AckeeStatus fake_animation_set_parameter(void*, AckeeEntity e, const char* name, std::size_t length,
                                         const AckeeValue* value) {
    if (!is_character(e) || value == nullptr) {
        return ACKEE_ERROR;
    }
    const std::string key(name, length);
    if (key == "NoSuchParameter") {
        return ACKEE_ERROR;
    }
    AckeeValue stored = *value;
    if (stored.type_ == ACKEE_PROPERTY_STRING) {
        g_character.text.assign(stored.data.string.data, stored.data.string.length);
        stored.data.string = AckeeStr{g_character.text.data(), g_character.text.size()};
    }
    g_character.parameters[key] = stored;
    return ACKEE_OK;
}
AckeeStatus fake_animation_get_parameter(void*, AckeeEntity e, const char* name, std::size_t length,
                                         AckeeValue* out) {
    if (!is_character(e) || out == nullptr) {
        return ACKEE_ERROR;
    }
    const auto found = g_character.parameters.find(std::string_view(name, length));
    if (found == g_character.parameters.end()) {
        return ACKEE_ERROR;
    }
    *out = found->second;
    return ACKEE_OK;
}
AckeeStatus fake_animation_play_graph(void*, AckeeEntity e, const char* path, std::size_t length) {
    const std::string_view wanted(path, length);
    if (!is_character(e) || wanted == "characters/missing.animgraph.ron") {
        return ACKEE_ERROR;
    }
    g_character.graph.assign(wanted);
    return ACKEE_OK;
}
std::size_t fake_animation_state(void*, AckeeEntity e, const char* machine, std::size_t machine_length, char* out,
                                 std::size_t capacity) {
    if (!is_character(e) || std::string_view(machine, machine_length) != "Locomotion") {
        return 0;
    }
    if (out != nullptr) {
        std::memcpy(out, g_character.state.data(), std::min(capacity, g_character.state.size()));
    }
    return g_character.state.size();
}
AckeeStatus fake_ik_set_target(void*, AckeeEntity e, const char* chain, std::size_t length, const AckeeVec3* position,
                               const AckeeQuat* rotation, float weight) {
    if (!is_character(e) || position == nullptr || std::string_view(chain, length) == "Tail") {
        return ACKEE_ERROR;
    }
    g_character.ik_chain.assign(chain, length);
    g_character.ik_position = ackee::Vec3{position->x, position->y, position->z};
    g_character.ik_rotated = rotation != nullptr;
    g_character.ik_weight = weight;
    return ACKEE_OK;
}
AckeeStatus fake_ik_clear_target(void*, AckeeEntity e, const char* chain, std::size_t length) {
    if (!is_character(e) || std::string_view(chain, length) == "Tail") {
        return ACKEE_ERROR;
    }
    g_character.ik_chain.clear();
    return ACKEE_OK;
}
AckeeStatus fake_ik_set_target_socket(void*, AckeeEntity e, const char* chain, std::size_t chain_length,
                                      AckeeEntity other, const char* socket, std::size_t socket_length, float weight) {
    if (!is_character(e)) {
        return ACKEE_ERROR;
    }
    g_character.ik_chain.assign(chain, chain_length);
    g_character.ik_socket.assign(socket, socket_length);
    g_character.ik_socket_other = other;
    g_character.ik_weight = weight;
    return ACKEE_OK;
}
AckeeStatus fake_look_at(void*, AckeeEntity e, const char* chain, std::size_t length, const AckeeVec3* target,
                         float weight) {
    if (!is_character(e) || target == nullptr) {
        return ACKEE_ERROR;
    }
    g_character.look_chain.assign(chain, length);
    g_character.look_target = ackee::Vec3{target->x, target->y, target->z};
    g_character.ik_weight = weight;
    return ACKEE_OK;
}
AckeeStatus fake_look_at_clear(void*, AckeeEntity e, const char* chain, std::size_t length) {
    if (!is_character(e)) {
        return ACKEE_ERROR;
    }
    if (g_character.look_chain == std::string_view(chain, length)) {
        g_character.look_chain.clear();
    }
    return ACKEE_OK;
}
AckeeStatus fake_foot_placement_set(void*, AckeeEntity e, bool enabled) {
    if (!is_character(e)) {
        return ACKEE_ERROR;
    }
    g_character.feet = enabled;
    return ACKEE_OK;
}
AckeeStatus fake_socket_transform(void*, AckeeEntity e, const char* name, std::size_t length, AckeeVec3* out_position,
                                  AckeeQuat* out_rotation) {
    if (!is_character(e) || std::string_view(name, length) != "RightHand") {
        return ACKEE_ERROR;
    }
    if (out_position != nullptr) {
        *out_position = AckeeVec3{0.3f, 1.2f, 0.1f};
    }
    if (out_rotation != nullptr) {
        *out_rotation = AckeeQuat{0.0f, 0.0f, 0.0f, 1.0f};
    }
    return ACKEE_OK;
}
AckeeStatus fake_morph_set_weight(void*, AckeeEntity e, const char* name, std::size_t length, float weight) {
    const std::string key(name, length);
    if (!is_character(e) || key == "noSuchShape") {
        return ACKEE_ERROR;
    }
    if (weight < 0.0f) {
        g_character.morphs.erase(key);
    } else {
        g_character.morphs[key] = weight;
    }
    return ACKEE_OK;
}
float fake_morph_get_weight(void*, AckeeEntity e, const char* name, std::size_t length) {
    if (!is_character(e)) {
        return 0.0f;
    }
    const auto found = g_character.morphs.find(std::string_view(name, length));
    return found == g_character.morphs.end() ? 0.0f : found->second;
}
AckeeStatus fake_face_set_weight(void*, AckeeEntity e, const char* name, std::size_t length, float weight) {
    const std::string key(name, length);
    if (!is_character(e) || key == "notAnArkitShape") {
        return ACKEE_ERROR;
    }
    if (weight < 0.0f) {
        g_character.face.erase(key);
    } else {
        g_character.face[key] = weight;
    }
    return ACKEE_OK;
}
AckeeStatus fake_face_play_performance(void*, AckeeEntity e, const char* path, std::size_t length, bool looping) {
    if (!is_character(e)) {
        return ACKEE_ERROR;
    }
    g_character.performance.assign(path, length);
    g_character.performance_looping = looping;
    return ACKEE_OK;
}
AckeeStatus fake_face_stop(void*, AckeeEntity e) {
    if (!is_character(e)) {
        return ACKEE_ERROR;
    }
    g_character.performance.clear();
    return ACKEE_OK;
}
AckeeStatus fake_character_set_variant(void*, AckeeEntity e, const char* name, std::size_t length) {
    const std::string wanted(name, length);
    if (!is_character(e) || wanted == "NoSuchVariant") {
        return ACKEE_ERROR;
    }
    g_character.variant = wanted;
    return ACKEE_OK;
}
std::uint32_t fake_animation_event_count(void*, AckeeEntity e) {
    return is_character(e) ? static_cast<std::uint32_t>(g_character.events.size()) : 0;
}
AckeeStatus fake_animation_event(void*, AckeeEntity e, std::uint32_t index, char* clip_out, std::size_t clip_capacity,
                                 char* name_out, std::size_t name_capacity, std::size_t* out_clip_len,
                                 std::size_t* out_name_len) {
    if (!is_character(e) || index >= g_character.events.size()) {
        return ACKEE_ERROR;
    }
    const auto& [clip, name] = g_character.events[index];
    if (clip_out != nullptr) {
        std::memcpy(clip_out, clip.data(), std::min(clip_capacity, clip.size()));
    }
    if (name_out != nullptr) {
        std::memcpy(name_out, name.data(), std::min(name_capacity, name.size()));
    }
    if (out_clip_len != nullptr) {
        *out_clip_len = clip.size();
    }
    if (out_name_len != nullptr) {
        *out_name_len = name.size();
    }
    return ACKEE_OK;
}
AckeeStatus fake_wind_set(void*, const AckeeVec3* wind) {
    if (wind == nullptr || !std::isfinite(wind->x) || !std::isfinite(wind->y) || !std::isfinite(wind->z)) {
        return ACKEE_ERROR;
    }
    g_character.wind = *wind;
    return ACKEE_OK;
}
AckeeStatus fake_wind_get(void*, AckeeVec3* out) {
    if (out == nullptr) {
        return ACKEE_ERROR;
    }
    *out = g_character.wind;
    return ACKEE_OK;
}

// ABI 1.15: a world with weather, a clock with authority, two events of this step and a
// counter of loops, which is all the wrappers can be held to without an engine behind them.
struct FakeWeather {
    bool present = true;
    // This machine may set the weather: a client answers false to every setter, which the
    // `no_authority` case below turns on.
    bool authority = true;
    AckeeWeather state{
        .time_of_day = 18.5f,
        .day_length = 600.0f,
        .latitude = 51.5f,
        .date = 172,
        .cloud_cover = 0.4f,
        .precipitation_kind = ACKEE_PRECIPITATION_RAIN,
        .precipitation_intensity = 0.2f,
        .wetness = 0.1f,
        .snow_cover = 0.0f,
        .fog_density = 0.05f,
        .wind_direction = 90.0f,
        .wind_speed = 6.0f,
        .wind_gustiness = 0.3f,
        .lightning_rate = 0.0f,
        .temperature = 12.0f,
        ._reserved = {},
    };
    float seconds = 0.0f;
    std::string preset;
    float preset_seconds = 0.0f;
    std::vector<AckeeWeatherEvent> events{
        AckeeWeatherEvent{.kind = ACKEE_WEATHER_EVENT_CHANGED, .position = {}, .distance = 0.0f, .tick = 40},
        AckeeWeatherEvent{.kind = ACKEE_WEATHER_EVENT_LIGHTNING,
                          .position = AckeeVec3{300.0f, 0.0f, -400.0f},
                          .distance = 500.0f,
                          .tick = 41},
    };
    std::uint32_t next_handle = 1;
    std::map<std::uint32_t, float> loops;
    std::vector<std::string> started;
    std::vector<std::pair<std::uint32_t, float>> stopped;
};
FakeWeather g_weather;

bool fake_weather_get(void*, AckeeWeather* out) {
    if (out == nullptr || !g_weather.present) {
        return false;
    }
    *out = g_weather.state;
    return true;
}
bool fake_weather_set(void*, const AckeeWeather* targets, float seconds) {
    if (targets == nullptr || !g_weather.present || !g_weather.authority) {
        return false;
    }
    for (const float value : {targets->time_of_day, targets->day_length, targets->latitude,
                              targets->cloud_cover, targets->precipitation_intensity, targets->wetness,
                              targets->snow_cover, targets->fog_density, targets->wind_direction,
                              targets->wind_speed, targets->wind_gustiness, targets->lightning_rate,
                              targets->temperature}) {
        if (!std::isfinite(value)) {
            return false;
        }
    }
    g_weather.state = *targets;
    g_weather.seconds = seconds;
    return true;
}
bool fake_weather_set_preset(void*, const char* name, std::size_t length, float seconds) {
    if (!g_weather.present || !g_weather.authority) {
        return false;
    }
    g_weather.preset.assign(name, length);
    g_weather.preset_seconds = seconds;
    return g_weather.preset != "nonesuch";
}
float fake_time_of_day_get(void*) { return g_weather.present ? g_weather.state.time_of_day : 0.0f; }
bool fake_time_of_day_set(void* host, float hours) {
    if (!g_weather.present || !g_weather.authority || !std::isfinite(hours)) {
        return false;
    }
    (void)host;
    g_weather.state.time_of_day = hours;
    return true;
}
bool fake_sun_direction(void*, AckeeVec3* out) {
    if (out == nullptr || !g_weather.present) {
        return false;
    }
    // Below the horizon at half past six in the evening, which is what the wrapper's `y` is
    // there to be able to say.
    *out = AckeeVec3{0.5f, -0.2f, 0.84f};
    return true;
}
std::uint32_t fake_weather_event_count(void*) {
    return static_cast<std::uint32_t>(g_weather.events.size());
}
bool fake_weather_event(void*, std::uint32_t index, AckeeWeatherEvent* out) {
    if (out == nullptr || index >= g_weather.events.size()) {
        return false;
    }
    *out = g_weather.events[index];
    return true;
}
std::uint32_t fake_sound_play_loop(void*, const char* path, std::size_t length, float volume) {
    g_weather.started.emplace_back(path, length);
    const std::uint32_t handle = g_weather.next_handle++;
    g_weather.loops[handle] = volume;
    return handle;
}
void fake_sound_set_volume(void*, std::uint32_t handle, float volume) {
    if (const auto found = g_weather.loops.find(handle); found != g_weather.loops.end()) {
        found->second = volume;
    }
}
void fake_sound_stop(void*, std::uint32_t handle, float fade_seconds) {
    if (g_weather.loops.erase(handle) != 0) {
        g_weather.stopped.emplace_back(handle, fade_seconds);
    }
}

// ABI 1.19: each bus's reverb as the fake engine last heard it, and who holds it.
struct FakeReverb {
    std::uint32_t bus = 99;
    float mix = -1.0f;
    float feedback = -1.0f;
    float damping = -1.0f;
    float pre_delay = -1.0f;
    float seconds = -1.0f;
    bool cleared = false;
} g_reverb;
AckeeStatus fake_sound_set_reverb(void*, std::uint32_t bus, float mix, float feedback, float damping,
                                  float pre_delay, float seconds) {
    if (bus > ACKEE_BUS_MUSIC) {
        return ACKEE_ERROR;
    }
    g_reverb = FakeReverb{bus, mix, feedback, damping, pre_delay, seconds, false};
    return ACKEE_OK;
}
AckeeStatus fake_sound_clear_reverb(void*, std::uint32_t bus, float seconds) {
    if (bus > ACKEE_BUS_MUSIC) {
        return ACKEE_ERROR;
    }
    g_reverb.bus = bus;
    g_reverb.seconds = seconds;
    g_reverb.cleared = true;
    return ACKEE_OK;
}

// ABI 1.20: one monitor with two display modes, a window on it, and the last request heard.
struct FakeDisplay {
    AckeeWindowMode window{ACKEE_WINDOW_BORDERLESS_FULLSCREEN, 0, 2560, 1440, 144000};
    AckeeWindowMode asked{99, 99, 99, 99, 99};
    std::string name = "DELL U2720Q";
    std::array<AckeeDisplayMode, 2> modes{AckeeDisplayMode{1920, 1080, 60000}, AckeeDisplayMode{2560, 1440, 144000}};
} g_display;
bool fake_window_mode_get(void*, AckeeWindowMode* out) {
    *out = g_display.window;
    return true;
}
bool fake_window_mode_set(void*, const AckeeWindowMode* mode) {
    if (mode->mode > ACKEE_WINDOW_FULLSCREEN || (mode->monitor != ACKEE_MONITOR_CURRENT && mode->monitor > 0)) {
        return false;
    }
    g_display.asked = *mode;
    return true;
}
std::uint32_t fake_monitor_count(void*) { return 1; }
bool fake_monitor_get(void*, std::uint32_t index, AckeeMonitor* out, char* name_out, std::size_t capacity,
                      std::size_t* out_name_len) {
    if (index != 0) {
        return false;
    }
    if (out != nullptr) {
        *out = AckeeMonitor{-2560, 0, 2560, 1440, 144000, 1.5f, ACKEE_MONITOR_PRIMARY | ACKEE_MONITOR_HAS_WINDOW};
    }
    if (name_out != nullptr) {
        g_display.name.copy(name_out, std::min(capacity, g_display.name.size()));
    }
    if (out_name_len != nullptr) {
        *out_name_len = g_display.name.size();
    }
    return true;
}
std::uint32_t fake_display_mode_count(void*, std::uint32_t monitor) {
    return monitor == 0 ? static_cast<std::uint32_t>(g_display.modes.size()) : 0;
}
bool fake_display_mode_get(void*, std::uint32_t monitor, std::uint32_t index, AckeeDisplayMode* out) {
    if (monitor != 0 || index >= g_display.modes.size()) {
        return false;
    }
    *out = g_display.modes[index];
    return true;
}

// ABI 1.21: consent per kind as the host keeps it (-1 not asked), and two reports waiting.
struct FakeConsent {
    std::array<std::int32_t, 2> answers{ACKEE_CONSENT_UNSET, ACKEE_CONSENT_REFUSED};
} g_consent;
std::int32_t fake_consent_get(void*, std::uint32_t kind) {
    return kind < g_consent.answers.size() ? g_consent.answers[kind] : ACKEE_CONSENT_UNSET;
}
bool fake_consent_set(void*, std::uint32_t kind, bool granted) {
    if (kind >= g_consent.answers.size()) {
        return false;
    }
    g_consent.answers[kind] = granted ? ACKEE_CONSENT_GRANTED : ACKEE_CONSENT_REFUSED;
    return true;
}
std::uint32_t fake_crash_reports_pending(void*) { return 2; }

// ABI 1.22: what the positional sound, font, text and debug-line wrappers handed the host.
struct FakeFrontOfHouse {
    std::string sound_path;
    AckeeVec3 sound_position{};
    float sound_volume = 0.0f;
    AckeeSoundSpatial spatial{};
    std::uint32_t attached = 0;
    std::string font_path;
    std::uint32_t text_font = 99;
    float text_width = 0.0f;
    std::string text;
    int clips = 0;
    bool clip_cleared = false;
    bool capture = false;
    std::vector<std::array<float, 6>> lines;
} g_house;
std::uint32_t fake_sound_play_at(void*, const char* path, std::size_t length, const AckeeVec3* position,
                                 float volume, const AckeeSoundSpatial* spatial) {
    g_house.sound_path.assign(path, length);
    g_house.sound_position = *position;
    g_house.sound_volume = volume;
    g_house.spatial = *spatial;
    return 7;
}
AckeeStatus fake_sound_attach(void*, std::uint32_t handle, AckeeEntity entity) {
    g_house.attached = handle;
    return entity.generation != 0 ? ACKEE_OK : ACKEE_ERROR;
}
std::uint32_t fake_ui_font(void*, const char* path, std::size_t length) {
    g_house.font_path.assign(path, length);
    return 3;
}
void fake_ui_text_box(void*, std::uint32_t font, float, float, float, float max_width, const AckeeColor*,
                      std::uint32_t, const char* text, std::size_t length) {
    g_house.text_font = font;
    g_house.text_width = max_width;
    g_house.text.assign(text, length);
}
void fake_ui_measure_text(void*, std::uint32_t, float size, const char*, std::size_t length, float max_width,
                          AckeeVec2* out) {
    // A line per twenty characters' worth of max width, ten units a character.
    const float width = static_cast<float>(length) * 10.0f;
    const float lines = max_width > 0.0f ? std::ceil(width / max_width) : 1.0f;
    *out = AckeeVec2{max_width > 0.0f ? std::min(width, max_width) : width, size * lines};
}
void fake_ui_set_clip(void*, const AckeeRect* rect) {
    ++g_house.clips;
    g_house.clip_cleared = rect == nullptr;
}
std::size_t fake_input_text(void*, char* out, std::size_t capacity) {
    // Longer than the SDK's first buffer, so that it asks again.
    static const std::string typed = std::string(70, 'x') + "\xc3\xa9";
    if (out != nullptr) {
        std::memcpy(out, typed.data(), std::min(capacity, typed.size()));
    }
    return typed.size();
}
void fake_input_text_capture(void*, bool on) { g_house.capture = on; }
std::size_t fake_input_key_label(void*, std::uint32_t key, char* out, std::size_t capacity) {
    const std::string_view label = key == ACKEE_KEY_W ? "Z" : "?";
    if (out != nullptr) {
        std::memcpy(out, label.data(), std::min(capacity, label.size()));
    }
    return label.size();
}
void fake_debug_line(void*, const AckeeVec3* from, const AckeeVec3* to, const AckeeColor*, bool) {
    g_house.lines.push_back({from->x, from->y, from->z, to->x, to->y, to->z});
}

// ABI 1.23: what the clock and preload wrappers handed the host.
struct FakeClock {
    bool paused = false;
    float scale = 1.0f;
    bool networked = false;
    std::vector<std::string> preloaded;
} g_clock;
AckeeStatus fake_time_set_paused(void*, bool paused) {
    if (g_clock.networked) {
        return ACKEE_ERROR;
    }
    g_clock.paused = paused;
    return ACKEE_OK;
}
AckeeStatus fake_time_set_scale(void*, float scale) {
    if (g_clock.networked || !(scale >= 0.0f && scale <= 100.0f)) {
        return ACKEE_ERROR;
    }
    g_clock.scale = scale;
    return ACKEE_OK;
}
float fake_time_real_delta(void*) { return 0.25f; }
bool fake_time_paused(void*) { return g_clock.paused; }
float fake_time_scale(void*) { return g_clock.scale; }
AckeeStatus fake_asset_preload(void*, const char* path, std::size_t length) {
    if (length == 0) {
        return ACKEE_ERROR;
    }
    g_clock.preloaded.emplace_back(path, length);
    return ACKEE_OK;
}
std::uint32_t fake_asset_state(void*, const char* path, std::size_t length) {
    const std::string_view name(path, length);
    if (name == "ready.ron") {
        return ACKEE_ASSET_READY;
    }
    if (name == "broken.ron") {
        return ACKEE_ASSET_FAILED;
    }
    if (name == "loading.ron") {
        return ACKEE_ASSET_LOADING;
    }
    return ACKEE_ASSET_NONE;
}

// ABI 1.24: the character's two feet, `left_leg` (which has toes) and `right_leg` (which has
// not), and what the switches set on them.
struct FakeFoot {
    std::uint32_t features = 0;
    bool toes = false;
};
std::map<std::string, FakeFoot, std::less<>> g_feet{{"left_leg", {0, true}}, {"right_leg", {0, false}}};
AckeeStatus fake_foot_features_set(void*, AckeeEntity e, const char* foot, std::size_t length, std::uint32_t features,
                                   bool enabled) {
    const std::uint32_t known = ACKEE_FOOT_LOCK | ACKEE_FOOT_TOE_ROLL | ACKEE_FOOT_STRIDE_WARP;
    if (!is_character(e) || (features & ~known) != 0) {
        return ACKEE_ERROR;
    }
    std::vector<FakeFoot*> feet;
    if (length == 0) {
        for (auto& [name, state] : g_feet) {
            feet.push_back(&state);
        }
    } else {
        const auto found = g_feet.find(std::string_view(foot, length));
        if (found == g_feet.end()) {
            return ACKEE_ERROR;
        }
        feet.push_back(&found->second);
    }
    if (length != 0 && enabled && (features & ACKEE_FOOT_TOE_ROLL) != 0 && !feet[0]->toes) {
        return ACKEE_ERROR;
    }
    for (FakeFoot* state : feet) {
        std::uint32_t bits = features;
        if (!state->toes) {
            bits &= ~ACKEE_FOOT_TOE_ROLL;
        }
        state->features = enabled ? (state->features | bits) : (state->features & ~bits);
    }
    return ACKEE_OK;
}
AckeeStatus fake_foot_state(void*, AckeeEntity e, const char* foot, std::size_t length, AckeeFootState* out) {
    const auto found = g_feet.find(std::string_view(foot, length));
    if (!is_character(e) || found == g_feet.end() || out == nullptr) {
        return ACKEE_ERROR;
    }
    const bool locked = (found->second.features & ACKEE_FOOT_LOCK) != 0;
    *out = AckeeFootState{locked ? AckeeVec3{1.0f, 0.0f, -2.0f} : AckeeVec3{}, 0.25f, 1.4f, found->second.features,
                          locked};
    return ACKEE_OK;
}

// A component of its own, unregistered: every engine call on `ackee::Component` is
// protected, because only a component's own code has a context to make one with. A derived
// class is how gameplay reaches them and so is how a test does.
struct RenderProbe : ackee::Component {
    bool focus(ackee::Entity e, float metres) { return set_camera_focus(e, metres); }
    bool compensate(ackee::Entity e, float stops) {
        return set_camera_exposure_compensation(e, stops);
    }
    bool write(std::string_view name, const float (&value)[4]) {
        return set_material_parameter(name, value);
    }
    std::array<float, 4> read(std::string_view name) { return material_parameter(name); }
};

struct FrontEndProbe : ackee::Component {
    using ackee::Component::capture_mouse;
    using ackee::Component::clear_setting;
    using ackee::Component::graphics;
    using ackee::Component::load_scene;
    using ackee::Component::mouse_delta;
    using ackee::Component::quit;
    using ackee::Component::reload_scene;
    using ackee::Component::resolution;
    using ackee::Component::save_exists;
    using ackee::Component::save_peek;
    using ackee::Component::set_graphics;
    using ackee::Component::set_resolution;
    using ackee::Component::set_setting;
    using ackee::Component::setting;
};

// ABI 1.24: the per-foot switches.
struct FeetProbe : ackee::Component {
    using ackee::Component::foot_state;
    using ackee::Component::has_foot_features;
    using ackee::Component::set_foot_features;
};

// ABI 1.23: the pause, the time scale and preloading.
struct ClockProbe : ackee::Component {
    using ackee::Component::asset_state;
    using ackee::Component::has_preload;
    using ackee::Component::has_time_control;
    using ackee::Component::paused;
    using ackee::Component::preload;
    using ackee::Component::preload_progress;
    using ackee::Component::real_dt;
    using ackee::Component::set_paused;
    using ackee::Component::set_time_scale;
    using ackee::Component::time_scale;
};

// ABI 1.22: positional sounds, fonts, typed text and debug lines.
struct FrontOfHouseProbe : ackee::Component {
    using ackee::Component::attach_sound;
    using ackee::Component::debug_arrow;
    using ackee::Component::debug_box;
    using ackee::Component::debug_capsule;
    using ackee::Component::debug_line;
    using ackee::Component::debug_sphere;
    using ackee::Component::has_debug_lines;
    using ackee::Component::has_fonts;
    using ackee::Component::has_spatial_sound;
    using ackee::Component::has_text_input;
    using ackee::Component::input_text;
    using ackee::Component::key_label;
    using ackee::Component::play_sound_at;
    using ackee::Component::set_text_capture;
    using ackee::Component::ui_font;
    using ackee::Component::ui_measure_text;
    using ackee::Component::ui_set_clip;
    using ackee::Component::ui_text_box;
};

// ABI 1.21: the consent wrappers.
struct ConsentProbe : ackee::Component {
    using ackee::Component::consent;
    using ackee::Component::crash_reports_pending;
    using ackee::Component::has_consent;
    using ackee::Component::set_consent;
};

// ABI 1.20: the window mode and monitor wrappers.
struct DisplayProbe : ackee::Component {
    using ackee::Component::display_modes;
    using ackee::Component::has_display_modes;
    using ackee::Component::monitors;
    using ackee::Component::set_fullscreen_mode;
    using ackee::Component::set_window_mode;
    using ackee::Component::window_mode;
};

// ABI 1.25: bindings across entities and components by type.
struct BindingsProbe : ackee::Component {
    using ackee::Component::add_component;
    using ackee::Component::bind_event;
    using ackee::Component::entities_with;
    using ackee::Component::has_component;
    using ackee::Component::has_event_bindings;
    using ackee::Component::remove_component;
    using ackee::Component::unbind_event;
};

// ABI 1.26: bus volumes, overlap queries and a character's resize.
struct ShipshapeProbe : ackee::Component {
    using ackee::Component::bus_volume;
    using ackee::Component::has_shipshape;
    using ackee::Component::overlap_box;
    using ackee::Component::overlap_capsule;
    using ackee::Component::overlap_sphere;
    using ackee::Component::resize_character;
    using ackee::Component::set_bus_volume;
};

// ABI 1.19: the bus reverb wrappers.
struct ReverbProbe : ackee::Component {
    using ackee::Component::clear_bus_reverb;
    using ackee::Component::has_bus_reverb;
    using ackee::Component::set_bus_reverb;
};

// ABI 1.18: every navigation wrapper.
// ABI 1.53: a link's ends and the wall clock.
struct LinkAndClockProbe : ackee::Component {
    using ackee::Component::clock;
    using ackee::Component::has_clock;
    using ackee::Component::has_nav_link_ends;
    using ackee::Component::nav_link;
    using ackee::Component::nav_set_link_enabled;
};
// ABI 1.54: touch and the phone as a platform.
struct HandheldProbe : ackee::Component {
    using ackee::Component::gestures;
    using ackee::Component::has_mobile;
    using ackee::Component::haptic;
    using ackee::Component::last_input_device;
    using ackee::Component::lifecycle;
    using ackee::Component::orientation;
    using ackee::Component::permission;
    using ackee::Component::request_permission;
    using ackee::Component::buy_product;
    using ackee::Component::finish_purchase;
    using ackee::Component::next_purchase_event;
    using ackee::Component::request_products;
    using ackee::Component::restore_purchases;
    using ackee::Component::safe_area;
    using ackee::Component::sensor;
    using ackee::Component::set_orientation;
    using ackee::Component::touches;
};
struct ScopeProbe : ackee::Component {
    using ackee::Component::has_scope_view;
    using ackee::Component::set_scope_view;
};
struct WebProbe : ackee::Component {
    using ackee::Component::has_web;
    using ackee::Component::http_poll;
    using ackee::Component::http_request;
    using ackee::Component::net_client_steam_id;
    using ackee::Component::steam_web_ticket_poll;
    using ackee::Component::steam_web_ticket_request;
    using ackee::Component::web_release;
};
struct ThermalProbe : ackee::Component {
    using ackee::Component::has_thermal_view;
    using ackee::Component::set_thermal_view;
};
struct TrianglesProbe : ackee::Component {
    using ackee::Component::has_ui_triangles;
    using ackee::Component::ui_triangles;
};
struct JoinProbe : ackee::Component {
    using ackee::Component::has_net_join;
    using ackee::Component::net_connect;
    using ackee::Component::net_disconnect;
    using ackee::Component::net_issue_token;
    using ackee::Component::net_listen;
    using ackee::Component::net_state;
};
struct TreeProbe : ackee::Component {
    using ackee::Component::has_terrain_trees;
    using ackee::Component::terrain_fell_trees;
    using ackee::Component::terrain_tree_at;
    using ackee::Component::terrain_trees_felled;
};
struct NavProbe : ackee::Component {
    using ackee::Component::has_navigation;
    using ackee::Component::nav_agent;
    using ackee::Component::nav_area;
    using ackee::Component::nav_height;
    using ackee::Component::nav_nearest;
    using ackee::Component::nav_path;
    using ackee::Component::nav_path_stale;
    using ackee::Component::nav_random_point;
    using ackee::Component::nav_raycast;
    using ackee::Component::nav_rebuild;
    using ackee::Component::nav_set_area_cost;
    using ackee::Component::nav_set_link_enabled;
    using ackee::Component::nav_version;
};

// ABI 1.17: every gamepad wrapper.
struct PadProbe : ackee::Component {
    using ackee::Component::binding_names;
    using ackee::Component::has_pads;
    using ackee::Component::last_input_device;
    using ackee::Component::mouse_wheel;
    using ackee::Component::pad_axis;
    using ackee::Component::pad_connected;
    using ackee::Component::pad_count;
    using ackee::Component::pad_down;
    using ackee::Component::pad_family;
    using ackee::Component::pad_pressed;
    using ackee::Component::pad_released;
    using ackee::Component::pad_stick;
    using ackee::Component::rumble;
    using ackee::Component::set_pad_deadzones;
};

// ABI 1.14: every character wrapper, so the fakes above see the arguments the SDK sent.
struct CharacterProbe : ackee::Component {
    using ackee::Component::animation_event_fired;
    using ackee::Component::animation_events;
    using ackee::Component::animation_parameter;
    using ackee::Component::animation_state;
    using ackee::Component::clear_ik_target;
    using ackee::Component::clear_look_at;
    using ackee::Component::has_characters;
    using ackee::Component::ik_target;
    using ackee::Component::ik_target_socket;
    using ackee::Component::look_at;
    using ackee::Component::morph_weight;
    using ackee::Component::play_animation_graph;
    using ackee::Component::play_face_performance;
    using ackee::Component::set_animation_parameter;
    using ackee::Component::set_character_variant;
    using ackee::Component::set_face_weight;
    using ackee::Component::set_foot_placement;
    using ackee::Component::set_morph_weight;
    using ackee::Component::set_wind;
    using ackee::Component::socket_transform;
    using ackee::Component::stop_face;
    using ackee::Component::wind;
};

// ABI 1.15: every weather, clock and loop wrapper, so the fakes see what the SDK sent.
struct WeatherProbe : ackee::Component {
    using ackee::Component::has_weather;
    using ackee::Component::lightning_struck;
    using ackee::Component::play_loop;
    using ackee::Component::set_loop_volume;
    using ackee::Component::set_time_of_day;
    using ackee::Component::set_weather;
    using ackee::Component::set_weather_preset;
    using ackee::Component::stop_loop;
    using ackee::Component::sun_direction;
    using ackee::Component::time_of_day;
    using ackee::Component::weather;
    using ackee::Component::weather_changed;
    using ackee::Component::weather_events;
};

// ABI 1.25: what the binding and component calls were last asked, as the SDK sent it.
struct FakeBindings {
    std::uint32_t source = 0;
    std::uint32_t listener = 0;
    std::string event;
    std::string component;
    std::string function;
    std::uint32_t binds = 0;
    std::uint32_t unbinds = 0;
    std::string added;
    std::string removed;
    std::uint32_t capacity_asked = 0;
} g_bindings;

std::string text_of(AckeeStr s) { return std::string(s.data, s.length); }

AckeeStatus fake_event_bind(void*, AckeeEntity source, AckeeStr event, AckeeEntity listener, AckeeStr component,
                            AckeeStr function) {
    g_bindings.source = source.index;
    g_bindings.listener = listener.index;
    g_bindings.event = text_of(event);
    g_bindings.component = text_of(component);
    g_bindings.function = text_of(function);
    g_bindings.binds += 1;
    return g_bindings.function == "on_opened" ? ACKEE_OK : ACKEE_ERROR;
}

AckeeStatus fake_event_unbind(void*, AckeeEntity, AckeeStr event, AckeeEntity, AckeeStr, AckeeStr) {
    g_bindings.unbinds += 1;
    return text_of(event) == "opened" ? ACKEE_OK : ACKEE_ERROR;
}

bool fake_component_has(void*, AckeeEntity entity, AckeeStr component) {
    return entity.index == 7 && text_of(component) == "game.Door";
}

AckeeStatus fake_component_add(void*, AckeeEntity, AckeeStr component) {
    g_bindings.added = text_of(component);
    return g_bindings.added == "game.Door" ? ACKEE_ERROR : ACKEE_OK;
}

AckeeStatus fake_component_remove(void*, AckeeEntity, AckeeStr component) {
    g_bindings.removed = text_of(component);
    return g_bindings.removed == "game.Door" ? ACKEE_OK : ACKEE_ERROR;
}

// Twenty doors: more than the SDK's first buffer holds, so it asks again with room for all.
std::uint32_t fake_entities_with_component(void*, AckeeStr component, AckeeEntity* out, std::uint32_t capacity) {
    g_bindings.capacity_asked = capacity;
    if (text_of(component) != "game.Door") {
        return 0;
    }
    const std::uint32_t count = 20;
    for (std::uint32_t i = 0; i < count && i < capacity; ++i) {
        out[i] = AckeeEntity{100 + i, 1};
    }
    return count;
}

// ABI 1.26: bus volumes, overlap queries and a character's resize.
struct FakeShipshape {
    std::uint32_t bus = 99;
    float volume = -1.0f;
    AckeeVec3 center{};
    float radius = -1.0f;
    float half_height = -1.0f;
    AckeeVec3 half_extents{};
    std::uint32_t mask = 0;
} g_ship;
AckeeStatus fake_audio_bus_volume_set(void*, std::uint32_t bus, float volume) {
    if (bus > 4) { // the four fixed buses and the fake project's `dialogue`
        return ACKEE_ERROR;
    }
    g_ship.bus = bus;
    g_ship.volume = volume;
    return ACKEE_OK;
}
float fake_audio_bus_volume_get(void*, std::uint32_t bus) { return bus == g_ship.bus ? g_ship.volume : 1.0f; }
std::uint32_t fill_overlaps(AckeeEntity* out, std::uint32_t capacity) {
    const AckeeEntity found[2]{{4, 1}, {9, 2}};
    for (std::uint32_t i = 0; i < 2 && i < capacity; ++i) {
        out[i] = found[i];
    }
    return 2;
}
std::uint32_t fake_overlap_sphere(void*, const AckeeVec3* center, float radius, std::uint32_t mask, AckeeEntity* out,
                                  std::uint32_t capacity) {
    g_ship.center = *center;
    g_ship.radius = radius;
    g_ship.mask = mask;
    return fill_overlaps(out, capacity);
}
std::uint32_t fake_overlap_box(void*, const AckeeVec3* center, const AckeeVec3* half_extents, const AckeeQuat*,
                               std::uint32_t mask, AckeeEntity* out, std::uint32_t capacity) {
    g_ship.center = *center;
    g_ship.half_extents = *half_extents;
    g_ship.mask = mask;
    return fill_overlaps(out, capacity);
}
std::uint32_t fake_overlap_capsule(void*, const AckeeVec3* center, float half_height, float radius, const AckeeQuat*,
                                   std::uint32_t mask, AckeeEntity* out, std::uint32_t capacity) {
    g_ship.center = *center;
    g_ship.half_height = half_height;
    g_ship.radius = radius;
    g_ship.mask = mask;
    return fill_overlaps(out, capacity);
}
bool fake_character_resize(void*, AckeeEntity, float half_height) {
    g_ship.half_height = half_height;
    return half_height <= 0.6f;
}

// ABI 1.27: the mix, sound containers and music.
struct HeardProbe : ackee::Component {
    using ackee::Component::blend_snapshot;
    using ackee::Component::find_bus;
    using ackee::Component::has_heard;
    using ackee::Component::music_stinger;
    using ackee::Component::play_container;
    using ackee::Component::play_container_at;
    using ackee::Component::play_music;
    using ackee::Component::set_bus_filter;
    using ackee::Component::set_bus_volume;
    using ackee::Component::set_music_intensity;
    using ackee::Component::set_sound_filter;
    using ackee::Component::stop_music;
};

struct FakeHeard {
    std::string last;
    std::uint32_t bus = 99;
    float low = -1.0f, high = -1.0f, seconds = -1.0f, weight = -1.0f, volume = -1.0f;
    std::uint32_t sound = 0;
    AckeeVec3 position{};
    std::uint32_t quantize = 99;
    float intensity = -1.0f;
    std::uint32_t next = 40;
} g_heard;
std::int32_t fake_audio_bus_find(void*, const char* name, std::size_t length) {
    const std::string_view n(name, length);
    return n == "music" ? 3 : n == "dialogue" ? 4 : -1;
}
AckeeStatus fake_audio_bus_filter_set(void*, std::uint32_t bus, float low, float high, float seconds) {
    g_heard.bus = bus;
    g_heard.low = low;
    g_heard.high = high;
    g_heard.seconds = seconds;
    return ACKEE_OK;
}
AckeeStatus fake_audio_snapshot_blend(void*, const char* name, std::size_t length, float weight, float seconds) {
    g_heard.last.assign(name, length);
    g_heard.weight = weight;
    g_heard.seconds = seconds;
    return g_heard.last == "underwater" ? ACKEE_OK : ACKEE_ERROR;
}
AckeeStatus fake_sound_filter_set(void*, std::uint32_t sound, float low, float high, float seconds) {
    g_heard.sound = sound;
    g_heard.low = low;
    g_heard.high = high;
    g_heard.seconds = seconds;
    return ACKEE_OK;
}
std::uint32_t fake_sound_container_play(void*, const char* path, std::size_t length, float volume) {
    g_heard.last.assign(path, length);
    g_heard.volume = volume;
    return ++g_heard.next;
}
std::uint32_t fake_sound_container_play_at(void*, const char* path, std::size_t length, const AckeeVec3* at,
                                           float volume) {
    g_heard.last.assign(path, length);
    g_heard.position = *at;
    g_heard.volume = volume;
    return ++g_heard.next;
}
AckeeStatus fake_music_play(void*, const char* path, std::size_t length, std::uint32_t quantize, float fade) {
    g_heard.last.assign(path, length);
    g_heard.quantize = quantize;
    g_heard.seconds = fade;
    return quantize <= ACKEE_QUANTIZE_BAR ? ACKEE_OK : ACKEE_ERROR;
}
AckeeStatus fake_music_stinger(void*, const char* path, std::size_t length, std::uint32_t quantize, float volume) {
    g_heard.last.assign(path, length);
    g_heard.quantize = quantize;
    g_heard.volume = volume;
    return ACKEE_OK;
}
void fake_music_intensity_set(void*, float value, float seconds) {
    g_heard.intensity = value;
    g_heard.seconds = seconds;
}
void fake_music_stop(void*, std::uint32_t quantize, float fade) {
    g_heard.quantize = quantize;
    g_heard.seconds = fade;
}

// ABI 1.28: sequences, property clips and montages.
struct ActionProbe : ackee::Component {
    using ackee::Component::has_action;
    using ackee::Component::jump_montage;
    using ackee::Component::montage_state;
    using ackee::Component::play_montage;
    using ackee::Component::play_property_clip;
    using ackee::Component::play_sequence;
    using ackee::Component::sequence_time;
    using ackee::Component::stop_montage;
    using ackee::Component::stop_property_clip;
    using ackee::Component::stop_sequence;
};

struct FakeAction {
    std::string path, slot, montage, section;
    std::uint32_t playing = 0;
    std::uint64_t entity = 0;
    float seconds = -1.0f;
} g_action;
std::uint32_t fake_sequence_play(void*, const char* path, std::size_t length) {
    g_action.path.assign(path, length);
    if (g_action.path != "cutscenes/intro.sequence.ron") {
        return 0;
    }
    g_action.playing = 5;
    return 5;
}
bool fake_sequence_stop(void*, std::uint32_t handle) {
    const bool was = handle == g_action.playing && handle != 0;
    g_action.playing = 0;
    return was;
}
float fake_sequence_time(void*, std::uint32_t handle) { return handle == g_action.playing ? 1.25f : -1.0f; }
std::uint32_t fake_montage_play(void*, AckeeEntity entity, const char* slot, std::size_t slot_length,
                                const char* montage, std::size_t montage_length, const char* section,
                                std::size_t section_length) {
    g_action.entity = (std::uint64_t{entity.generation} << 32) | entity.index;
    g_action.slot.assign(slot, slot_length);
    g_action.montage.assign(montage, montage_length);
    g_action.section.assign(section, section_length);
    return 9;
}
bool fake_montage_stop(void*, AckeeEntity, const char* slot, std::size_t length, float seconds) {
    g_action.slot.assign(slot, length);
    g_action.seconds = seconds;
    return true;
}
bool fake_montage_jump(void*, AckeeEntity, const char*, std::size_t, const char* section, std::size_t length) {
    g_action.section.assign(section, length);
    return g_action.section == "Finish";
}
std::uint32_t fake_montage_state(void*, AckeeEntity, std::uint32_t id) {
    return id == 9 ? ACKEE_MONTAGE_INTERRUPTED : ACKEE_MONTAGE_UNKNOWN;
}
AckeeStatus fake_property_clip_play(void*, AckeeEntity, const char* path, std::size_t length) {
    g_action.path.assign(path, length);
    return g_action.path.ends_with(".propclip.ron") ? ACKEE_OK : ACKEE_ERROR;
}
bool fake_property_clip_stop(void*, AckeeEntity) { return true; }

// ABI 1.29: additive scenes and scene changes.
struct StreamingProbe : ackee::Component {
    using ackee::Component::add_scene;
    using ackee::Component::added_scene;
    using ackee::Component::change_scene;
    using ackee::Component::has_streaming;
    using ackee::Component::remove_scene;
    using ackee::Component::scene_change_progress;
};

struct FakeStreaming {
    std::string path;
    std::uint32_t added = 0;
    float progress = -1.0f;
} g_streaming;
std::uint32_t fake_scene_add(void*, const char* path, std::size_t length) {
    g_streaming.path.assign(path, length);
    if (g_streaming.path.empty()) {
        return 0;
    }
    g_streaming.added = 3;
    return 3;
}
bool fake_scene_remove(void*, std::uint32_t handle) {
    const bool was = handle != 0 && handle == g_streaming.added;
    g_streaming.added = 0;
    return was;
}
std::uint32_t fake_scene_added_state(void*, std::uint32_t handle) {
    return handle != 0 && handle == g_streaming.added ? ACKEE_SCENE_LOADED : ACKEE_SCENE_NONE;
}
AckeeStatus fake_scene_change(void*, const char* path, std::size_t length) {
    if (length == 0 || g_streaming.progress >= 0.0f) {
        return ACKEE_ERROR;
    }
    g_streaming.path.assign(path, length);
    g_streaming.progress = 0.25f;
    return ACKEE_OK;
}
float fake_scene_change_progress(void*) { return g_streaming.progress; }

// ABI 1.30: platform services, lobbies, the relay and tests.
struct StorefrontProbe : ackee::Component {
    using ackee::Component::achievement_unlocked;
    using ackee::Component::check;
    using ackee::Component::create_lobby;
    using ackee::Component::has_storefront;
    using ackee::Component::host_over_relay;
    using ackee::Component::set_presence;
    using ackee::Component::set_stat;
    using ackee::Component::stat;
    using ackee::Component::submit_score;
    using ackee::Component::take_lobby_invite;
    using ackee::Component::test_fail;
    using ackee::Component::test_pass;
    using ackee::Component::unlock_achievement;
};

struct FakeStorefront {
    std::vector<std::string> calls;
    double kills = 0.0;
    bool has_kills = false;
} g_store;
bool fake_achievement_unlock(void*, const char* id, std::size_t length) {
    g_store.calls.push_back("unlock " + std::string(id, length));
    return std::string_view(id, length) == "first_blood";
}
bool fake_achievement_unlocked(void*, const char* id, std::size_t length) {
    return std::string_view(id, length) == "first_blood";
}
bool fake_stat_set(void*, const char* name, std::size_t length, double value) {
    g_store.calls.push_back("stat " + std::string(name, length));
    g_store.kills = value;
    g_store.has_kills = true;
    return true;
}
bool fake_stat_get(void*, const char*, std::size_t, double* out) {
    *out = g_store.kills;
    return g_store.has_kills;
}
void fake_leaderboard_submit(void*, const char* board, std::size_t length, std::int64_t score) {
    g_store.calls.push_back("score " + std::string(board, length) + " " + std::to_string(score));
}
void fake_presence_set(void*, const char* key, std::size_t key_length, const char* value, std::size_t value_length) {
    g_store.calls.push_back("presence " + std::string(key, key_length) + "=" + std::string(value, value_length));
}
bool fake_overlay_active(void*) { return false; }
std::uint64_t fake_lobby_create(void*, std::uint32_t max_members, bool) { return max_members > 0 ? 77 : 0; }
bool fake_lobby_join(void*, std::uint64_t id) { return id == 77; }
void fake_lobby_leave(void*) {}
bool fake_lobby_invite(void*) { return true; }
std::uint64_t fake_lobby_take_invite(void*) { return 0; }
AckeeStatus fake_net_host_relay(void*) { return ACKEE_OK; }
AckeeStatus fake_net_join_relay(void*) { return ACKEE_ERROR; }
void fake_test_fail(void*, const char* message, std::size_t length) {
    g_store.calls.push_back("fail " + std::string(message, length));
}
void fake_test_pass(void*) { g_store.calls.push_back("pass"); }

// ABI 1.31: blackboards, behaviour trees, perception and queries.
struct AgentsProbe : ackee::Component {
    using ackee::Component::behaviour_task;
    using ackee::Component::blackboard_entity;
    using ackee::Component::blackboard_float;
    using ackee::Component::blackboard_is_set;
    using ackee::Component::blackboard_name;
    using ackee::Component::blackboard_vector;
    using ackee::Component::env_query;
    using ackee::Component::finish_behaviour_task;
    using ackee::Component::has_agents;
    using ackee::Component::perception_sense;
    using ackee::Component::perception_target;
    using ackee::Component::report_noise;
    using ackee::Component::set_blackboard_entity;
    using ackee::Component::set_blackboard_float;
    using ackee::Component::set_blackboard_name;
    using ackee::Component::set_blackboard_vector;
    using ackee::Component::start_behaviour;
};

struct FakeAgents {
    float alarm = 0.0f;
    AckeeVec3 home{};
    AckeeEntity target{};
    std::string mood = "calm";
    std::string tree;
    bool finished = false;
    float loudness = 0.0f;
} g_agents;
bool key_is(const char* key, std::size_t length, std::string_view name) { return std::string_view(key, length) == name; }
bool fake_bb_get_bool(void*, AckeeEntity, const char*, std::size_t, bool*) { return false; }
bool fake_bb_get_int(void*, AckeeEntity, const char*, std::size_t, std::int32_t*) { return false; }
bool fake_bb_get_float(void*, AckeeEntity, const char* key, std::size_t length, float* out) {
    if (!key_is(key, length, "alarm")) {
        return false;
    }
    *out = g_agents.alarm;
    return true;
}
bool fake_bb_get_vector(void*, AckeeEntity, const char* key, std::size_t length, AckeeVec3* out) {
    if (!key_is(key, length, "home")) {
        return false;
    }
    *out = g_agents.home;
    return true;
}
bool fake_bb_get_entity(void*, AckeeEntity, const char* key, std::size_t length, AckeeEntity* out) {
    if (!key_is(key, length, "target")) {
        return false;
    }
    *out = g_agents.target;
    return true;
}
bool fake_bb_get_name(void*, AckeeEntity, const char* key, std::size_t length, char* out, std::size_t capacity,
                      std::size_t* written) {
    if (!key_is(key, length, "mood")) {
        return false;
    }
    if (out != nullptr) {
        std::memcpy(out, g_agents.mood.data(), std::min(capacity, g_agents.mood.size()));
    }
    *written = g_agents.mood.size();
    return true;
}
bool fake_bb_set_bool(void*, AckeeEntity, const char*, std::size_t, bool) { return false; }
bool fake_bb_set_int(void*, AckeeEntity, const char*, std::size_t, std::int32_t) { return false; }
bool fake_bb_set_float(void*, AckeeEntity, const char* key, std::size_t length, float value) {
    if (!key_is(key, length, "alarm")) {
        return false;
    }
    g_agents.alarm = value;
    return true;
}
bool fake_bb_set_vector(void*, AckeeEntity, const char* key, std::size_t length, const AckeeVec3* value) {
    if (!key_is(key, length, "home")) {
        return false;
    }
    g_agents.home = *value;
    return true;
}
bool fake_bb_set_entity(void*, AckeeEntity, const char* key, std::size_t length, AckeeEntity value) {
    if (!key_is(key, length, "target")) {
        return false;
    }
    g_agents.target = value;
    return true;
}
bool fake_bb_set_name(void*, AckeeEntity, const char* key, std::size_t length, const char* value,
                      std::size_t value_length) {
    if (!key_is(key, length, "mood")) {
        return false;
    }
    g_agents.mood.assign(value, value_length);
    return true;
}
bool fake_bb_clear(void*, AckeeEntity, const char*, std::size_t) { return false; }
bool fake_bb_is_set(void*, AckeeEntity, const char* key, std::size_t length) {
    return key_is(key, length, "target") && (g_agents.target.index != 0 || g_agents.target.generation != 0);
}
bool fake_behaviour_start(void*, AckeeEntity, const char* path, std::size_t length) {
    g_agents.tree.assign(path, length);
    return true;
}
bool fake_behaviour_set_running(void*, AckeeEntity, bool) { return true; }
bool fake_behaviour_running(void*, AckeeEntity) { return !g_agents.tree.empty(); }
std::size_t fake_behaviour_task(void*, AckeeEntity, char* out, std::size_t capacity) {
    const std::string_view task = g_agents.finished ? "" : "taunt";
    if (out != nullptr) {
        std::memcpy(out, task.data(), std::min(capacity, task.size()));
    }
    return task.size();
}
bool fake_behaviour_finish_task(void*, AckeeEntity, const char* name, std::size_t length, bool) {
    if (g_agents.finished || std::string_view(name, length) != "taunt") {
        return false;
    }
    g_agents.finished = true;
    return true;
}
void fake_perception_noise(void*, const AckeeVec3*, float loudness, AckeeEntity) { g_agents.loudness = loudness; }
void fake_perception_damage(void*, AckeeEntity, AckeeEntity, float) {}
AckeeEntity fake_perception_target(void*, AckeeEntity) { return g_agents.target; }
std::uint32_t fake_perception_sense(void*, AckeeEntity, AckeeEntity source) {
    return source.index == g_agents.target.index ? ACKEE_SENSE_SIGHT : ACKEE_SENSE_NONE;
}
bool fake_perception_forget(void*, AckeeEntity) { return true; }
bool fake_env_query(void*, AckeeEntity, const char* path, std::size_t length, AckeeQueryItem* out,
                    std::uint32_t capacity, std::uint32_t* count) {
    if (std::string_view(path, length) != "cover.query.ron") {
        return false;
    }
    const AckeeQueryItem items[2]{{{1.0f, 0.0f, 2.0f}, 1.5f}, {{-1.0f, 0.0f, 2.0f}, 0.5f}};
    for (std::uint32_t i = 0; out != nullptr && i < capacity && i < 2; ++i) {
        out[i] = items[i];
    }
    *count = 2;
    return true;
}

// ABI 1.39: 2D.
struct TwoDProbe : ackee::Component {
    using ackee::Component::body2d_impulse;
    using ackee::Component::body2d_velocity;
    using ackee::Component::has_2d;
    using ackee::Component::move_character_2d;
    using ackee::Component::paint_terrain;
    using ackee::Component::play_skeleton_2d;
    using ackee::Component::raycast_2d;
    using ackee::Component::set_body2d_velocity;
    using ackee::Component::set_light_2d;
    using ackee::Component::set_tile;
    using ackee::Component::tile;
};

float g_impulse_x = 0.0f;
std::uint32_t g_tile_set = 0;
std::string g_terrain;
std::string g_clip2d;
float g_light_radius = 0.0f;
float g_velocity_set = 0.0f;
bool fake_body2d_velocity(void*, AckeeEntity, AckeeVec3* out) {
    *out = AckeeVec3{1.5f, -2.0f, 0.25f};
    return true;
}
bool fake_body2d_set_velocity(void*, AckeeEntity, const AckeeVec3* v) {
    g_velocity_set = v->x;
    return true;
}
bool fake_body2d_impulse(void*, AckeeEntity, float x, float) {
    g_impulse_x = x;
    return true;
}
bool fake_raycast_2d(void*, float, float, float, float, float, AckeeEntity, AckeeRayHit* out) {
    *out = AckeeRayHit{AckeeEntity{9, 1}, 3.0f, AckeeVec3{4.0f, 0.0f, 0.0f}, AckeeVec3{0.0f, 1.0f, 0.0f}};
    return true;
}
std::uint32_t fake_character2d_move(void*, AckeeEntity, float, float) {
    return ACKEE_MOVE2D_MOVED | ACKEE_MOVE2D_GROUNDED;
}
std::uint32_t fake_tile_get(void*, AckeeEntity, const char*, std::size_t, std::int32_t x, std::int32_t) {
    return x == 0 ? 46u : ACKEE_NO_TILE;
}
bool fake_tile_set(void*, AckeeEntity, const char*, std::size_t, std::int32_t, std::int32_t, std::uint32_t tile) {
    g_tile_set = tile;
    return true;
}
bool fake_tile_paint_terrain(void*, AckeeEntity, const char*, std::size_t, const char* terrain, std::size_t length,
                             std::int32_t, std::int32_t) {
    g_terrain.assign(terrain, length);
    return true;
}
bool fake_skeleton2d_play(void*, AckeeEntity, const char* clip, std::size_t length) {
    g_clip2d.assign(clip, length);
    return true;
}
bool fake_light2d_set(void*, AckeeEntity, const AckeeVec3*, float, float radius) {
    g_light_radius = radius;
    return true;
}

// ABI 1.50: DLC.
struct DlcProbe : ackee::Component {
    using ackee::Component::dlc_owned;
    using ackee::Component::has_dlc;
    using ackee::Component::open_store;
    using ackee::Component::take_dlc_installed;
};

std::string g_dlc_calls;
std::uint32_t g_dlc_installed = 1002;
bool fake_dlc_owned(void*, std::uint32_t app_id) { return app_id == 1001; }
bool fake_store_open(void*, std::uint32_t app_id, bool add_to_cart) {
    g_dlc_calls += std::format("store {} {};", app_id, add_to_cart ? "cart" : "page");
    return true;
}
std::uint32_t fake_dlc_take_installed(void*) {
    const std::uint32_t app_id = g_dlc_installed;
    g_dlc_installed = 0;
    return app_id;
}

// ABI 1.51: 2D extras.
struct TwoDExtrasProbe : ackee::Component {
    using ackee::Component::has_2d_extras;
    using ackee::Component::set_light_2d_shape;
    using ackee::Component::skeleton2d_events;
};

// Two events, the second's name longer than the SDK's first buffer.
const std::string g_long_event(80, 'x');
float g_light_shape[3] = {};
std::uint32_t fake_skeleton2d_event_count(void*, AckeeEntity) { return 2; }
std::int32_t fake_skeleton2d_event(void*, AckeeEntity, std::uint32_t index, char* name, std::uint32_t name_length,
                                   std::int32_t* kind) {
    const std::string_view text = index == 0 ? std::string_view("step") : std::string_view(g_long_event);
    if (index > 1) {
        return -1;
    }
    if (name != nullptr) {
        std::memcpy(name, text.data(), std::min<std::size_t>(text.size(), name_length));
    }
    if (kind != nullptr) {
        *kind = index == 0 ? ACKEE_SKELETON_EVENT_EVENT : ACKEE_SKELETON_EVENT_SOUND;
    }
    return static_cast<std::int32_t>(text.size());
}
bool fake_light2d_set_shape(void*, AckeeEntity, float height, float softness, float penetration) {
    g_light_shape[0] = height;
    g_light_shape[1] = softness;
    g_light_shape[2] = penetration;
    return height >= 0.0f;
}

// ABI 1.51: weather surfaces and the weather an entity feels.
struct WeatherSurfacesProbe : ackee::Component {
    using ackee::Component::deep_snow_at;
    using ackee::Component::deep_snow_resistance;
    using ackee::Component::has_weather_surfaces;
    using ackee::Component::mud_at;
    using ackee::Component::weather_for;
};

float fake_weather_deep_snow_resistance(void*, AckeeVec3 at) { return at.x * 0.125f; }
float fake_weather_deep_snow_depth(void*, AckeeVec3 at) { return at.z + 0.5f; }
float fake_weather_mud(void*, AckeeVec3 at) { return at.y == 0.0f ? 0.75f : 0.0f; }
bool fake_weather_for(void*, AckeeEntity entity, AckeeWeatherSample* out) {
    if (entity.index != 7) {
        return false;
    }
    *out = AckeeWeatherSample{};
    out->temperature = -20.0f;
    out->kind = ACKEE_PRECIPITATION_SNOW;
    return true;
}

// ABI 1.51: the far field.
struct FarFieldProbe : ackee::Component {
    using ackee::Component::data_layer;
    using ackee::Component::grid_cell;
    using ackee::Component::has_far_field;
    using ackee::Component::set_data_layer;
    using ackee::Component::world_ready_at;
    using ackee::Component::world_streaming_held;
};

std::string g_layer_calls;
bool g_night = false;
bool fake_data_layer_set(void*, AckeeStr name, bool on) {
    const std::string_view layer(name.data, name.length);
    g_layer_calls += std::format("{} {};", layer, on ? "on" : "off");
    if (layer != "night") {
        return false;
    }
    g_night = on;
    return true;
}
std::int32_t fake_data_layer_get(void*, AckeeStr name) {
    return std::string_view(name.data, name.length) == "night" ? (g_night ? 1 : 0) : -1;
}
std::int32_t fake_grid_cell_state(void*, AckeeStr layer, AckeeVec3 at) {
    if (std::string_view(layer.data, layer.length) != "main") {
        return ACKEE_GRID_CELL_NONE;
    }
    return at.x < 100.0f ? ACKEE_GRID_CELL_IN_WORLD : ACKEE_GRID_CELL_LOADING;
}
bool fake_grid_ready_at(void*, AckeeVec3 at) { return at.x < 100.0f; }
bool fake_grid_hold_clock(void*) { return true; }

// ABI 1.51: material parameters on one entity.
struct EntityMaterialsProbe : ackee::Component {
    using ackee::Component::clear_material_parameters;
    using ackee::Component::has_entity_materials;
    using ackee::Component::material_parameter;
    using ackee::Component::set_material_parameter;
};

std::string g_entity_material_name;
float g_entity_material[4] = {};
bool g_entity_material_set = false;
AckeeStatus fake_material_entity_parameter_set(void*, AckeeEntity entity, const char* name, std::size_t length,
                                               const float* value) {
    if (entity.index != 7 || length == 0) {
        return ACKEE_ERROR;
    }
    g_entity_material_name.assign(name, length);
    std::memcpy(g_entity_material, value, sizeof g_entity_material);
    g_entity_material_set = true;
    return ACKEE_OK;
}
AckeeStatus fake_material_entity_parameter_get(void*, AckeeEntity, const char* name, std::size_t length,
                                               float* value) {
    if (!g_entity_material_set || std::string_view(name, length) != g_entity_material_name) {
        return ACKEE_ERROR;
    }
    std::memcpy(value, g_entity_material, sizeof g_entity_material);
    return ACKEE_OK;
}
AckeeStatus fake_material_entity_parameters_clear(void*, AckeeEntity) {
    g_entity_material_set = false;
    return ACKEE_OK;
}

// ABI 1.51: effects' data channels.
struct FxChannelsProbe : ackee::Component {
    using ackee::Component::channel_stats;
    using ackee::Component::has_fx_channels;
    using ackee::Component::write_channel;
};

std::uint64_t g_channel_written = 0;
float g_channel_strength = 0.0f;
std::uint32_t g_channel_struct_size = 0;
bool fake_fx_channel_write(void*, AckeeStr channel, const AckeeChannelEvent* event) {
    if (std::string_view(channel.data, channel.length) != "impacts" || event == nullptr) {
        return false;
    }
    g_channel_struct_size = event->struct_size;
    g_channel_strength = event->strength;
    ++g_channel_written;
    return true;
}
bool fake_fx_channel_stats(void*, AckeeStr channel, std::uint64_t* out) {
    if (std::string_view(channel.data, channel.length) != "impacts") {
        return false;
    }
    out[ACKEE_CHANNEL_WRITTEN] = g_channel_written;
    out[ACKEE_CHANNEL_TAKEN] = 1;
    out[ACKEE_CHANNEL_CULLED] = 2;
    out[ACKEE_CHANNEL_OVER_BUDGET] = 3;
    out[ACKEE_CHANNEL_PARTICLES] = 12;
    return true;
}

// ABI 1.51: text.
struct TextExtrasProbe : ackee::Component {
    using ackee::Component::clipboard;
    using ackee::Component::has_text_extras;
    using ackee::Component::input_composition;
    using ackee::Component::set_clipboard;
    using ackee::Component::set_ime_area;
    using ackee::Component::set_locale;
    using ackee::Component::ui_text_styled;
};

std::optional<AckeeRect> g_ime_area;
int g_ime_calls = 0;
std::string g_clipboard;
std::string g_styled_text;
AckeeTextStyle g_styled{};
std::uint32_t g_styled_align = 0;
std::string g_locale_set;
std::uint32_t fake_input_composition(void*, char* out, std::size_t capacity, std::uint32_t* caret) {
    // Longer than the SDK's first buffer, so that it asks again.
    static const std::string composing = std::string(66, 'k') + "\xE3\x81\xAB";
    if (out != nullptr) {
        std::memcpy(out, composing.data(), std::min(capacity, composing.size()));
    }
    if (caret != nullptr) {
        *caret = 66;
    }
    return static_cast<std::uint32_t>(composing.size());
}
void fake_input_ime_area(void*, const AckeeRect* rect) {
    ++g_ime_calls;
    g_ime_area = rect != nullptr ? std::optional<AckeeRect>(*rect) : std::nullopt;
}
std::size_t fake_clipboard_get(void*, char* out, std::size_t capacity) {
    if (out != nullptr) {
        std::memcpy(out, g_clipboard.data(), std::min(capacity, g_clipboard.size()));
    }
    return g_clipboard.size();
}
void fake_clipboard_set(void*, const char* text, std::size_t length) { g_clipboard.assign(text, length); }
void fake_ui_text_styled(void*, std::uint32_t, float, float, float, float, const AckeeColor*, std::uint32_t align,
                         const char* text, std::size_t length, const AckeeTextStyle* style) {
    g_styled_text.assign(text, length);
    g_styled = *style;
    g_styled_align = align;
}
bool fake_locale_set(void*, const char* locale, std::size_t length) {
    g_locale_set.assign(locale, length);
    return length > 0;
}

// ABI 1.51: online.
struct OnlineProbe : ackee::Component {
    using ackee::Component::has_online_extras;
    using ackee::Component::net_refusal;
    using ackee::Component::request_scores;
    using ackee::Component::scores;
    using ackee::Component::search_lobbies;
};

std::int32_t g_score_range = -9;
std::int32_t g_score_a = 0;
std::int32_t g_score_b = 0;
int g_score_requests = 0;
AckeeLobbyQuery g_lobby_query{};
std::string g_lobby_key;
int g_lobby_searches = 0;
const std::string g_long_player = std::string(70, 'p');
bool fake_leaderboard_request(void*, const char* board, std::size_t length, std::int32_t range, std::int32_t a,
                              std::int32_t b) {
    ++g_score_requests;
    g_score_range = range;
    g_score_a = a;
    g_score_b = b;
    return std::string_view(board, length) == "arena";
}
std::int32_t fake_leaderboard_count(void*, const char* board, std::size_t length) {
    return std::string_view(board, length) == "arena" ? 2 : -1;
}
bool fake_leaderboard_entry(void*, const char*, std::size_t, std::uint32_t index, std::uint32_t* rank,
                            std::int64_t* score, char* name, std::size_t capacity, std::size_t* name_length) {
    if (index > 1) {
        return false;
    }
    const std::string& who = index == 0 ? std::string("carol") : g_long_player;
    if (rank != nullptr) {
        *rank = index + 1;
    }
    if (score != nullptr) {
        *score = index == 0 ? 90 : 70;
    }
    if (name != nullptr) {
        std::memcpy(name, who.data(), std::min(capacity, who.size()));
    }
    if (name_length != nullptr) {
        *name_length = who.size();
    }
    return true;
}
std::int32_t fake_lobby_search(void*, const AckeeLobbyQuery* query) {
    ++g_lobby_searches;
    g_lobby_query = *query;
    g_lobby_key.assign(query->filters[0].key.data, query->filters[0].key.length);
    return 1;
}
std::uint64_t fake_lobby_search_result(void*, std::uint32_t index, std::uint32_t* members, std::uint32_t* max_members) {
    if (index != 0) {
        return 0;
    }
    *members = 2;
    *max_members = 4;
    return 77;
}
std::size_t fake_lobby_search_data(void*, std::uint32_t index, const char* key, std::size_t key_length, char* out,
                                   std::size_t capacity) {
    if (index != 0 || std::string_view(key, key_length) != "name") {
        return 0;
    }
    const std::string_view name = "Alpha";
    if (out != nullptr) {
        std::memcpy(out, name.data(), std::min(capacity, name.size()));
    }
    return name.size();
}
std::size_t fake_net_refusal(void*, char* out, std::size_t capacity) {
    const std::string_view why = "the server is full (4 clients)";
    if (out != nullptr) {
        std::memcpy(out, why.data(), std::min(capacity, why.size()));
    }
    return why.size();
}

// ABI 1.51: instruments.
struct InstrumentsProbe : ackee::Component {
    using ackee::Component::console_print;
    using ackee::Component::cvar_bool;
    using ackee::Component::cvar_generation;
    using ackee::Component::cvar_number;
    using ackee::Component::cvar_text;
    using ackee::Component::has_instruments;
    using ackee::Component::register_console_command;
    using ackee::Component::register_cvar;
    using ackee::Component::set_cvar;
    using ackee::Component::take_console_command;
};

std::string g_cvar_name;
std::string g_cvar_default;
std::string g_cvar_choices;
AckeeCvarDesc g_cvar_desc{};
int g_cvar_registers = 0;
std::string g_cvar_set;
std::string g_command;
std::uint32_t g_command_flags = 0;
std::string g_printed;
// The lines waiting for `give`: one short, one past the SDK's first 64-byte buffer.
std::vector<std::string> g_waiting = {"sword 3", std::string(90, 'x')};
int g_command_calls = 0;
AckeeStatus fake_cvar_register(void*, AckeeStr name, AckeeStr default_value, AckeeStr, AckeeStr choices,
                               const AckeeCvarDesc* desc) {
    ++g_cvar_registers;
    g_cvar_name.assign(name.data, name.length);
    g_cvar_default.assign(default_value.data, default_value.length);
    g_cvar_choices.assign(choices.data, choices.length);
    g_cvar_desc = *desc;
    return ACKEE_OK;
}
bool fake_cvar_get_bool(void*, AckeeStr name) { return std::string_view(name.data, name.length) == "game.god"; }
double fake_cvar_get_number(void*, AckeeStr name) {
    return std::string_view(name.data, name.length) == "game.gravity" ? 9.5 : std::nan("");
}
std::size_t fake_cvar_get_text(void*, AckeeStr name, char* out, std::size_t capacity) {
    if (std::string_view(name.data, name.length) != "game.motd") {
        return 0;
    }
    const std::string text(80, 'm');
    if (out != nullptr) {
        std::memcpy(out, text.data(), std::min(capacity, text.size()));
    }
    return text.size();
}
AckeeStatus fake_cvar_set(void*, AckeeStr name, AckeeStr value) {
    g_cvar_set = std::string(name.data, name.length) + "=" + std::string(value.data, value.length);
    return std::string_view(value.data, value.length) == "bad" ? ACKEE_ERROR : ACKEE_OK;
}
std::uint64_t fake_cvar_generation(void*) { return 41; }
AckeeStatus fake_console_command_register(void*, AckeeStr name, AckeeStr, AckeeStr, std::uint32_t flags) {
    g_command.assign(name.data, name.length);
    g_command_flags = flags;
    return g_command == "help" ? ACKEE_ERROR : ACKEE_OK;
}
std::int64_t fake_console_command_next(void*, AckeeStr name, char* out, std::size_t capacity) {
    ++g_command_calls;
    if (std::string_view(name.data, name.length) != "give" || g_waiting.empty()) {
        return -1;
    }
    const std::string line = g_waiting.front();
    if (capacity < line.size()) {
        return static_cast<std::int64_t>(line.size());
    }
    std::memcpy(out, line.data(), line.size());
    g_waiting.erase(g_waiting.begin());
    return static_cast<std::int64_t>(line.size());
}
void fake_console_print(void*, AckeeStr line) { g_printed.assign(line.data, line.length); }

// ABI 1.51: servers.
struct ServersProbe : ackee::Component {
    using ackee::Component::entity;
    using ackee::Component::has_servers;
    using ackee::Component::net_anti_cheat_violation;
    using ackee::Component::net_flush_dormancy;
    using ackee::Component::net_groups;
    using ackee::Component::net_record_save;
    using ackee::Component::net_record_start;
    using ackee::Component::net_replay_seek;
    using ackee::Component::net_replay_set_speed;
    using ackee::Component::net_replay_start;
    using ackee::Component::net_replay_state;
    using ackee::Component::net_replay_stop;
    using ackee::Component::net_set_client_groups;
    using ackee::Component::net_set_dormant;
    using ackee::Component::net_set_groups;
    using ackee::Component::net_set_spectator;
};

std::uint64_t g_net_groups = 0;
std::string g_net_calls;
std::string g_net_path;
float g_replay_speed = -1.0f;
bool g_replaying = false;
bool fake_net_set_groups(void*, AckeeEntity entity, std::uint64_t groups) {
    g_net_groups = groups;
    return entity.index == 7;
}
std::uint64_t fake_net_groups(void*, AckeeEntity entity) { return entity.index == 7 ? g_net_groups : 0; }
bool fake_net_set_client_groups(void*, std::uint32_t client, std::uint64_t groups) {
    g_net_calls += "client " + std::to_string(client) + " " + std::to_string(groups) + ";";
    return client == 1;
}
bool fake_net_set_dormant(void*, AckeeEntity, bool dormant) {
    g_net_calls += std::string("dormant ") + (dormant ? "true" : "false") + ";";
    return true;
}
bool fake_net_flush_dormancy(void*, AckeeEntity) {
    g_net_calls += "flush;";
    return true;
}
bool fake_net_set_spectator(void*, std::uint32_t client, bool on) {
    g_net_calls += "spectator " + std::to_string(client) + (on ? " true;" : " false;");
    return client == 1;
}
bool fake_net_record_start(void*, std::uint32_t keyframes, std::uint32_t window) {
    g_net_calls += "record " + std::to_string(keyframes) + " " + std::to_string(window) + ";";
    return true;
}
bool fake_net_record_save(void*, const char* path, std::size_t length) {
    g_net_path.assign(path, length);
    return true;
}
bool fake_net_replay_start(void*, const char* path, std::size_t length) {
    g_replaying = std::string_view(path, length) == "replays/a.acknrep";
    return g_replaying;
}
bool fake_net_replay_seek(void*, std::uint64_t tick) { return g_replaying && tick >= 100; }
void fake_net_replay_set_speed(void*, float speed) { g_replay_speed = speed; }
void fake_net_replay_stop(void*) { g_replaying = false; }
bool fake_net_replay_state(void*, AckeeReplayState* out) {
    if (!g_replaying) {
        return false;
    }
    *out = AckeeReplayState{140, 100, 400, 11, false};
    return true;
}
std::size_t fake_net_anti_cheat_violation(void*, char* out, std::size_t capacity) {
    const std::string why = "the client's memory was modified: " + std::string(60, 'x');
    if (out != nullptr) {
        std::memcpy(out, why.data(), std::min(capacity, why.size()));
    }
    return why.size();
}

// ABI 1.51: game rules.
struct GameRulesProbe : ackee::Component {
    using ackee::Component::ability_active;
    using ackee::Component::activate_ability;
    using ackee::Component::add_camera_modifier;
    using ackee::Component::add_score;
    using ackee::Component::cancel_ability;
    using ackee::Component::current_state;
    using ackee::Component::entity;
    using ackee::Component::finish_ability_task;
    using ackee::Component::forget_persisted;
    using ackee::Component::grant_ability;
    using ackee::Component::has_game_rules;
    using ackee::Component::join_match;
    using ackee::Component::load_record;
    using ackee::Component::match_phase;
    using ackee::Component::match_player;
    using ackee::Component::next_ability_cue;
    using ackee::Component::pawn_of;
    using ackee::Component::persist;
    using ackee::Component::persisted;
    using ackee::Component::player_killed;
    using ackee::Component::possess;
    using ackee::Component::remove_camera_modifier;
    using ackee::Component::revoke_ability;
    using ackee::Component::save_record;
    using ackee::Component::send_ability_event;
    using ackee::Component::send_state_event;
    using ackee::Component::set_view_target;
    using ackee::Component::shake_camera;
    using ackee::Component::start_state_machine;
    using ackee::Component::turn_camera_rig;
};

std::string g_rules_calls;
std::string g_machine_state;
int g_cues_left = 0;
std::map<std::string, std::pair<AckeePersistValue, std::string>> g_persisted;
std::vector<AckeeRecordField> g_record_fields;
std::string g_record_text;
const std::string g_long_cue = "Cue.Dash.Start." + std::string(60, 'c');
const std::string g_long_team = "Team " + std::string(70, 't');
std::size_t put_text(char* out, std::size_t capacity, std::string_view text) {
    if (out != nullptr) {
        std::memcpy(out, text.data(), std::min(capacity, text.size()));
    }
    return text.size();
}
bool fake_state_machine_start(void*, AckeeEntity entity, const char* path, std::size_t length) {
    return entity.index == 7 && std::string_view(path, length) == "ai/sentry.states.ron";
}
bool fake_state_machine_send(void*, AckeeEntity, const char* event, std::size_t length) {
    g_machine_state = "after " + std::string(event, length) + std::string(60, '.');
    return true;
}
std::size_t fake_state_machine_state(void*, AckeeEntity, char* out, std::size_t capacity) {
    return put_text(out, capacity, g_machine_state);
}
bool fake_ability_grant(void*, AckeeEntity, const char* path, std::size_t length) {
    return std::string_view(path, length) == "abilities/dash.ability.ron";
}
bool fake_ability_revoke(void*, AckeeEntity, const char*, std::size_t) { return true; }
std::int32_t fake_ability_activate(void*, AckeeEntity, const char*, std::size_t, bool predicted, std::uint64_t* id) {
    if (!predicted) {
        return ACKEE_ABILITY_ON_COOLDOWN;
    }
    if (id != nullptr) {
        *id = 9;
    }
    return ACKEE_ABILITY_OK;
}
bool fake_ability_cancel(void*, AckeeEntity, const char*, std::size_t) { return false; }
bool fake_ability_active(void*, AckeeEntity, const char* path, std::size_t length) {
    return std::string_view(path, length) == "abilities/dash.ability.ron";
}
bool fake_ability_event(void*, AckeeEntity, const char* event, std::size_t length) {
    g_rules_calls += "event " + std::string(event, length) + ";";
    return true;
}
std::uint32_t fake_ability_finish_task(void*, AckeeEntity, const char*, std::size_t, bool succeeded) {
    return succeeded ? 2 : 0;
}
std::int64_t fake_ability_cue_next(void*, AckeeEntity, AckeeCue* out, char* text, std::size_t capacity) {
    if (g_cues_left == 0) {
        return -1;
    }
    const std::string ability = "abilities/dash.ability.ron";
    if (out != nullptr) {
        *out = AckeeCue{3, static_cast<std::uint32_t>(ability.size()), static_cast<std::uint32_t>(g_long_cue.size()), true};
    }
    const std::string both = ability + g_long_cue;
    if (both.size() <= capacity) {
        put_text(text, capacity, both);
        --g_cues_left;
    }
    return static_cast<std::int64_t>(both.size());
}
bool fake_camera_view_target(void*, AckeeEntity camera, AckeeEntity rig, float seconds, std::uint32_t curve) {
    g_rules_calls += "view " + std::to_string(camera.index) + " " + std::to_string(rig.index) + " " +
                     std::to_string(static_cast<int>(seconds * 10.0f)) + " " + std::to_string(curve) + ";";
    return rig.index != 0;
}
bool fake_camera_shake(void*, const AckeeShake* shake, float scale) {
    g_rules_calls += "shake " + std::to_string(shake->struct_size) + " " + std::to_string(shake->seed) + " " +
                     std::to_string(static_cast<int>(shake->position.y * 10.0f)) + " " +
                     std::to_string(static_cast<int>(scale * 10.0f)) + ";";
    return shake->struct_size == sizeof(AckeeShake);
}
std::uint64_t fake_camera_modifier_add(void*, const AckeeCameraModifier* modifier) {
    return modifier->struct_size == sizeof(AckeeCameraModifier) && modifier->fov == 10.0f ? 4 : 0;
}
bool fake_camera_modifier_remove(void*, std::uint64_t id) { return id == 4; }
bool fake_camera_rig_turn(void*, AckeeEntity, float yaw, float pitch) { return yaw == 90.0f && pitch == -10.0f; }
std::uint32_t fake_rules_join(void*, const char* name, std::size_t length) {
    return std::string_view(name, length) == "Ada" ? 0 : ACKEE_RULES_NO_PLAYER;
}
bool fake_rules_player(void*, std::uint32_t player, AckeePlayerState* out, char* name, std::size_t name_capacity,
                       char* team, std::size_t team_capacity) {
    if (player != 0 || out->struct_size != sizeof(AckeePlayerState)) {
        return false;
    }
    out->id = 0;
    out->score = 15;
    out->kills = 3;
    out->deaths = 1;
    out->respawn_in = 0.0f;
    out->name_length = static_cast<std::uint32_t>(put_text(name, name_capacity, "Ada"));
    out->team_length = static_cast<std::uint32_t>(put_text(team, team_capacity, g_long_team));
    out->alive = true;
    out->has_team = true;
    return true;
}
bool fake_rules_score(void*, std::uint32_t player, std::int32_t points) { return player == 0 && points == 5; }
bool fake_rules_killed(void*, std::uint32_t victim, std::int64_t by) {
    g_rules_calls += "killed " + std::to_string(victim) + " by " + std::to_string(by) + ";";
    return true;
}
std::uint32_t fake_rules_phase(void*) { return ACKEE_MATCH_PLAYING; }
bool fake_pawn_possess(void*, std::uint32_t player, AckeeEntity pawn) {
    g_rules_calls += "possess " + std::to_string(player) + " " + std::to_string(pawn.index) + ";";
    return true;
}
AckeeEntity fake_pawn_of(void*, std::uint32_t player) { return player == 0 ? AckeeEntity{7, 3} : AckeeEntity{0, 0}; }
bool fake_persist_set(void*, const char* name, std::size_t length, const AckeePersistValue* value, const char* text,
                      std::size_t text_length) {
    const std::string key(name, length);
    if (value->kind == ACKEE_PERSIST_NONE) {
        return g_persisted.erase(key) == 1;
    }
    g_persisted[key] = {*value, text_length == 0 ? std::string() : std::string(text, text_length)};
    return true;
}
std::int64_t fake_persist_get(void*, const char* name, std::size_t length, AckeePersistValue* out, char* text,
                              std::size_t capacity) {
    const auto found = g_persisted.find(std::string(name, length));
    if (found == g_persisted.end()) {
        return -1;
    }
    if (out != nullptr) {
        *out = found->second.first;
    }
    return static_cast<std::int64_t>(put_text(text, capacity, found->second.second));
}
bool fake_record_save(void*, const char* schema, std::size_t schema_length, const char*, std::size_t,
                      const AckeeRecordField* fields, std::uint32_t count, const char* text, std::size_t text_length) {
    g_record_fields.assign(fields, fields + count);
    g_record_text.assign(text, text_length);
    return std::string_view(schema, schema_length) == "progress.schema.ron";
}
std::int32_t fake_record_load(void*, const char* schema, std::size_t schema_length, const char*, std::size_t,
                              AckeeRecordField* out, std::uint32_t capacity, char* text, std::size_t text_capacity,
                              std::size_t* text_length, std::uint32_t* written_at) {
    if (std::string_view(schema, schema_length) != "progress.schema.ron") {
        return -1;
    }
    for (std::size_t i = 0; i < g_record_fields.size() && i < capacity; ++i) {
        out[i] = g_record_fields[i];
    }
    const std::size_t length = put_text(text, text_capacity, g_record_text);
    if (text_length != nullptr) {
        *text_length = length;
    }
    if (written_at != nullptr) {
        *written_at = 2;
    }
    return static_cast<std::int32_t>(g_record_fields.size());
}

// ABI 1.51: the mix desk.
struct MixDeskProbe : ackee::Component {
    using ackee::Component::control;
    using ackee::Component::entity;
    using ackee::Component::find_audio_curve;
    using ackee::Component::gate_control;
    using ackee::Component::has_mix_desk;
    using ackee::Component::headphones;
    using ackee::Component::play_on_beat;
    using ackee::Component::post_middleware_event;
    using ackee::Component::set_control;
    using ackee::Component::set_headphones;
    using ackee::Component::set_middleware_parameter;
    using ackee::Component::set_sound_shape;
    using ackee::Component::stop_middleware_event;
};

std::string g_mix_calls;
bool g_hrtf = false;
AckeeSoundShape g_shape{};
std::string_view mix_text(AckeeStr text) { return {text.data, text.length}; }
// Six decimals in every standard: C++26's std::to_string writes a float the shortest way
// ("0.5"), where C++20 and C++23 write "0.500000".
std::string mix_number(float value) {
    char text[48];
    std::snprintf(text, sizeof text, "%f", static_cast<double>(value));
    return text;
}
bool fake_audio_control_set(void*, AckeeStr name, float value) {
    g_mix_calls += "set " + std::string(mix_text(name)) + " " + mix_number(value) + ";";
    return mix_text(name) == "duck";
}
bool fake_audio_control_gate(void*, AckeeStr name, bool on) {
    g_mix_calls += "gate " + std::string(mix_text(name)) + (on ? " on;" : " off;");
    return mix_text(name) == "swell";
}
float fake_audio_control_get(void*, AckeeStr name) {
    return mix_text(name) == "duck" ? 0.25f : std::numeric_limits<float>::quiet_NaN();
}
std::uint32_t fake_sound_play_quantized(void*, std::uint32_t bus, AckeeStr path, float, std::uint32_t quantize) {
    g_mix_calls += "beat " + std::to_string(bus) + " " + std::string(mix_text(path)) + " " + std::to_string(quantize) + ";";
    return 41;
}
bool fake_sound_shape_set(void*, std::uint32_t sound, const AckeeSoundShape* shape) {
    if (sound == 0 || shape == nullptr) {
        return false;
    }
    g_shape = *shape;
    return true;
}
std::int32_t fake_audio_curve_find(void*, AckeeStr name) { return mix_text(name) == "muffled" ? 3 : -1; }
void fake_audio_hrtf_set(void*, bool on) { g_hrtf = on; }
bool fake_audio_hrtf_get(void*) { return g_hrtf; }
std::uint32_t fake_audio_middleware_post(void*, AckeeStr event, AckeeEntity entity) {
    g_mix_calls += "post " + std::string(mix_text(event)) + " " + std::to_string(entity.index) + ";";
    return mix_text(event).empty() ? 0 : 5;
}
void fake_audio_middleware_stop(void*, std::uint32_t playing, float) {
    g_mix_calls += "stop " + std::to_string(playing) + ";";
}
void fake_audio_middleware_parameter(void*, AckeeStr name, float, AckeeEntity entity) {
    g_mix_calls += "parameter " + std::string(mix_text(name)) + " " + std::to_string(entity.index) + ";";
}

// ABI 1.51: splines.
struct SplinesProbe : ackee::Component {
    using ackee::Component::has_splines;
    using ackee::Component::spline_at;
    using ackee::Component::spline_length;
    using ackee::Component::spline_nearest;
};

bool fake_spline_sample(void*, AckeeEntity entity, float distance, AckeeSplineFrame* out) {
    if (entity.index != 9) {
        return false;
    }
    *out = AckeeSplineFrame{{distance, 0.0f, 0.0f}, {1.0f, 0.0f, 0.0f}, {0.0f, 0.0f, 1.0f}, {0.0f, 1.0f, 0.0f}};
    return true;
}
float fake_spline_length(void*, AckeeEntity entity) { return entity.index == 9 ? 12.5f : -1.0f; }
float fake_spline_nearest(void*, AckeeEntity entity, AckeeVec3 point) {
    return entity.index == 9 ? point.x * 2.0f : -1.0f;
}

// ABI 1.51: animators.
struct AnimatorsProbe : ackee::Component {
    using ackee::Component::animation_curve;
    using ackee::Component::animation_notify_active;
    using ackee::Component::clear_warp;
    using ackee::Component::has_animators;
    using ackee::Component::has_clip;
    using ackee::Component::link_animation_layer;
    using ackee::Component::motion_match_state;
    using ackee::Component::set_warp_target;
    using ackee::Component::unlink_animation_layer;
};

std::string g_anim_calls;
const std::string g_match_clip = "locomotion/run_to_stop_left_foot_planted_" + std::string(40, 'x');

bool fake_animation_curve(void*, AckeeEntity entity, const char* name, std::size_t length, float* out) {
    if (entity.index != 9 || std::string_view(name, length) != "Glow") {
        return false;
    }
    if (out != nullptr) {
        *out = 0.5f;
    }
    return true;
}
bool fake_animation_notify_active(void*, AckeeEntity entity, const char* state, std::size_t length) {
    return entity.index == 9 && std::string_view(state, length) == "Trail";
}
AckeeStatus fake_animation_link_layer(void*, AckeeEntity entity, const char* layer, std::size_t length) {
    g_anim_calls += "link " + std::string(layer, length) + ";";
    return entity.index == 9 && std::string_view(layer, length) == "Guarded" ? ACKEE_OK : ACKEE_ERROR;
}
AckeeStatus fake_animation_unlink_layer(void*, AckeeEntity entity, const char* layer, std::size_t length) {
    g_anim_calls += "unlink " + std::string(layer, length) + ";";
    return entity.index == 9 && std::string_view(layer, length) == "Guarded" ? ACKEE_OK : ACKEE_ERROR;
}
AckeeStatus fake_animation_warp_target(void*, AckeeEntity entity, const char* name, std::size_t length,
                                       AckeeVec3 position, float seconds) {
    g_anim_calls += std::format("warp {} {} {} {} {};", std::string_view(name, length), position.x, position.y,
                                position.z, seconds);
    return entity.index == 9 && seconds > 0.0f ? ACKEE_OK : ACKEE_ERROR;
}
AckeeStatus fake_animation_clear_warp(void*, AckeeEntity entity, const char* name, std::size_t length) {
    return entity.index == 9 && std::string_view(name, length) == "Vault" ? ACKEE_OK : ACKEE_ERROR;
}
bool fake_animation_match_state(void*, AckeeEntity entity, AckeeMatchState* out, char* clip, std::size_t capacity) {
    if (entity.index != 9) {
        return false;
    }
    g_anim_calls += "match;";
    put_text(clip, capacity, g_match_clip);
    if (out != nullptr) {
        *out = AckeeMatchState{0.25f, 1.5f, static_cast<std::uint32_t>(g_match_clip.size()), true, false};
    }
    return true;
}
bool fake_animation_has_clip(void*, AckeeEntity entity, AckeeStr clip) {
    return entity.index == 9 && std::string_view(clip.data, clip.length) == "Swing";
}

// ABI 1.51: procedural volumes.
struct ProceduralProbe : ackee::Component {
    using ackee::Component::follow_streaming_sources;
    using ackee::Component::has_procedural;
    using ackee::Component::procedural_cells;
    using ackee::Component::procedural_key;
    using ackee::Component::procedural_near;
    using ackee::Component::procedural_remove;
    using ackee::Component::request_procedural_cells;
};

std::string g_procedural_calls;

std::uint32_t fake_procedural_cells(void*, AckeeEntity volume, AckeeProceduralCell* out, std::uint32_t capacity) {
    if (volume.index != 5) {
        return 0;
    }
    for (std::uint32_t i = 0; i < 20 && i < capacity; ++i) {
        out[i] = AckeeProceduralCell{AckeeCellXZ{static_cast<std::int32_t>(i), -static_cast<std::int32_t>(i)}, 100u + i};
    }
    return 20;
}
bool fake_procedural_request_cells(void*, AckeeEntity volume, const AckeeCellXZ* cells, std::uint32_t count) {
    g_procedural_calls += "request";
    for (std::uint32_t i = 0; i < count; ++i) {
        g_procedural_calls += std::format(" {},{}", cells[i].x, cells[i].z);
    }
    g_procedural_calls += ";";
    return volume.index == 5;
}
bool fake_procedural_follow_sources(void*, AckeeEntity volume) {
    g_procedural_calls += "follow;";
    return volume.index == 5;
}
std::uint32_t fake_procedural_instances_near(void*, AckeeEntity volume, AckeeVec3 center, float radius,
                                             AckeeEntity* out, std::uint32_t capacity) {
    if (volume.index != 5 || center.x != 1.0f || radius != 8.0f) {
        return 0;
    }
    for (std::uint32_t i = 0; i < 40 && i < capacity; ++i) {
        out[i] = AckeeEntity{200u + i, 1};
    }
    return 40;
}
std::uint64_t fake_procedural_point_key(void*, AckeeEntity entity) { return entity.index == 6 ? 0xabu : 0u; }
bool fake_procedural_remove(void*, AckeeEntity volume, std::uint64_t key) {
    return volume.index == 5 && key == 0xabu;
}

// ABI 1.51: spawning with values.
struct SpawnWithProbe : ackee::Component {
    using ackee::Component::has_spawn_with;
    using ackee::Component::spawn_prefab_with;
};

std::string g_spawn_calls;

AckeeEntity fake_prefab_spawn_with(void*, const char* path, std::size_t length, const AckeeTransform* transform,
                                   const AckeeStr* fields, std::uint32_t field_count, const AckeeValue* values,
                                   std::uint32_t value_count) {
    if (field_count != value_count || transform == nullptr) {
        return AckeeEntity{};
    }
    g_spawn_calls += std::format("{} at {}:", std::string_view(path, length), transform->translation.x);
    for (std::uint32_t i = 0; i < field_count; ++i) {
        g_spawn_calls += std::format(" {}.{}={}", std::string_view(fields[2 * i].data, fields[2 * i].length),
                                     std::string_view(fields[2 * i + 1].data, fields[2 * i + 1].length),
                                     values[i].type_);
    }
    g_spawn_calls += ";";
    return AckeeEntity{42, 1};
}

// ABI 1.51: cinematics.
struct CinematicsProbe : ackee::Component {
    using ackee::Component::bind_sequence;
    using ackee::Component::cine_camera;
    using ackee::Component::cine_focus_on;
    using ackee::Component::cine_look_at;
    using ackee::Component::has_cinematics;
    using ackee::Component::pause_sequence;
    using ackee::Component::play_shot;
    using ackee::Component::record_take;
    using ackee::Component::screen_fade;
    using ackee::Component::seek_sequence;
    using ackee::Component::set_cine_camera;
    using ackee::Component::stop_take;
};

std::string g_cine_calls;

bool fake_sequence_pause(void*, std::uint32_t handle, bool paused) {
    g_cine_calls += std::format("pause {} {};", handle, paused);
    return handle == 3;
}
bool fake_sequence_seek(void*, std::uint32_t handle, float seconds) {
    g_cine_calls += std::format("seek {} {};", handle, seconds);
    return handle == 3 && seconds >= 0.0f;
}
bool fake_sequence_bind(void*, std::uint32_t handle, AckeeStr path, AckeeEntity entity) {
    g_cine_calls += std::format("bind {} {} {};", handle, std::string_view(path.data, path.length), entity.index);
    return handle == 3 && std::string_view(path.data, path.length) == "Hero";
}
std::uint32_t fake_sequence_play_shot(void*, AckeeStr path, AckeeStr shot) {
    g_cine_calls += std::format("shot {} {};", std::string_view(path.data, path.length),
                                std::string_view(shot.data, shot.length));
    return std::string_view(shot.data, shot.length) == "close" ? 4u : 0u;
}
float fake_sequence_fade(void*) { return 0.25f; }
bool fake_cine_camera_set(void*, AckeeEntity camera, std::uint32_t control, float value) {
    g_cine_calls += std::format("set {} {} {};", camera.index, control, value);
    return camera.index == 8;
}
float fake_cine_camera_get(void*, AckeeEntity camera, std::uint32_t control) {
    return camera.index == 8 ? static_cast<float>(control) + 0.5f : std::numeric_limits<float>::quiet_NaN();
}
bool fake_cine_camera_look_at(void*, AckeeEntity camera, AckeeStr target, float lag) {
    g_cine_calls += std::format("look {} {} {};", camera.index, std::string_view(target.data, target.length), lag);
    return camera.index == 8;
}
bool fake_cine_camera_focus_on(void*, AckeeEntity camera, AckeeStr target, float offset, float lag) {
    g_cine_calls += std::format("focus {} {} {} {};", camera.index, std::string_view(target.data, target.length),
                                offset, lag);
    return camera.index == 8;
}
bool fake_take_record_start(void*, const AckeeStr* targets, std::size_t count) {
    g_cine_calls += "record";
    for (std::size_t i = 0; i < count; ++i) {
        g_cine_calls += std::format(" {}", std::string_view(targets[i].data, targets[i].length));
    }
    g_cine_calls += ";";
    return true;
}
bool fake_take_record_stop(void*, AckeeStr path) {
    g_cine_calls += std::format("stop {};", std::string_view(path.data, path.length));
    return std::string_view(path.data, path.length).ends_with(".sequence.ron");
}

// ABI 1.51: the UI designer.
struct UiDesignerProbe : ackee::Component {
    using ackee::Component::asset_generation;
    using ackee::Component::close_layout;
    using ackee::Component::draw_layout;
    using ackee::Component::draw_screens;
    using ackee::Component::go_to_layout_state;
    using ackee::Component::has_ui_designer;
    using ackee::Component::layout_fired;
    using ackee::Component::layout_number;
    using ackee::Component::layout_text;
    using ackee::Component::open_layout;
    using ackee::Component::play_layout_animation;
    using ackee::Component::pop_screen;
    using ackee::Component::push_screen;
    using ackee::Component::read_asset_text;
    using ackee::Component::set_layout_bool;
    using ackee::Component::set_layout_number;
    using ackee::Component::set_layout_text;
    using ackee::Component::set_layout_theme;
    using ackee::Component::top_screen;
};

std::string g_ui_calls;
// The fake assets: one layout, longer than the SDK's first 4096-byte buffer, and its generation.
std::string g_layout_text;
std::uint64_t g_layout_generation = 1;
const std::string g_long_screen(80, 's');

std::size_t fake_asset_read_text(void*, const char* path, std::size_t length, char* out, std::size_t capacity) {
    g_ui_calls += std::format("read {} {};", std::string_view(path, length), capacity);
    if (std::string_view(path, length) != "ui/hud.ui.ron") {
        return ACKEE_ASSET_MISSING;
    }
    if (out != nullptr) {
        std::memcpy(out, g_layout_text.data(), std::min(capacity, g_layout_text.size()));
    }
    return g_layout_text.size();
}
std::uint64_t fake_asset_generation(void*, const char* path, std::size_t length) {
    return std::string_view(path, length) == "ui/hud.ui.ron" ? g_layout_generation : 0;
}
std::uint32_t fake_ui_layout_open(void*, const char* path, std::size_t length) {
    g_ui_calls += std::format("open {};", std::string_view(path, length));
    return std::string_view(path, length) == "ui/hud.ui.ron" ? 5u : 0u;
}
bool fake_ui_layout_close(void*, std::uint32_t ui) {
    g_ui_calls += std::format("close {};", ui);
    return ui == 5;
}
bool fake_ui_layout_set_number(void*, std::uint32_t ui, AckeeStr name, double value) {
    g_ui_calls += std::format("number {} {} {};", ui, std::string_view(name.data, name.length), value);
    return ui == 5 && name.length != 0;
}
bool fake_ui_layout_set_text(void*, std::uint32_t ui, AckeeStr name, AckeeStr value) {
    g_ui_calls += std::format("text {} {} {};", ui, std::string_view(name.data, name.length),
                              std::string_view(value.data, value.length));
    return ui == 5;
}
bool fake_ui_layout_set_bool(void*, std::uint32_t ui, AckeeStr name, bool value) {
    g_ui_calls += std::format("bool {} {} {};", ui, std::string_view(name.data, name.length), value);
    return ui == 5;
}
double fake_ui_layout_get_number(void*, std::uint32_t ui, AckeeStr) {
    return ui == 5 ? 120.0 : std::numeric_limits<double>::quiet_NaN();
}
std::size_t fake_ui_layout_get_text(void*, std::uint32_t ui, AckeeStr, char* out, std::size_t capacity) {
    if (ui != 5) {
        return 0;
    }
    if (out != nullptr) {
        std::memcpy(out, g_long_screen.data(), std::min(capacity, g_long_screen.size()));
    }
    return g_long_screen.size();
}
bool fake_ui_layout_set_theme(void*, std::uint32_t ui, AckeeStr theme) {
    g_ui_calls += std::format("theme {} {};", ui, std::string_view(theme.data, theme.length));
    return ui == 5;
}
bool fake_ui_layout_play(void*, std::uint32_t ui, AckeeStr animation) {
    g_ui_calls += std::format("play {} {};", ui, std::string_view(animation.data, animation.length));
    return ui == 5 && std::string_view(animation.data, animation.length) == "in";
}
bool fake_ui_layout_go_to(void*, std::uint32_t ui, AckeeStr state) {
    g_ui_calls += std::format("go {} {};", ui, std::string_view(state.data, state.length));
    return ui == 5 && std::string_view(state.data, state.length) == "open";
}
bool fake_ui_layout_draw(void*, std::uint32_t ui) {
    g_ui_calls += std::format("draw {};", ui);
    return ui == 5;
}
bool fake_ui_layout_fired(void*, std::uint32_t ui, AckeeStr id) {
    return ui == 5 && std::string_view(id.data, id.length) == "play";
}
bool fake_ui_screen_push(void*, std::uint32_t ui, AckeeStr name) {
    g_ui_calls += std::format("push {} {};", ui, std::string_view(name.data, name.length));
    return ui == 5;
}
bool fake_ui_screen_pop(void*) {
    g_ui_calls += "pop;";
    return true;
}
std::size_t fake_ui_screen_top(void*, char* out, std::size_t capacity) {
    if (out != nullptr) {
        std::memcpy(out, g_long_screen.data(), std::min(capacity, g_long_screen.size()));
    }
    return g_long_screen.size();
}
bool fake_ui_screens_draw(void*) {
    g_ui_calls += "screens;";
    return true;
}

// ABI 1.51: low latency.
struct LowLatencyProbe : ackee::Component {
    using ackee::Component::has_low_latency;
    using ackee::Component::latency_report;
    using ackee::Component::low_latency;
    using ackee::Component::low_latency_reason;
    using ackee::Component::low_latency_technology;
    using ackee::Component::set_low_latency;
};

// The fake window: its technology, the mode asked for, the newest frame presented (0 before the
// first) and how many frames its driver has timed. The reason is longer than the SDK's first
// 64-byte buffer.
std::uint32_t g_latency_technology = ACKEE_LATENCY_TECH_NONE;
std::uint32_t g_latency_mode = ACKEE_LOW_LATENCY_OFF;
std::uint64_t g_latency_frame = 0;
std::uint32_t g_latency_driver_frames = 0;
const std::string g_latency_reason =
    "the GPU is not an NVIDIA GPU, and its driver has no low latency mode the engine drives";

std::uint32_t fake_low_latency_technology(void*) { return g_latency_technology; }
std::size_t fake_low_latency_reason(void*, char* out, std::size_t capacity) {
    if (g_latency_technology != ACKEE_LATENCY_TECH_NONE) {
        return 0;
    }
    if (out != nullptr) {
        std::memcpy(out, g_latency_reason.data(), std::min(capacity, g_latency_reason.size()));
    }
    return g_latency_reason.size();
}
bool fake_low_latency_set(void*, std::uint32_t mode) {
    if (mode > ACKEE_LOW_LATENCY_BOOST) {
        return false;
    }
    g_latency_mode = mode;
    return true;
}
std::uint32_t fake_low_latency_get(void*) { return g_latency_mode; }
// As the host: a struct smaller than the first version's is refused, and a false answer leaves
// nothing in it but its size.
bool fake_latency_report(void*, AckeeLatencyReport* out) {
    if (out == nullptr || out->struct_size < sizeof(AckeeLatencyReport)) {
        return false;
    }
    const std::uint32_t size = out->struct_size;
    *out = AckeeLatencyReport{};
    out->struct_size = size;
    if (g_latency_frame == 0) {
        return false;
    }
    out->frame = g_latency_frame;
    out->input_to_present_ms = 21.5f;
    out->driver_frames = g_latency_driver_frames;
    if (g_latency_driver_frames != 0) {
        out->driver_total_ms = 10.0f;
        out->driver_game_ms = 5.5f;
        out->driver_render_ms = 7.75f;
        out->simulation_ms = 2.0f;
        out->render_submit_ms = 3.0f;
        out->present_ms = 0.5f;
        out->driver_ms = 3.5f;
        out->os_render_queue_ms = 3.75f;
        out->gpu_render_ms = 7.25f;
    }
    return true;
}

// ABI 1.49: what the phases since 1.44 left for a call.
struct FollowUpsProbe : ackee::Component {
    using ackee::Component::clear_impostor;
    using ackee::Component::crowd_bands;
    using ackee::Component::delete_save;
    using ackee::Component::has_accessible;
    using ackee::Component::has_crowd_bands;
    using ackee::Component::has_eq;
    using ackee::Component::has_host_migration;
    using ackee::Component::has_impostors;
    using ackee::Component::has_input_bindings;
    using ackee::Component::has_lens_drops;
    using ackee::Component::has_particle_state;
    using ackee::Component::has_save_delete;
    using ackee::Component::has_services_reason;
    using ackee::Component::has_sky_night;
    using ackee::Component::input_bindings;
    using ackee::Component::lens_drops;
    using ackee::Component::net_host_migration;
    using ackee::Component::net_set_host_migration;
    using ackee::Component::particle_count;
    using ackee::Component::particle_state_hash;
    using ackee::Component::platform_services_reason;
    using ackee::Component::set_bus_eq;
    using ackee::Component::set_crowd_bands;
    using ackee::Component::set_impostor;
    using ackee::Component::set_input_bindings;
    using ackee::Component::set_lens_drops;
    using ackee::Component::set_sound_eq;
    using ackee::Component::set_world_canvas_depth_test;
    using ackee::Component::sky_image_weight;
    using ackee::Component::sky_night;
    using ackee::Component::ui_accessible;
};

std::string g_follow_up_calls;
bool g_host_migration = false;
bool g_lens_drops = true;
std::vector<AckeeBinding> g_input_bindings{AckeeBinding{ACKEE_BINDING_KEY, ACKEE_KEY_W, 0, 0.0f},
                                     AckeeBinding{ACKEE_BINDING_PAD_AXIS, ACKEE_PAD_AXIS_LEFT_Y, ACKEE_AXIS_POSITIVE, 0.5f}};
bool fake_net_set_host_migration(void*, bool on) {
    g_host_migration = on;
    return on;
}
bool fake_net_host_migration(void*) { return g_host_migration; }
std::size_t fake_platform_services_reason(void*, char* out, std::size_t capacity) {
    const std::string_view reason = "the game has no Steam app id";
    std::memcpy(out, reason.data(), std::min(capacity, reason.size()));
    return reason.size();
}
bool fake_save_delete(void*, const char* slot, std::size_t length) {
    g_follow_up_calls += std::format("delete {};", std::string_view(slot, length));
    return std::string_view(slot, length) == "slot1";
}
void fake_sky_image_weight(void*, float weight) { g_follow_up_calls += std::format("image {};", weight); }
void fake_sky_night_set(void*, float milky_way, bool moon_phase) {
    g_follow_up_calls += std::format("night {} {};", milky_way, moon_phase);
}
AckeeStatus fake_audio_bus_eq_set(void*, std::uint32_t bus, std::uint32_t band, float freq, float gain, float q,
                                  float seconds) {
    g_follow_up_calls += std::format("bus eq {} {} {} {} {} {};", bus, band, freq, gain, q, seconds);
    return band <= ACKEE_EQ_HIGH_SHELF ? ACKEE_OK : ACKEE_ERROR;
}
AckeeStatus fake_sound_eq_set(void*, std::uint32_t sound, std::uint32_t band, float freq, float gain, float q,
                              float seconds) {
    g_follow_up_calls += std::format("sound eq {} {} {} {} {} {};", sound, band, freq, gain, q, seconds);
    return sound != 0 ? ACKEE_OK : ACKEE_ERROR;
}
void fake_weather_lens_drops_set(void*, bool enabled) { g_lens_drops = enabled; }
bool fake_weather_lens_drops_get(void*) { return g_lens_drops; }
std::uint32_t fake_input_bindings_get(void*, const char*, std::size_t, const char* action, std::size_t action_length,
                                      AckeeBinding* out, std::uint32_t capacity) {
    if (std::string_view(action, action_length) != "forward") {
        return 0;
    }
    for (std::uint32_t i = 0; i < capacity && i < g_input_bindings.size(); ++i) {
        out[i] = g_input_bindings[i];
    }
    return static_cast<std::uint32_t>(g_input_bindings.size());
}
bool fake_input_bindings_set(void*, const char* context, std::size_t context_length, const char* action,
                             std::size_t action_length, const AckeeBinding* bindings, std::uint32_t count) {
    g_follow_up_calls += std::format("bind {}/{}", std::string_view(context, context_length),
                                     std::string_view(action, action_length));
    for (std::uint32_t i = 0; i < count; ++i) {
        g_follow_up_calls +=
            std::format(" {}:{}:{}:{}", bindings[i].kind, bindings[i].code, bindings[i].direction, bindings[i].threshold);
    }
    g_follow_up_calls += ";";
    return std::string_view(action, action_length) == "forward";
}
void fake_ui_accessible(void*, std::uint32_t role, const char* label, std::size_t length, bool focused) {
    g_follow_up_calls += std::format("widget {} {} {};", role, std::string_view(label, length), focused);
}
bool fake_ui_world_canvas_depth_test(void*, AckeeEntity e, bool depth_test) {
    g_follow_up_calls += std::format("depth {} {};", e.index, depth_test);
    return e.index == 9;
}
bool fake_crowd_bands_set(void*, AckeeEntity e, const AckeeCrowdBands* bands) {
    g_follow_up_calls +=
        std::format("bands {} {} {} {};", e.index, bands->near_distance, bands->mid_distance, bands->cull_distance);
    return e.index == 9;
}
bool fake_crowd_bands_get(void*, AckeeEntity e, AckeeCrowdBands* out) {
    if (e.index != 9) {
        return false;
    }
    *out = AckeeCrowdBands{20.0f, 50.0f, 300.0f};
    return true;
}
bool fake_impostor_set(void*, AckeeEntity e, const AckeeImpostor* impostor) {
    g_follow_up_calls += std::format("impostor {} {} {} {} {} {} {};", e.index, impostor->distance, impostor->fade,
                                     impostor->frames, impostor->resolution, impostor->hemisphere, impostor->shadows);
    return e.index == 9;
}
bool fake_impostor_clear(void*, AckeeEntity e) { return e.index == 9; }
std::uint32_t fake_particle_count(void*, AckeeEntity e) { return e.index == 9 ? 42 : 0; }
std::uint64_t fake_particle_state_hash(void*, AckeeEntity e) { return e.index == 9 ? 0x1234'5678'9abc'def0ull : 0; }

// ABI 1.48: crowd agents.
struct CrowdAgentsProbe : ackee::Component {
    using ackee::Component::add_crowd_agent;
    using ackee::Component::crowd_agent;
    using ackee::Component::crowd_agent_count;
    using ackee::Component::crowd_arrived_count;
    using ackee::Component::has_crowd_agents;
    using ackee::Component::remove_crowd_agent;
    using ackee::Component::set_crowd_agent_goal;
};

std::string g_crowd_agent_calls;
std::uint32_t fake_crowd_agent_count(void*, AckeeEntity e) { return e.index == 9 ? 30 : 0; }
std::uint32_t fake_crowd_arrived_count(void*, AckeeEntity e) { return e.index == 9 ? 4 : 0; }
std::uint32_t fake_crowd_agent_add(void*, AckeeEntity e, const AckeeVec3* position, const AckeeVec3* goal) {
    g_crowd_agent_calls += std::format("add {} {} {} {} {};", e.index, position->x, position->z, goal->x, goal->z);
    return e.index == 9 ? 30 : ACKEE_NO_CROWD_AGENT;
}
bool fake_crowd_agent_remove(void*, AckeeEntity e, std::uint32_t agent) {
    g_crowd_agent_calls += std::format("remove {} {};", e.index, agent);
    return e.index == 9 && agent < 30;
}
bool fake_crowd_agent_set_goal(void*, AckeeEntity e, std::uint32_t agent, const AckeeVec3* goal) {
    g_crowd_agent_calls += std::format("goal {} {} {} {};", e.index, agent, goal->x, goal->z);
    return e.index == 9 && agent < 30;
}
bool fake_crowd_agent(void*, AckeeEntity e, std::uint32_t agent, AckeeCrowdAgent* out) {
    if (e.index != 9 || agent >= 30) {
        return false;
    }
    *out = AckeeCrowdAgent{AckeeVec3{1.0f, 0.0f, 2.0f}, AckeeVec3{0.5f, 0.0f, -0.5f}, AckeeVec3{20.0f, 0.0f, 10.0f},
                           agent == 3 ? 1u : 0u, 2};
    return true;
}

// ABI 1.47: required components and observers.
struct ReactivityProbe : ackee::Component {
    using ackee::Component::has_reactivity;
    using ackee::Component::observe;
    using ackee::Component::require_component;
    using ackee::Component::stop_observing;
    using ackee::Component::trigger_event;
};

std::string g_reactivity_calls;
bool fake_component_require(void*, const char* component, std::size_t component_length, const char* required,
                            std::size_t required_length) {
    const std::string_view wanted(component, component_length);
    const std::string_view needed(required, required_length);
    g_reactivity_calls += std::format("require {} {};", wanted, needed);
    return wanted != needed && needed != "Nothing";
}
std::uint32_t fake_observer_add(void*, AckeeEntity observer, const char* component, std::size_t component_length,
                                const char* function, std::size_t function_length, std::uint32_t kind,
                                const char* subject, std::size_t subject_length) {
    const std::string_view watched(subject, subject_length);
    g_reactivity_calls += std::format("observe {} {} {} {} {};", observer.index,
                                      std::string_view(component, component_length),
                                      std::string_view(function, function_length), kind, watched);
    return observer.index == 7 && watched != "Nothing" ? 40 + kind : 0;
}
bool fake_observer_remove(void*, std::uint32_t id) {
    g_reactivity_calls += std::format("stop {};", id);
    return id == 41;
}
bool fake_event_trigger(void*, AckeeEntity e, const char* event, std::size_t length) {
    g_reactivity_calls += std::format("trigger {} {};", e.index, std::string_view(event, length));
    return e.index == 6 && length != 0;
}

// ABI 1.46: full-body IK.
struct FullBodyProbe : ackee::Component {
    using ackee::Component::clear_effector;
    using ackee::Component::effector_error;
    using ackee::Component::has_full_body;
    using ackee::Component::pin_effector;
    using ackee::Component::set_effector;
    using ackee::Component::set_ik_body;
    using ackee::Component::set_ik_joint;
};

std::string g_full_body_calls;
bool fake_fbik_set_effector(void*, AckeeEntity e, const char* effector, std::size_t length, const AckeeVec3* position,
                            const AckeeQuat* rotation, float weight) {
    g_full_body_calls += std::format("set {} {} {} {};", std::string_view(effector, length), position->y,
                                     rotation != nullptr, weight);
    return e.index == 6 && std::string_view(effector, length) != "tail";
}
bool fake_fbik_pin_effector(void*, AckeeEntity e, const char* effector, std::size_t length, float weight) {
    g_full_body_calls += std::format("pin {} {};", std::string_view(effector, length), weight);
    return e.index == 6;
}
bool fake_fbik_clear_effector(void*, AckeeEntity e, const char* effector, std::size_t length) {
    g_full_body_calls += std::format("clear {};", std::string_view(effector, length));
    return e.index == 6;
}
bool fake_fbik_set_joint(void*, AckeeEntity e, const char* joint, std::size_t length, float stiffness,
                         float max_degrees) {
    g_full_body_calls += std::format("joint {} {} {};", std::string_view(joint, length), stiffness, max_degrees);
    return e.index == 6 && std::string_view(joint, length) == "spine";
}
bool fake_fbik_set_body(void*, AckeeEntity e, float body_pull, float lean) {
    g_full_body_calls += std::format("body {} {};", body_pull, lean);
    return e.index == 6;
}
bool fake_fbik_effector_error(void*, AckeeEntity e, const char* effector, std::size_t length, float* out) {
    if (e.index != 6 || std::string_view(effector, length) != "left_hand") {
        return false;
    }
    *out = 0.125f;
    return true;
}

// ABI 1.45: synths.
struct SynthProbe : ackee::Component {
    using ackee::Component::fire_synth_trigger;
    using ackee::Component::has_synths;
    using ackee::Component::play_synth;
    using ackee::Component::play_synth_at;
    using ackee::Component::set_synth_parameter;
    using ackee::Component::set_synth_position;
    using ackee::Component::stop_synth;
    using ackee::Component::synth_parameter;
    using ackee::Component::synth_playing;
};

std::string g_synth_calls;
std::uint32_t fake_synth_play(void*, const char* path, std::size_t length, float volume) {
    g_synth_calls += std::format("play {} {};", std::string_view(path, length), volume);
    return std::string_view(path, length) == "engine.synth.ron" ? 4 : 0;
}
std::uint32_t fake_synth_play_at(void*, const char*, std::size_t, const AckeeVec3* at, float) {
    g_synth_calls += std::format("at {};", at->x);
    return 5;
}
bool fake_synth_set(void*, std::uint32_t synth, const char* name, std::size_t length, float value) {
    g_synth_calls += std::format("set {} {} {};", synth, std::string_view(name, length), value);
    return synth == 4 && std::string_view(name, length) == "rpm";
}
bool fake_synth_get(void*, std::uint32_t synth, const char*, std::size_t, float* out) {
    if (synth != 4) {
        return false;
    }
    *out = 2500.0f;
    return true;
}
bool fake_synth_trigger(void*, std::uint32_t synth, const char* name, std::size_t length) {
    g_synth_calls += std::format("trigger {} {};", synth, std::string_view(name, length));
    return synth == 4;
}
bool fake_synth_set_position(void*, std::uint32_t synth, const AckeeVec3* at) {
    g_synth_calls += std::format("move {} {};", synth, at->z);
    return synth == 5;
}
bool fake_synth_stop(void*, std::uint32_t synth, float seconds) {
    g_synth_calls += std::format("stop {} {};", synth, seconds);
    return synth == 4;
}
bool fake_synth_playing(void*, std::uint32_t synth) { return synth == 4; }

// ABI 1.44: crowds and post effects.
struct ExtrasProbe : ackee::Component {
    using ackee::Component::add_crowd_member;
    using ackee::Component::crowd_member;
    using ackee::Component::crowd_member_count;
    using ackee::Component::enable_post_effect;
    using ackee::Component::has_render_extras;
    using ackee::Component::play_crowd_clip;
    using ackee::Component::post_effect_parameter;
    using ackee::Component::set_crowd_member;
    using ackee::Component::set_post_effect_parameter;
};

std::string g_extras_calls;
std::uint32_t fake_vat_member_count(void*, AckeeEntity e) { return e.index == 9 ? 12 : 0; }
bool fake_vat_member(void*, AckeeEntity e, std::uint32_t member, AckeeVatMember* out) {
    if (e.index != 9 || member >= 12) {
        return false;
    }
    *out = AckeeVatMember{AckeeVec3{1.0f, 0.0f, 2.0f}, 0.5f, 1.0f, 1, 0.25f, 1.5f};
    return true;
}
bool fake_vat_set_member(void*, AckeeEntity e, std::uint32_t member, const AckeeVatMember* value) {
    g_extras_calls += std::format("set {} {} {};", member, value->clip, value->speed);
    return e.index == 9 && member < 12;
}
std::uint32_t fake_vat_add_member(void*, AckeeEntity e, const AckeeVatMember*) {
    return e.index == 9 ? 12 : ACKEE_NO_MEMBER;
}
bool fake_vat_play(void*, AckeeEntity e, std::uint32_t member, const char* clip, std::size_t length, float time,
                   float speed) {
    g_extras_calls += std::format("play {} {} {} {};", member, std::string_view(clip, length), time, speed);
    return e.index == 9;
}
bool fake_post_effect_set(void*, const char* effect, std::size_t effect_length, const char* parameter,
                          std::size_t parameter_length, float x, float, float, float w) {
    g_extras_calls += std::format("post {} {} {} {};", std::string_view(effect, effect_length),
                                  std::string_view(parameter, parameter_length), x, w);
    return std::string_view(effect, effect_length) == "vignette";
}
bool fake_post_effect_get(void*, const char* effect, std::size_t effect_length, const char*, std::size_t,
                          float* out) {
    if (std::string_view(effect, effect_length) != "vignette") {
        return false;
    }
    out[0] = 0.4f;
    out[1] = 0.0f;
    out[2] = 0.0f;
    out[3] = 1.0f;
    return true;
}
bool fake_post_effect_enable(void*, const char* effect, std::size_t effect_length, bool enabled) {
    g_extras_calls += std::format("enable {} {};", std::string_view(effect, effect_length), enabled);
    return std::string_view(effect, effect_length) == "vignette";
}

// ABI 1.43: destruction and soft bodies.
struct DestructionProbe : ackee::Component {
    using ackee::Component::destructible_damage;
    using ackee::Component::destructible_hash;
    using ackee::Component::destructible_shatter;
    using ackee::Component::destructible_state;
    using ackee::Component::destruction_damage_at;
    using ackee::Component::has_destruction;
    using ackee::Component::soft_body_impulse;
    using ackee::Component::soft_body_set_compliance;
    using ackee::Component::soft_body_volume;
};

std::string g_destruction_calls;
std::uint32_t fake_destruction_damage_at(void*, AckeeVec3 point, float radius, float amount) {
    g_destruction_calls += std::format("area {} {} {};", point.y, radius, amount);
    return 3;
}
std::uint32_t fake_destructible_damage(void*, AckeeEntity e, AckeeVec3, float, float amount) {
    g_destruction_calls += std::format("hit {} {};", e.index, amount);
    return e.index == 7 ? 2 : 0;
}
std::uint32_t fake_destructible_shatter(void*, AckeeEntity e) { return e.index == 7 ? 40 : 0; }
bool fake_destructible_state(void*, AckeeEntity e, AckeeDestructibleState* out) {
    if (e.index != 7) {
        return false;
    }
    *out = AckeeDestructibleState{16, 5, 40, 12};
    return true;
}
std::uint64_t fake_destructible_hash(void*, AckeeEntity e) { return e.index == 7 ? 0x1234'5678'9abc'def0ULL : 0; }
bool fake_soft_body_impulse(void*, AckeeEntity e, AckeeVec3, float, AckeeVec3 impulse) {
    g_destruction_calls += std::format("push {} {};", e.index, impulse.y);
    return e.index == 8;
}
float fake_soft_body_volume(void*, AckeeEntity e) { return e.index == 8 ? 0.97f : -1.0f; }
bool fake_soft_body_set_compliance(void*, AckeeEntity e, float edge, float) {
    g_destruction_calls += std::format("soft {} {};", e.index, edge);
    return e.index == 8;
}

// ABI 1.42: staying connected.
struct ConnectionProbe : ackee::Component {
    using ackee::Component::connection_events;
    using ackee::Component::has_staying_connected;
    using ackee::Component::net_reconnecting;
    using ackee::Component::voice_mute_player;
    using ackee::Component::voice_sending;
    using ackee::Component::voice_set_mode;
    using ackee::Component::voice_set_muted;
    using ackee::Component::voice_set_push_to_talk;
    using ackee::Component::voice_set_range;
    using ackee::Component::voice_set_volume;
    using ackee::Component::voice_talking;
};

std::string g_voice_calls;
bool fake_voice_set_mode(void*, std::uint32_t mode) {
    g_voice_calls += std::format("mode {};", mode);
    return mode <= ACKEE_TALK_OFF;
}
void fake_voice_set_push_to_talk(void*, bool held) { g_voice_calls += std::format("ptt {};", held); }
void fake_voice_set_muted(void*, bool muted) { g_voice_calls += std::format("muted {};", muted); }
void fake_voice_mute_player(void*, std::uint32_t client, bool muted) {
    g_voice_calls += std::format("mute {} {};", client, muted);
}
void fake_voice_set_volume(void*, std::uint32_t client, float volume) {
    g_voice_calls += std::format("volume {} {};", client, volume);
}
void fake_voice_set_range(void*, float metres) { g_voice_calls += std::format("range {};", metres); }
bool fake_voice_talking(void*, std::uint32_t client) { return client == 2; }
bool fake_voice_sending(void*) { return true; }
std::uint32_t fake_net_connection_events(void*, AckeeConnectionEvent* out, std::uint32_t capacity) {
    const std::array<AckeeConnectionEvent, 3> events{{
        {ACKEE_CONNECTION_REJOINED, 2, 5},
        {ACKEE_CONNECTION_HOST_LEFT, 1, 0},
        {99, 0, 0},
    }};
    for (std::uint32_t i = 0; i < capacity && i < events.size(); ++i) {
        out[i] = events[i];
    }
    return static_cast<std::uint32_t>(events.size());
}
bool fake_net_reconnecting(void*) { return true; }

// ABI 1.41: local players and the pads' extras.
struct PlayersProbe : ackee::Component {
    using ackee::Component::haptic_pulse;
    using ackee::Component::has_local_players;
    using ackee::Component::has_pad_steam_input;
    using ackee::Component::on_steam_deck;
    using ackee::Component::pad_steam_input;
    using ackee::Component::pad_capabilities;
    using ackee::Component::pad_motion;
    using ackee::Component::player_action_down;
    using ackee::Component::player_action_pressed;
    using ackee::Component::player_axis;
    using ackee::Component::player_count;
    using ackee::Component::player_events;
    using ackee::Component::player_info;
    using ackee::Component::player_pop_context;
    using ackee::Component::player_push_context;
    using ackee::Component::player_rebind;
    using ackee::Component::player_rumble;
    using ackee::Component::player_vector;
    using ackee::Component::remove_player;
    using ackee::Component::set_players_joining;
    using ackee::Component::set_trigger_effect;
};

bool g_joining = false;
std::string g_player_calls;
void fake_players_set_joining(void*, bool on) { g_joining = on; }
std::uint32_t fake_player_count(void*) { return 2; }
bool fake_player_info(void*, std::uint32_t player, AckeePlayerInfo* out) {
    if (player > 1) {
        return false;
    }
    *out = player == 0 ? AckeePlayerInfo{0, ACKEE_PAD_FAMILY_NONE, false}
                       : AckeePlayerInfo{3, ACKEE_PAD_FAMILY_STEAM, true};
    return true;
}
bool fake_player_remove(void*, std::uint32_t player) { return player == 1; }
std::uint32_t fake_player_events(void*, AckeePlayerEvent* out, std::uint32_t capacity) {
    const AckeePlayerEvent events[] = {{ACKEE_PLAYER_JOINED, 1}, {ACKEE_PLAYER_LOST, 1}};
    for (std::uint32_t i = 0; i < 2 && i < capacity; ++i) {
        out[i] = events[i];
    }
    return 2;
}
bool fake_player_action_down(void*, std::uint32_t player, const char* action, std::size_t length) {
    return player == 1 && std::string_view(action, length) == "Jump";
}
bool fake_player_action_pressed(void*, std::uint32_t player, const char*, std::size_t) { return player == 0; }
float fake_player_axis(void*, std::uint32_t player, const char*, std::size_t) { return player == 1 ? -0.5f : 0.0f; }
bool fake_player_vector(void*, std::uint32_t, const char*, std::size_t, AckeeVec2* out) {
    *out = AckeeVec2{0.25f, 1.0f};
    return true;
}
bool fake_player_context_push(void*, std::uint32_t player, const char* name, std::size_t length) {
    g_player_calls += std::format("push {} {};", player, std::string_view(name, length));
    return true;
}
bool fake_player_context_pop(void*, std::uint32_t player, const char* name, std::size_t length) {
    g_player_calls += std::format("pop {} {};", player, std::string_view(name, length));
    return true;
}
bool fake_player_rebind(void*, std::uint32_t player, const char* context, std::size_t context_length,
                        const char* action, std::size_t action_length) {
    g_player_calls += std::format("rebind {} {}/{};", player, std::string_view(context, context_length),
                                  std::string_view(action, action_length));
    return true;
}
bool fake_player_rumble(void*, std::uint32_t player, float strong, float, float) {
    g_player_calls += std::format("rumble {} {};", player, strong);
    return player == 1;
}
std::uint32_t fake_pad_capabilities(void*, std::uint32_t pad) {
    return pad == 4 ? ACKEE_PAD_CAP_MOTION | ACKEE_PAD_CAP_ADAPTIVE_TRIGGERS : 0;
}
bool fake_pad_motion(void*, std::uint32_t pad, AckeePadMotion* out) {
    if (pad != 4) {
        return false;
    }
    *out = AckeePadMotion{AckeeVec3{0.0f, 2.0f, 0.0f}, AckeeVec3{0.0f, -9.8f, 0.0f}};
    return true;
}
bool fake_pad_trigger_effect(void*, std::uint32_t pad, bool right, const AckeeTriggerEffect* effect) {
    g_player_calls += std::format("trigger {} {} {} {};", pad, right, effect->kind, effect->end);
    return pad == 4;
}
bool fake_pad_haptic(void*, std::uint32_t pad, bool right, float strength, float) {
    g_player_calls += std::format("haptic {} {} {};", pad, right, strength);
    return false;
}
bool fake_steam_deck(void*) { return true; }

// ABI 1.40: UI and accessibility.
struct UiProbe : ackee::Component {
    using ackee::Component::has_ui_v2;
    using ackee::Component::locale;
    using ackee::Component::show_caption;
    using ackee::Component::text;
    using ackee::Component::text_count;
    using ackee::Component::ui_border;
    using ackee::Component::ui_linear_gradient;
    using ackee::Component::ui_nine_slice;
    using ackee::Component::ui_on_world;
    using ackee::Component::ui_quad;
    using ackee::Component::ui_radial_gradient;
    using ackee::Component::ui_rich_text;
    using ackee::Component::ui_rounded_rect;
    using ackee::Component::ui_world_hit;
    using ackee::Component::ui_world_target;
};

std::string g_ui_draws;
std::string g_caption;
std::uint32_t g_world_target = 0;
void fake_ui_rounded_rect(void*, const AckeeRect*, float radius, const AckeeColor*) {
    g_ui_draws += std::format("rounded {} ", radius);
}
void fake_ui_border(void*, const AckeeRect*, float width, float, const AckeeColor*) {
    g_ui_draws += std::format("border {} ", width);
}
void fake_ui_linear_gradient(void*, const AckeeRect*, float, const AckeeColor* from, const AckeeColor*) {
    g_ui_draws += std::format("linear {} ", from->r);
}
void fake_ui_radial_gradient(void*, const AckeeRect*, const AckeeColor*, const AckeeColor* outer) {
    g_ui_draws += std::format("radial {} ", outer->a);
}
void fake_ui_nine_slice(void*, const AckeeRect*, const char* path, std::size_t length, const AckeeRect* slice,
                        const AckeeRect*, const AckeeColor*) {
    g_ui_draws += std::format("nine {} {} ", std::string_view(path, length), slice->x);
}
void fake_ui_quad(void*, const AckeeVec2*, const AckeeVec2*, float rotation, const AckeeColor*, const char*,
                  std::size_t length, const AckeeRect* uv) {
    g_ui_draws += std::format("quad {} {} {} ", rotation, length, uv->width);
}
void fake_ui_rich_text(void*, const AckeeVec2*, float, const AckeeColor*, std::uint32_t align, std::uint32_t,
                       std::uint32_t bold, const char* text, std::size_t length) {
    g_ui_draws += std::format("rich {} {} {} ", align, bold, std::string_view(text, length));
}
std::size_t fake_text_get(void*, const char* key, std::size_t key_length, const AckeeStr* args,
                          std::size_t arg_count, char* out, std::size_t capacity) {
    std::string answer(key, key_length);
    for (std::size_t i = 0; i < arg_count; ++i) {
        answer += std::format(" {}={}", std::string_view(args[2 * i].data, args[2 * i].length),
                              std::string_view(args[2 * i + 1].data, args[2 * i + 1].length));
    }
    // Long enough that the SDK reads twice.
    answer += std::string(80, '.');
    std::memcpy(out, answer.data(), std::min(capacity, answer.size()));
    return answer.size();
}
std::size_t fake_locale_get(void*, char* out, std::size_t capacity) {
    const std::string_view locale = "pt-BR";
    std::memcpy(out, locale.data(), std::min(capacity, locale.size()));
    return locale.size();
}
bool fake_caption_show(void*, const char* speaker, std::size_t speaker_length, const char* text,
                       std::size_t text_length, float) {
    g_caption = std::format("{}: {}", std::string_view(speaker, speaker_length), std::string_view(text, text_length));
    return true;
}
bool fake_ui_world_target(void*, AckeeEntity entity) {
    g_world_target = entity.index;
    return entity.index != 4;
}
bool fake_ui_world_hit(void*, AckeeEntity entity, AckeeVec2* out) {
    *out = AckeeVec2{12.0f, 34.0f};
    return entity.index == 5;
}

// ABI 1.38: a floating origin.
struct OriginProbe : ackee::Component {
    using ackee::Component::has_world_origin;
    using ackee::Component::rebase_world_origin;
    using ackee::Component::world_origin;
};

double g_rebased_x = 0.0;
bool fake_world_origin_get(void*, AckeeWorldOrigin* out) {
    *out = AckeeWorldOrigin{30720.0, 0.0, -2048.0, 15};
    return true;
}
bool fake_world_origin_rebase(void*, double x, double, double) {
    g_rebased_x = x;
    return true;
}

// ABI 1.37: gameplay frameworks.
struct FrameworksProbe : ackee::Component {
    using ackee::Component::add_tag;
    using ackee::Component::apply_effect;
    using ackee::Component::attribute;
    using ackee::Component::attribute_base;
    using ackee::Component::claim_slot;
    using ackee::Component::find_smart_slots;
    using ackee::Component::has_gameplay_frameworks;
    using ackee::Component::has_tag;
    using ackee::Component::input_vector;
    using ackee::Component::pop_input_context;
    using ackee::Component::push_input_context;
    using ackee::Component::rebind_action;
    using ackee::Component::release_slot;
    using ackee::Component::remove_effect;
    using ackee::Component::remove_tag;
    using ackee::Component::reset_binding;
    using ackee::Component::set_attribute_base;
    using ackee::Component::settle_effect;
    using ackee::Component::table_cell;
    using ackee::Component::table_rows;
};

struct FakeFrameworks {
    std::vector<std::string> tags;
    float health = 100.0f;
    std::string context;
    std::string rebound;
} g_frameworks;
bool fake_tag_add(void*, AckeeEntity, const char* tag, std::size_t length) {
    g_frameworks.tags.emplace_back(tag, length);
    return true;
}
bool fake_tag_remove(void*, AckeeEntity, const char* tag, std::size_t length) {
    const std::string name(tag, length);
    const auto found = std::find(g_frameworks.tags.begin(), g_frameworks.tags.end(), name);
    if (found == g_frameworks.tags.end()) {
        return false;
    }
    g_frameworks.tags.erase(found);
    return true;
}
bool fake_tag_has(void*, AckeeEntity, const char* tag, std::size_t length) {
    const std::string query(tag, length);
    for (const std::string& t : g_frameworks.tags) {
        if (t == query || t.starts_with(query + ".")) {
            return true;
        }
    }
    return false;
}
bool fake_attribute_get(void*, AckeeEntity, const char* name, std::size_t length, float* out) {
    if (std::string_view(name, length) != "health") {
        return false;
    }
    *out = g_frameworks.health * 0.5f;
    return true;
}
bool fake_attribute_base(void*, AckeeEntity, const char* name, std::size_t length, float* out) {
    if (std::string_view(name, length) != "health") {
        return false;
    }
    *out = g_frameworks.health;
    return true;
}
bool fake_attribute_set_base(void*, AckeeEntity, const char*, std::size_t, float value) {
    g_frameworks.health = value;
    return true;
}
std::uint64_t fake_effect_apply(void*, AckeeEntity, const char*, std::size_t, bool predicted) {
    return predicted ? 8 : 7;
}
bool fake_effect_remove(void*, AckeeEntity, std::uint64_t id) { return id == 7; }
bool fake_effect_settle(void*, AckeeEntity, std::uint64_t id, bool) { return id == 8; }
bool fake_table_get(void*, const AckeeTableRef* ref, AckeeTableCell* out) {
    const std::string_view column(ref->column, ref->column_length);
    *out = AckeeTableCell{};
    if (column == "damage") {
        *out = AckeeTableCell{ACKEE_CELL_FLOAT, 0, 12, 12.5};
    } else if (column == "label") {
        out->kind = ACKEE_CELL_TEXT;
    } else {
        return false;
    }
    return true;
}
std::uint32_t fake_table_text(void*, const AckeeTableRef*, char* out, std::uint32_t capacity) {
    const std::string_view text = "Rifle, \"M4\"";
    if (out != nullptr) {
        std::copy_n(text.data(), std::min<std::size_t>(capacity, text.size()), out);
    }
    return static_cast<std::uint32_t>(text.size());
}
std::uint32_t fake_table_rows(void*, const char*, std::size_t) { return 2; }
std::uint32_t fake_table_row_key(void*, const char*, std::size_t, std::uint32_t index, char* out,
                                 std::uint32_t capacity) {
    const std::string_view key = index == 0 ? "rifle" : "pistol";
    if (out != nullptr) {
        std::copy_n(key.data(), std::min<std::size_t>(capacity, key.size()), out);
    }
    return static_cast<std::uint32_t>(key.size());
}
std::uint32_t fake_smart_object_find(void*, const char*, std::size_t, AckeeVec3, float, AckeeSmartSlot* out,
                                     std::uint32_t capacity) {
    if (out != nullptr && capacity >= 1) {
        out[0] = AckeeSmartSlot{AckeeEntity{9, 1}, 1, AckeeVec3{2.0f, 0.0f, 0.5f}, 90.0f, 2.06f};
    }
    return 1;
}
bool fake_smart_object_claim(void*, AckeeEntity object, std::uint32_t slot, AckeeEntity) {
    return object.index == 9 && slot == 1;
}
bool fake_smart_object_release(void*, AckeeEntity, std::uint32_t, AckeeEntity) { return true; }
bool fake_input_context_push(void*, const char* name, std::size_t length) {
    g_frameworks.context = std::string(name, length);
    return true;
}
bool fake_input_context_pop(void*, const char* name, std::size_t length) {
    return g_frameworks.context == std::string_view(name, length);
}
AckeeVec2 fake_input_vector(void*, const char*, std::size_t) { return AckeeVec2{-0.5f, 0.5f}; }
bool fake_input_rebind(void*, const char* context, std::size_t context_length, const char* action,
                       std::size_t action_length) {
    g_frameworks.rebound = std::string(context, context_length) + "/" + std::string(action, action_length);
    return true;
}
bool fake_input_rebind_reset(void*, const char*, std::size_t, const char*, std::size_t) { return true; }

// ABI 1.36: the weather over the world.
struct WeatherMapProbe : ackee::Component {
    using ackee::Component::has_weather_map;
    using ackee::Component::season;
    using ackee::Component::set_forecast;
    using ackee::Component::spawn_storm;
    using ackee::Component::storms;
    using ackee::Component::weather_at;
};

struct FakeWeatherMap {
    float storm_radius = 0.0f;
    std::string forecast;
} g_weather_map;
bool fake_weather_at(void*, AckeeVec3 at, AckeeWeatherSample* out) {
    *out = AckeeWeatherSample{};
    out->temperature = at.y > 1000.0f ? -4.0f : 12.0f;
    out->kind = at.y > 1000.0f ? ACKEE_PRECIPITATION_SNOW : ACKEE_PRECIPITATION_RAIN;
    out->precipitation = 0.5f;
    out->visibility = 800.0f;
    return true;
}
std::uint64_t fake_weather_storm_spawn(void*, float, float, const AckeeStormCell* cell) {
    g_weather_map.storm_radius = cell->radius;
    return 42;
}
std::uint32_t fake_weather_storms(void*, AckeeStorm* out, std::uint32_t capacity) {
    if (out != nullptr && capacity >= 1) {
        out[0] = AckeeStorm{42, -300.0f, 20.0f, 12.0f, 0.5f};
    }
    return 1;
}
bool fake_weather_forecast_set(void*, const char* path, std::size_t length) {
    g_weather_map.forecast = std::string(path, length);
    return true;
}
bool fake_season_get(void*, AckeeSeason* out) {
    *out = AckeeSeason{ACKEE_SEASON_AUTUMN, 0.25f, -0.1f};
    return true;
}

// ABI 1.35: water.
struct WaterProbe : ackee::Component {
    using ackee::Component::has_water;
    using ackee::Component::in_water;
    using ackee::Component::set_buoyancy;
    using ackee::Component::water_depth_at;
    using ackee::Component::water_flow_at;
    using ackee::Component::water_height_at;
};

struct FakeWater {
    float density = 0.0f;
    float linear_drag = 0.0f;
    float angular_drag = 0.0f;
} g_water;
bool fake_water_height_at(void*, float x, float, float* out) {
    *out = 1.5f + x * 0.0f;
    return x >= 0.0f;
}
bool fake_water_depth_at(void*, float x, float, float* out) {
    *out = 4.0f;
    return x >= 0.0f;
}
bool fake_water_flow_at(void*, float x, float, AckeeVec3* out) {
    *out = AckeeVec3{2.0f, 0.0f, -1.0f};
    return x >= 0.0f;
}
bool fake_buoyancy_set(void*, AckeeEntity, float density, float linear_drag, float angular_drag) {
    g_water = FakeWater{density, linear_drag, angular_drag};
    return true;
}
bool fake_in_water(void*, AckeeEntity e) { return e.index == 7; }

// ABI 1.34: procedural terrain.
struct TerrainGenProbe : ackee::Component {
    using ackee::Component::has_terrain_gen;
    using ackee::Component::terrain_biome_at;
    using ackee::Component::terrain_scatter_near;
};

struct FakeTerrainGen {
    std::string layer = "unset";
    float radius = 0.0f;
} g_terrain_gen;
std::int32_t fake_terrain_biome_at(void*, float x, float, char* name, std::size_t capacity, std::size_t* length) {
    if (x < 0.0f) {
        *length = 0;
        return -1;
    }
    // A long name, so the SDK has to ask twice.
    const std::string biome = "temperate broadleaf and mixed forest of the lower valley floor";
    std::memcpy(name, biome.data(), std::min(capacity, biome.size()));
    *length = biome.size();
    return 2;
}
std::uint32_t fake_terrain_scatter_near(void*, const char* layer, std::size_t length, AckeeVec3 center,
                                        float radius, AckeeScatterPoint* out, std::uint32_t capacity) {
    g_terrain_gen.layer = std::string(layer, length);
    g_terrain_gen.radius = radius;
    for (std::uint32_t i = 0; i < std::min<std::uint32_t>(capacity, 3); ++i) {
        out[i] = AckeeScatterPoint{AckeeVec3{center.x + float(i), center.y, center.z}, 0.5f * float(i), 1.0f};
    }
    return 3;
}

// ABI 1.33: the sky.
struct SkyProbe : ackee::Component {
    using ackee::Component::has_sky;
    using ackee::Component::sky_blend;
    using ackee::Component::sky_exposure;
    using ackee::Component::sky_rotation;
    using ackee::Component::sky_set;
};

struct FakeSky {
    std::string set = "unset";
    std::string blended = "unset";
    float seconds = -1.0f;
    float rotation = 0.0f;
    float exposure = 0.0f;
} g_sky;
bool fake_sky_set(void*, const char* path, std::size_t length) {
    g_sky.set = path == nullptr ? std::string("<none>") : std::string(path, length);
    return true;
}
bool fake_sky_blend(void*, const char* path, std::size_t length, float seconds) {
    g_sky.blended = path == nullptr ? std::string("<none>") : std::string(path, length);
    g_sky.seconds = seconds;
    return true;
}
void fake_sky_rotation(void*, float degrees) { g_sky.rotation = degrees; }
void fake_sky_exposure(void*, float ev) { g_sky.exposure = ev; }

// ABI 1.32: vehicles.
struct VehicleProbe : ackee::Component {
    using ackee::Component::has_vehicles;
    using ackee::Component::set_vehicle_input;
    using ackee::Component::vehicle_state;
    using ackee::Component::vehicle_wheel;
};

struct FakeVehicle {
    AckeeVehicleInput input{};
} g_vehicle;
bool fake_vehicle_set_input(void*, AckeeEntity entity, const AckeeVehicleInput* input) {
    if (entity.index != 7) {
        return false;
    }
    g_vehicle.input = *input;
    return true;
}
bool fake_vehicle_state(void*, AckeeEntity entity, AckeeVehicleState* out) {
    if (entity.index != 7) {
        return false;
    }
    *out = AckeeVehicleState{2, 3100.0f, 12.5f, 0.1f, 4, 3};
    return true;
}
bool fake_vehicle_wheel(void*, AckeeEntity entity, std::uint32_t wheel, AckeeVehicleWheel* out) {
    if (entity.index != 7 || wheel >= 4) {
        return false;
    }
    out->position = AckeeVec3{static_cast<float>(wheel), 0.35f, 0.0f};
    out->rotation = AckeeQuat{0.0f, 0.0f, 0.0f, 1.0f};
    out->suspension_length = 0.3f;
    out->slip = 0.05f;
    out->load = 1700.0f;
    out->contact = wheel != 3;
    out->sliding = false;
    return true;
}

// The data and system calls (ABI 1.52). This fake host keeps no columns: every call answers as a
// host with nothing registered does. What the calls do is checked against the real host, in the
// engine's `data_systems` tests and the swarm sample's parity run.
bool fake_system_query_next(void*, std::uint32_t, AckeeChunk*) { return false; }
std::uint32_t fake_system_mark_changed(void*,
                                       std::uint32_t,
                                       std::uint32_t,
                                       std::uint32_t,
                                       std::uint32_t) {
    return 0;
}
void* fake_system_resource(void*, std::uint32_t) { return nullptr; }
std::uint32_t fake_data_handle(void*, AckeeStr) { return 0; }
std::uint32_t fake_resource_handle(void*, AckeeStr) { return 0; }
void* fake_data_get(void*, AckeeEntity, std::uint32_t, bool) { return nullptr; }
void* fake_resource_get(void*, std::uint32_t, bool) { return nullptr; }
AckeeEntity fake_command_spawn(void*, const std::uint32_t*, const void* const*, std::uint32_t) {
    return AckeeEntity{};
}
bool fake_command_insert(void*, AckeeEntity, std::uint32_t, const void*) { return false; }
bool fake_command_remove(void*, AckeeEntity, std::uint32_t) { return false; }
bool fake_command_despawn(void*, AckeeEntity) { return false; }

// ABI 1.53: Steam Input reads the pad in slot 7 (pad 8) and no other.
bool fake_pad_steam_input(void*, std::uint32_t pad) { return pad == 8; }
// ABI 1.53: a navigation link's ends and the wall clock. The fake scene has one link, on the
// entity {9, 1}: the ladder the path above takes, eight metres up, two ways, joined, and
// switched as `nav_set_link_enabled` left it.
bool fake_nav_link(void*, AckeeEntity link, AckeeNavLink* out) {
    if (link.index != 9 || link.generation != 1 || out == nullptr) {
        return false;
    }
    out->start = AckeeVec3{4.0f, 0.0f, 0.0f};
    out->end = AckeeVec3{4.0f, 8.0f, -0.5f};
    out->kind = ACKEE_NAV_LINK_LADDER;
    out->flags = ACKEE_NAV_LINK_BIDIRECTIONAL | ACKEE_NAV_LINK_JOINED |
                 (g_nav.ladder_enabled ? ACKEE_NAV_LINK_ENABLED : 0u);
    out->radius = 0.8f;
    out->cost = 2.0f;
    return true;
}
// 2024-02-29 12:34:56 UTC, five and a half hours ahead of it where the player is.
struct FakeWallClock {
    std::int64_t unix_seconds = 1'709'210'096;
    std::int32_t utc_offset_seconds = 19'800;
    bool simulated = false;
} g_wall_clock;
bool fake_clock_now(void*, AckeeClock* out) {
    if (out == nullptr) {
        return false;
    }
    out->unix_seconds = g_wall_clock.unix_seconds;
    out->utc_offset_seconds = g_wall_clock.utc_offset_seconds;
    out->flags = g_wall_clock.simulated ? ACKEE_CLOCK_SIMULATED : 0u;
    return true;
}

// ABI 1.54: a phone held landscape right with one finger down, which tapped once; a camera
// asked for once, the prompt still up.
struct FakePhone {
    std::uint32_t lock = ACKEE_ORIENTATION_LOCK_FREE;
    std::uint32_t haptic = 99;
    float intensity = 0.0f;
    bool camera_asked = false;
} g_phone;
std::uint32_t fake_touch_count(void*) { return 1; }
bool fake_touch(void*, std::uint32_t index, AckeeTouch* out) {
    if (index != 0 || out == nullptr) {
        return false;
    }
    *out = AckeeTouch{7, AckeeVec2{100.0f, 200.0f}, AckeeVec2{90.0f, 210.0f}, -1.0f, 0};
    return true;
}
bool fake_gesture_next(void*, std::uint32_t index, AckeeGesture* out) {
    if (out == nullptr || index > 1) {
        return false;
    }
    *out = index == 0 ? AckeeGesture{ACKEE_GESTURE_TAP, AckeeVec2{300.0f, 100.0f}, AckeeVec2{}, 0.0f}
                      : AckeeGesture{ACKEE_GESTURE_SWIPE_LEFT, AckeeVec2{50.0f, 60.0f}, AckeeVec2{-1.0f, 0.0f}, 80.0f};
    return true;
}
bool fake_safe_area(void*, AckeeInsets* out) {
    if (out == nullptr) {
        return false;
    }
    *out = AckeeInsets{0.0f, 47.0f, 0.0f, 34.0f};
    return true;
}
std::uint32_t fake_orientation(void*) { return ACKEE_ORIENTATION_LANDSCAPE_RIGHT; }
bool fake_set_orientation(void*, std::uint32_t lock) {
    if (lock > ACKEE_ORIENTATION_LOCK_LANDSCAPE) {
        return false;
    }
    g_phone.lock = lock;
    return true;
}
bool fake_sensor_read(void*, std::uint32_t sensor, AckeeVec3* out) {
    if (sensor != ACKEE_SENSOR_ACCELEROMETER || out == nullptr) {
        return false;
    }
    *out = AckeeVec3{0.0f, -1.0f, 0.0f};
    return true;
}
bool fake_haptic_play(void*, std::uint32_t kind, float intensity) {
    g_phone.haptic = kind;
    g_phone.intensity = intensity;
    return true;
}
std::uint32_t fake_permission_state(void*, std::uint32_t permission) {
    switch (permission) {
    case ACKEE_PERMISSION_MICROPHONE:
        return ACKEE_PERMISSION_GRANTED;
    case ACKEE_PERMISSION_CAMERA:
        return g_phone.camera_asked ? ACKEE_PERMISSION_ASKING : ACKEE_PERMISSION_NOT_ASKED;
    default:
        return ACKEE_PERMISSION_UNAVAILABLE;
    }
}
std::uint32_t fake_permission_request(void* host, std::uint32_t permission) {
    if (permission == ACKEE_PERMISSION_CAMERA) {
        g_phone.camera_asked = true;
    }
    return fake_permission_state(host, permission);
}
std::uint32_t fake_app_lifecycle_state(void*) { return ACKEE_LIFECYCLE_INACTIVE; }

struct FakeStore {
    std::string asked;
    bool said = false;
};
FakeStore g_purchases;
bool fake_purchase_products(void*, const char* ids, std::size_t length) {
    g_purchases.asked.assign(ids, length);
    return length > 0;
}
bool fake_purchase_buy(void*, const char* product, std::size_t length) {
    g_purchases.asked.assign(product, length);
    g_purchases.said = false;
    return length > 0;
}
bool fake_purchase_restore(void*) {
    g_purchases.asked = "restore";
    return true;
}
bool fake_purchase_finish(void*, const char* transaction, std::size_t length) {
    g_purchases.asked.assign(transaction, length);
    return length > 0;
}
bool fake_purchase_next(void*, AckeePurchase* out) {
    if (g_purchases.said) {
        return false;
    }
    g_purchases.said = true;
    *out = AckeePurchase{ACKEE_PURCHASE_PURCHASED, ACKEE_PRODUCT_CONSUMABLE};
    return true;
}
std::size_t fake_purchase_text(void*, std::uint32_t field, char* out, std::size_t capacity) {
    // A product's id too long for the SDK's first buffer.
    const std::string text = field == ACKEE_PURCHASE_TEXT_PRODUCT       ? std::string(100, 'p')
                             : field == ACKEE_PURCHASE_TEXT_TRANSACTION ? "t-1"
                                                                        : "";
    std::copy_n(text.data(), std::min(capacity, text.size()), out);
    return text.size();
}

// A host that draws a lens, as the Full tier does: it keeps the last valid view, and null
// takes it away.
struct FakeScope {
    bool shown = false;
    AckeeScopeView view{};
};
FakeScope g_scope;
bool fake_scope_view_set(void*, const AckeeScopeView* view) {
    if (view == nullptr) {
        g_scope.shown = false;
        return true;
    }
    if (!(view->fov_degrees > 0.0f && view->fov_degrees < 180.0f && view->radius > 0.0f)) {
        return false;
    }
    g_scope.shown = true;
    g_scope.view = *view;
    return true;
}

// A host's web requests (ABI 1.56): request 1 is a ticket, done at once; request 2 an HTTP
// request, pending on its first poll and then answered with its own body; request 3 a ticket
// that failed. A released request is unknown.
struct FakeWeb {
    std::string identity;
    std::string method;
    std::string url;
    std::string headers;
    std::string body;
    int polls = 0;
    bool released[4] = {};
};
FakeWeb g_web;
std::uint64_t fake_steam_web_ticket_request(void*, const char* identity, std::size_t length) {
    g_web.identity.assign(identity, length);
    return g_web.identity == "tzs-stash" ? 1 : 3;
}
std::uint64_t fake_http_request(void*, const char* method, std::size_t method_length, const char* url,
                                std::size_t url_length, const char* headers, std::size_t headers_length,
                                const char* body, std::size_t body_length) {
    g_web.method.assign(method, method_length);
    g_web.url.assign(url, url_length);
    g_web.headers.assign(headers == nullptr ? "" : std::string(headers, headers_length));
    g_web.body.assign(body == nullptr ? "" : std::string(body, body_length));
    return 2;
}
std::uint32_t fake_web_poll(void*, std::uint64_t id) {
    if (id == 0 || id > 3 || g_web.released[id]) {
        return ACKEE_WEB_UNKNOWN;
    }
    if (id == 2 && g_web.polls++ == 0) {
        return ACKEE_WEB_PENDING;
    }
    return id == 3 ? ACKEE_WEB_FAILED : ACKEE_WEB_DONE;
}
std::uint32_t fake_web_status(void*, std::uint64_t id) { return id == 2 ? 201 : 0; }
std::size_t fake_web_out(std::string_view text, char* out, std::size_t capacity) {
    if (out != nullptr) {
        std::copy_n(text.data(), std::min(capacity, text.size()), out);
    }
    return text.size();
}
std::size_t fake_web_text(void*, std::uint64_t id, char* out, std::size_t capacity) {
    switch (id) {
    case 1:
        return fake_web_out("14ab00", out, capacity);
    case 2:
        return fake_web_out(g_web.body, out, capacity);
    case 3:
        return fake_web_out("steam unavailable: no Steam", out, capacity);
    default:
        return 0;
    }
}
std::size_t fake_web_headers(void*, std::uint64_t id, char* out, std::size_t capacity) {
    return id == 2 ? fake_web_out("Content-Type: application/json\nX-Stash:  yes \n", out, capacity) : 0;
}
bool fake_web_release(void*, std::uint64_t id) {
    if (id == 0 || id > 3 || g_web.released[id]) {
        return false;
    }
    g_web.released[id] = true;
    return true;
}
std::uint64_t fake_net_client_steam_id(void*, std::uint32_t client) {
    return client == 2 ? 76'561'198'000'000'042ull : 0;
}

// A host with one tree standing at (3, 1, 4), which falls once and stays down.
struct FakeTree {
    bool down = false;
    AckeeVec3 direction{};
    float strength = 0.0f;
};
FakeTree g_tree;
AckeeTerrainTree fake_tree() {
    return AckeeTerrainTree{AckeeEntity{5, 1}, 2, 3, 41, 1, AckeeVec3{3.0f, 1.0f, 4.0f}, 1.5f, g_tree.direction};
}
bool fake_terrain_tree_at(void*, const AckeeVec3* point, float radius, AckeeTerrainTree* out) {
    const float dx = point->x - 3.0f;
    const float dz = point->z - 4.0f;
    if (g_tree.down || dx * dx + dz * dz > radius * radius) {
        return false;
    }
    *out = fake_tree();
    return true;
}
std::uint32_t fake_terrain_fell_trees(void* host, const AckeeVec3* center, float radius, const AckeeVec3* direction,
                                      float strength) {
    AckeeTerrainTree at{};
    if (!fake_terrain_tree_at(host, center, radius, &at)) {
        return 0;
    }
    g_tree = FakeTree{true, *direction, strength};
    return 1;
}
bool fake_terrain_tree_felled(void*, std::uint32_t index, AckeeTerrainTree* out) {
    if (!g_tree.down || index > 0) {
        return false;
    }
    *out = fake_tree();
    return true;
}

// A host on its own until it is asked to join or host, which keeps what it was asked.
struct FakeJoin {
    std::string address;
    std::optional<std::string> token;
    std::uint32_t port = 0;
    bool open = false;
    std::uint32_t state = ACKEE_NET_STATE_OFFLINE;
};
FakeJoin g_join;
bool fake_net_connect(void*, const char* address, std::size_t length, const char* token, std::size_t token_length) {
    if (length == 0) {
        return false;
    }
    g_join.address.assign(address, length);
    g_join.token = token == nullptr ? std::nullopt : std::optional<std::string>{std::string(token, token_length)};
    g_join.state = ACKEE_NET_STATE_CONNECTING;
    return true;
}
bool fake_net_disconnect(void*) {
    const bool was = g_join.state != ACKEE_NET_STATE_OFFLINE;
    g_join.state = ACKEE_NET_STATE_OFFLINE;
    return was;
}
bool fake_net_listen(void*, std::uint32_t port, bool open) {
    g_join.port = port;
    g_join.open = open;
    g_join.state = ACKEE_NET_STATE_HOSTING;
    return true;
}
std::uint32_t fake_net_state(void*) { return g_join.state; }
std::size_t fake_net_token_issue(void*, std::uint64_t subject, std::uint32_t seconds, char* out,
                                 std::size_t capacity) {
    if (g_join.state != ACKEE_NET_STATE_HOSTING || g_join.open) {
        return 0;
    }
    const std::string token = "ackt1_" + std::to_string(subject) + "_" + std::to_string(seconds) + std::string(150, 'x');
    std::memcpy(out, token.data(), std::min(capacity, token.size()));
    return token.size();
}

// A host that draws a thermal view, as the Full tier does: it keeps the last valid one, and null
// takes it away.
struct FakeThermal {
    bool shown = false;
    AckeeThermalView view{};
};
FakeThermal g_thermal;
bool fake_thermal_view_set(void*, const AckeeThermalView* view) {
    if (view == nullptr) {
        g_thermal.shown = false;
        return true;
    }
    if (!(view->gain > 0.0f && view->resolution > 0.0f)) {
        return false;
    }
    g_thermal = FakeThermal{true, *view};
    return true;
}

// A host that keeps the triangles it was given, as the canvas does.
struct FakeTriangles {
    std::vector<AckeeVec2> points;
    std::vector<AckeeColor> colors;
    int calls = 0;
};
FakeTriangles g_triangles;
void fake_ui_triangles(void*, const AckeeVec2* points, const AckeeColor* colors, std::size_t count) {
    ++g_triangles.calls;
    if (points == nullptr || colors == nullptr) {
        return;
    }
    g_triangles.points.assign(points, points + count);
    g_triangles.colors.assign(colors, colors + count);
}

const AckeeApi g_api{
    ACKEE_API_VERSION_MAJOR,
    ACKEE_API_VERSION_MINOR,
    sizeof(AckeeApi),
    fake_log,
    fake_elapsed,
    fake_alive,
    fake_spawn,
    fake_despawn,
    fake_get_transform,
    fake_set_transform,
    fake_key,
    fake_key,
    fake_find,
    fake_entity_name,
    fake_global_get,
    fake_global_set,
    fake_action,
    fake_action,
    fake_axis,
    fake_velocity_get,
    fake_vector_op,
    fake_vector_op,
    fake_move,
    fake_raycast,
    fake_overlaps,
    fake_path_op,
    fake_status,
    fake_spawn_prefab,
    fake_slot,
    fake_slot,
    fake_mouse_position,
    fake_mouse_button,
    fake_mouse_button,
    fake_random,
    fake_screen_size,
    fake_ui_rect,
    fake_ui_text,
    fake_ui_image,
    fake_burst,
    fake_entity_flag,
    fake_animation_play,
    fake_entity_float,
    fake_animation_time,
    fake_sprite_play,
    fake_sprite_frame,
    fake_sprite_color,
    fake_sprite_flip,
    fake_profile_begin,
    fake_profile_end,
    fake_fixed_tick,
    fake_fixed_step,
    fake_get_local,
    fake_set_local,
    fake_get_parent,
    fake_set_parent,
    fake_child_count,
    fake_child_at,
    fake_string_assign,
    fake_string_release,
    fake_array_resize,
    fake_array_release,
    fake_call_function,
    fake_event_emit,
    fake_get_field,
    fake_set_field,
    fake_vector_op,
    fake_vector_at_point,
    fake_vector_op,
    fake_vector_at_point,
    fake_vector_op,
    fake_angular_get,
    fake_vector_op,
    fake_layer_mask,
    fake_raycast_layers,
    fake_overlaps_layers,
    fake_shape_cast,
    fake_joint_position,
    fake_joint_motor,
    fake_ragdoll_mode,
    fake_ragdoll_state,
    fake_ragdoll_impulse,
    fake_ragdoll_strength,
    fake_ragdoll_bone,
    fake_ragdoll_bone_index,
    fake_ragdoll_get_up,
    fake_raycast_bone,
    fake_net_mode,
    fake_net_is_server,
    fake_net_local_client,
    fake_net_authority,
    fake_net_controlled,
    fake_net_owner,
    fake_net_set_owner,
    fake_net_spawn,
    fake_net_call_rpc,
    fake_terrain_height,
    fake_terrain_normal,
    fake_terrain_layer,
    fake_camera_focus,
    fake_camera_compensation,
    fake_parameter_set,
    fake_parameter_get,
    fake_graphics_get,
    fake_graphics_set,
    fake_resolution_get,
    fake_resolution_set,
    fake_mouse_delta,
    fake_mouse_capture,
    fake_save_peek,
    fake_quit,
    fake_setting_get,
    fake_setting_set,
    fake_scene_reload,
    // ABI 1.14 and 1.15, appended in the order `AckeeApi` declares them.
    fake_animation_set_parameter,
    fake_animation_get_parameter,
    fake_animation_play_graph,
    fake_animation_state,
    fake_ik_set_target,
    fake_ik_clear_target,
    fake_ik_set_target_socket,
    fake_look_at,
    fake_look_at_clear,
    fake_foot_placement_set,
    fake_socket_transform,
    fake_morph_set_weight,
    fake_morph_get_weight,
    fake_face_set_weight,
    fake_face_play_performance,
    fake_face_stop,
    fake_character_set_variant,
    fake_animation_event_count,
    fake_animation_event,
    fake_wind_set,
    fake_wind_get,
    fake_weather_get,
    fake_weather_set,
    fake_weather_set_preset,
    fake_time_of_day_get,
    fake_time_of_day_set,
    fake_sun_direction,
    fake_weather_event_count,
    fake_weather_event,
    fake_sound_play_loop,
    fake_sound_set_volume,
    fake_sound_stop,
    // ABI 1.16.
    fake_scene_load,
    // ABI 1.17.
    fake_pad_count,
    fake_pad_connected,
    fake_pad_button_down,
    fake_pad_button_pressed,
    fake_pad_button_released,
    fake_pad_axis,
    fake_pad_stick,
    fake_pad_family,
    fake_pad_rumble,
    fake_pad_set_deadzones,
    fake_last_input_device,
    fake_input_binding_name,
    fake_mouse_wheel,
    fake_nav_agent,
    fake_nav_find_path,
    fake_nav_nearest_point,
    fake_nav_random_point,
    fake_nav_raycast,
    fake_nav_height,
    fake_nav_area,
    fake_nav_set_area_cost,
    fake_nav_set_link_enabled,
    fake_nav_rebuild,
    fake_nav_version,
    fake_nav_path_stale,
    fake_sound_set_reverb,
    fake_sound_clear_reverb,
    fake_window_mode_get,
    fake_window_mode_set,
    fake_monitor_count,
    fake_monitor_get,
    fake_display_mode_count,
    fake_display_mode_get,
    fake_consent_get,
    fake_consent_set,
    fake_crash_reports_pending,
    fake_sound_play_at,
    fake_sound_attach,
    fake_ui_font,
    fake_ui_text_box,
    fake_ui_measure_text,
    fake_ui_set_clip,
    fake_input_text,
    fake_input_text_capture,
    fake_input_key_label,
    fake_debug_line,
    fake_time_set_paused,
    fake_time_set_scale,
    fake_time_real_delta,
    fake_time_paused,
    fake_time_scale,
    fake_asset_preload,
    fake_asset_state,
    fake_foot_features_set,
    fake_foot_state,
    fake_event_bind,
    fake_event_unbind,
    fake_component_has,
    fake_component_add,
    fake_component_remove,
    fake_entities_with_component,
    fake_audio_bus_volume_set,
    fake_audio_bus_volume_get,
    fake_overlap_sphere,
    fake_overlap_box,
    fake_overlap_capsule,
    fake_character_resize,
    fake_audio_bus_find,
    fake_audio_bus_filter_set,
    fake_audio_snapshot_blend,
    fake_sound_filter_set,
    fake_sound_container_play,
    fake_sound_container_play_at,
    fake_music_play,
    fake_music_stinger,
    fake_music_intensity_set,
    fake_music_stop,
    fake_sequence_play,
    fake_sequence_stop,
    fake_sequence_time,
    fake_montage_play,
    fake_montage_stop,
    fake_montage_jump,
    fake_montage_state,
    fake_property_clip_play,
    fake_property_clip_stop,
    fake_scene_add,
    fake_scene_remove,
    fake_scene_added_state,
    fake_scene_change,
    fake_scene_change_progress,
    fake_achievement_unlock,
    fake_achievement_unlocked,
    fake_stat_set,
    fake_stat_get,
    fake_leaderboard_submit,
    fake_presence_set,
    fake_overlay_active,
    fake_lobby_create,
    fake_lobby_join,
    fake_lobby_leave,
    fake_lobby_invite,
    fake_lobby_take_invite,
    fake_net_host_relay,
    fake_net_join_relay,
    fake_test_fail,
    fake_test_pass,
    fake_bb_get_bool,
    fake_bb_get_int,
    fake_bb_get_float,
    fake_bb_get_vector,
    fake_bb_get_entity,
    fake_bb_get_name,
    fake_bb_set_bool,
    fake_bb_set_int,
    fake_bb_set_float,
    fake_bb_set_vector,
    fake_bb_set_entity,
    fake_bb_set_name,
    fake_bb_clear,
    fake_bb_is_set,
    fake_behaviour_start,
    fake_behaviour_set_running,
    fake_behaviour_running,
    fake_behaviour_task,
    fake_behaviour_finish_task,
    fake_perception_noise,
    fake_perception_damage,
    fake_perception_target,
    fake_perception_sense,
    fake_perception_forget,
    fake_env_query,
    fake_vehicle_set_input,
    fake_vehicle_state,
    fake_vehicle_wheel,
    fake_sky_set,
    fake_sky_blend,
    fake_sky_rotation,
    fake_sky_exposure,
    fake_terrain_biome_at,
    fake_terrain_scatter_near,
    fake_water_height_at,
    fake_water_depth_at,
    fake_water_flow_at,
    fake_buoyancy_set,
    fake_in_water,
    fake_weather_at,
    fake_weather_storm_spawn,
    fake_weather_storms,
    fake_weather_forecast_set,
    fake_season_get,
    fake_tag_add,
    fake_tag_remove,
    fake_tag_has,
    fake_attribute_get,
    fake_attribute_base,
    fake_attribute_set_base,
    fake_effect_apply,
    fake_effect_remove,
    fake_effect_settle,
    fake_table_get,
    fake_table_text,
    fake_table_rows,
    fake_table_row_key,
    fake_smart_object_find,
    fake_smart_object_claim,
    fake_smart_object_release,
    fake_input_context_push,
    fake_input_context_pop,
    fake_input_vector,
    fake_input_rebind,
    fake_input_rebind_reset,
    fake_world_origin_get,
    fake_world_origin_rebase,
    fake_body2d_velocity,
    fake_body2d_set_velocity,
    fake_body2d_impulse,
    fake_raycast_2d,
    fake_character2d_move,
    fake_tile_get,
    fake_tile_set,
    fake_tile_paint_terrain,
    fake_skeleton2d_play,
    fake_light2d_set,
    fake_ui_rounded_rect,
    fake_ui_border,
    fake_ui_linear_gradient,
    fake_ui_radial_gradient,
    fake_ui_nine_slice,
    fake_ui_quad,
    fake_ui_rich_text,
    fake_text_get,
    fake_locale_get,
    fake_caption_show,
    fake_ui_world_target,
    fake_ui_world_hit,
    fake_players_set_joining,
    fake_player_count,
    fake_player_info,
    fake_player_remove,
    fake_player_events,
    fake_player_action_down,
    fake_player_action_pressed,
    fake_player_axis,
    fake_player_vector,
    fake_player_context_push,
    fake_player_context_pop,
    fake_player_rebind,
    fake_player_rumble,
    fake_pad_capabilities,
    fake_pad_motion,
    fake_pad_trigger_effect,
    fake_pad_haptic,
    fake_steam_deck,
    fake_voice_set_mode,
    fake_voice_set_push_to_talk,
    fake_voice_set_muted,
    fake_voice_mute_player,
    fake_voice_set_volume,
    fake_voice_set_range,
    fake_voice_talking,
    fake_voice_sending,
    fake_net_connection_events,
    fake_net_reconnecting,
    fake_destruction_damage_at,
    fake_destructible_damage,
    fake_destructible_shatter,
    fake_destructible_state,
    fake_destructible_hash,
    fake_soft_body_impulse,
    fake_soft_body_volume,
    fake_soft_body_set_compliance,
    fake_vat_member_count,
    fake_vat_member,
    fake_vat_set_member,
    fake_vat_add_member,
    fake_vat_play,
    fake_post_effect_set,
    fake_post_effect_get,
    fake_post_effect_enable,
    fake_synth_play,
    fake_synth_play_at,
    fake_synth_set,
    fake_synth_get,
    fake_synth_trigger,
    fake_synth_set_position,
    fake_synth_stop,
    fake_synth_playing,
    fake_fbik_set_effector,
    fake_fbik_pin_effector,
    fake_fbik_clear_effector,
    fake_fbik_set_joint,
    fake_fbik_set_body,
    fake_fbik_effector_error,
    fake_component_require,
    fake_observer_add,
    fake_observer_remove,
    fake_event_trigger,
    fake_crowd_agent_count,
    fake_crowd_arrived_count,
    fake_crowd_agent_add,
    fake_crowd_agent_remove,
    fake_crowd_agent_set_goal,
    fake_crowd_agent,
    fake_net_set_host_migration,
    fake_net_host_migration,
    fake_platform_services_reason,
    fake_save_delete,
    fake_sky_image_weight,
    fake_sky_night_set,
    fake_audio_bus_eq_set,
    fake_sound_eq_set,
    fake_weather_lens_drops_set,
    fake_weather_lens_drops_get,
    fake_input_bindings_get,
    fake_input_bindings_set,
    fake_ui_accessible,
    fake_ui_world_canvas_depth_test,
    fake_crowd_bands_set,
    fake_crowd_bands_get,
    fake_impostor_set,
    fake_impostor_clear,
    fake_particle_count,
    fake_particle_state_hash,
    fake_dlc_owned,
    fake_store_open,
    fake_dlc_take_installed,
    fake_skeleton2d_event_count,
    fake_skeleton2d_event,
    fake_light2d_set_shape,
    fake_weather_deep_snow_resistance,
    fake_weather_deep_snow_depth,
    fake_weather_mud,
    fake_weather_for,
    fake_data_layer_set,
    fake_data_layer_get,
    fake_grid_cell_state,
    fake_grid_ready_at,
    fake_grid_hold_clock,
    fake_material_entity_parameter_set,
    fake_material_entity_parameter_get,
    fake_material_entity_parameters_clear,
    fake_fx_channel_write,
    fake_fx_channel_stats,
    fake_input_composition,
    fake_input_ime_area,
    fake_clipboard_get,
    fake_clipboard_set,
    fake_ui_text_styled,
    fake_locale_set,
    fake_leaderboard_request,
    fake_leaderboard_count,
    fake_leaderboard_entry,
    fake_lobby_search,
    fake_lobby_search_result,
    fake_lobby_search_data,
    fake_net_refusal,
    fake_cvar_register,
    fake_cvar_get_bool,
    fake_cvar_get_number,
    fake_cvar_get_text,
    fake_cvar_set,
    fake_cvar_generation,
    fake_console_command_register,
    fake_console_command_next,
    fake_console_print,
    fake_net_set_groups,
    fake_net_groups,
    fake_net_set_client_groups,
    fake_net_set_dormant,
    fake_net_flush_dormancy,
    fake_net_set_spectator,
    fake_net_record_start,
    fake_net_record_save,
    fake_net_replay_start,
    fake_net_replay_seek,
    fake_net_replay_set_speed,
    fake_net_replay_stop,
    fake_net_replay_state,
    fake_net_anti_cheat_violation,
    fake_state_machine_start,
    fake_state_machine_send,
    fake_state_machine_state,
    fake_ability_grant,
    fake_ability_revoke,
    fake_ability_activate,
    fake_ability_cancel,
    fake_ability_active,
    fake_ability_event,
    fake_ability_finish_task,
    fake_ability_cue_next,
    fake_camera_view_target,
    fake_camera_shake,
    fake_camera_modifier_add,
    fake_camera_modifier_remove,
    fake_camera_rig_turn,
    fake_rules_join,
    fake_rules_player,
    fake_rules_score,
    fake_rules_killed,
    fake_rules_phase,
    fake_pawn_possess,
    fake_pawn_of,
    fake_persist_set,
    fake_persist_get,
    fake_record_save,
    fake_record_load,
    fake_audio_control_set,
    fake_audio_control_gate,
    fake_audio_control_get,
    fake_sound_play_quantized,
    fake_sound_shape_set,
    fake_audio_curve_find,
    fake_audio_hrtf_set,
    fake_audio_hrtf_get,
    fake_audio_middleware_post,
    fake_audio_middleware_stop,
    fake_audio_middleware_parameter,
    fake_spline_sample,
    fake_spline_length,
    fake_spline_nearest,
    fake_animation_curve,
    fake_animation_notify_active,
    fake_animation_link_layer,
    fake_animation_unlink_layer,
    fake_animation_warp_target,
    fake_animation_clear_warp,
    fake_animation_match_state,
    fake_animation_has_clip,
    fake_procedural_cells,
    fake_procedural_request_cells,
    fake_procedural_follow_sources,
    fake_procedural_instances_near,
    fake_procedural_point_key,
    fake_procedural_remove,
    fake_prefab_spawn_with,
    fake_sequence_pause,
    fake_sequence_seek,
    fake_sequence_bind,
    fake_sequence_play_shot,
    fake_sequence_fade,
    fake_cine_camera_set,
    fake_cine_camera_get,
    fake_cine_camera_look_at,
    fake_cine_camera_focus_on,
    fake_take_record_start,
    fake_take_record_stop,
    fake_asset_read_text,
    fake_asset_generation,
    fake_ui_layout_open,
    fake_ui_layout_close,
    fake_ui_layout_set_number,
    fake_ui_layout_set_text,
    fake_ui_layout_set_bool,
    fake_ui_layout_get_number,
    fake_ui_layout_get_text,
    fake_ui_layout_set_theme,
    fake_ui_layout_play,
    fake_ui_layout_go_to,
    fake_ui_layout_draw,
    fake_ui_layout_fired,
    fake_ui_screen_push,
    fake_ui_screen_pop,
    fake_ui_screen_top,
    fake_ui_screens_draw,
    fake_low_latency_technology,
    fake_low_latency_reason,
    fake_low_latency_set,
    fake_low_latency_get,
    fake_latency_report,
    fake_system_query_next,
    fake_system_mark_changed,
    fake_system_resource,
    fake_data_handle,
    fake_resource_handle,
    fake_data_get,
    fake_resource_get,
    fake_command_spawn,
    fake_command_insert,
    fake_command_remove,
    fake_command_despawn,
    fake_pad_steam_input,
    fake_nav_link,
    fake_clock_now,
    fake_touch_count,
    fake_touch,
    fake_gesture_next,
    fake_safe_area,
    fake_orientation,
    fake_set_orientation,
    fake_sensor_read,
    fake_haptic_play,
    fake_permission_request,
    fake_permission_state,
    fake_app_lifecycle_state,
    fake_purchase_products,
    fake_purchase_buy,
    fake_purchase_restore,
    fake_purchase_finish,
    fake_purchase_next,
    fake_purchase_text,
    fake_scope_view_set,
    fake_steam_web_ticket_request,
    fake_http_request,
    fake_web_poll,
    fake_web_status,
    fake_web_text,
    fake_web_headers,
    fake_web_release,
    fake_net_client_steam_id,
    fake_terrain_tree_at,
    fake_terrain_fell_trees,
    fake_terrain_tree_felled,
    fake_net_connect,
    fake_net_disconnect,
    fake_net_listen,
    fake_net_state,
    fake_net_token_issue,
    fake_thermal_view_set,
    fake_ui_triangles,
};

const AckeeComponentInfo* find(const AckeeModuleDesc& desc, std::string_view name) {
    for (const AckeeComponentInfo& c : std::span(desc.components, desc.component_count)) {
        if (name == c.name) {
            return &c;
        }
    }
    return nullptr;
}

const AckeeFieldInfo* field(const AckeeComponentInfo& info, std::string_view name) {
    for (const AckeeFieldInfo& f : std::span(info.fields, info.field_count)) {
        if (name == f.name) {
            return &f;
        }
    }
    return nullptr;
}

struct AlignedDelete {
    std::size_t align;
    void operator()(void* p) const { ::operator delete(p, std::align_val_t{align}); }
};

std::unique_ptr<void, AlignedDelete> allocate(const AckeeComponentInfo& info) {
    return {::operator new(static_cast<std::size_t>(info.size), std::align_val_t{static_cast<std::size_t>(info.align)}),
            AlignedDelete{static_cast<std::size_t>(info.align)}};
}

} // namespace

int main() {
    const AckeeModuleDesc* desc = ackee_module_init(&g_api);
    check(desc != nullptr, "module init succeeds");
    if (desc == nullptr) {
        return 1;
    }
    check(ackee_module_init(&g_api) == desc, "init is idempotent");
    check(desc->abi_major == ACKEE_API_VERSION_MAJOR && desc->abi_minor == ACKEE_API_VERSION_MINOR, "abi version");
    check(std::string_view(desc->name) == "sdk_behavior", "module name from ACKEE_MODULE_NAME");
    check(desc->language == ACKEE_LANGUAGE_CPP, "language");
    check(desc->language_version == static_cast<std::uint32_t>(ACKEE_CPLUSPLUS), "language version");
    check(desc->language_version >= 202002, "C++20 or newer");
    check(desc->component_count == 6,
          "Mover, Gameplay, Networked, Empty, Rigged and Reflected registered; OutsideAccess skipped");
    check(find(*desc, "OutsideAccess") == nullptr, "component with a throwing constructor is skipped");
    check(!g_engine.logs.empty() && g_engine.logs.front().find("OutsideAccess") != std::string::npos,
          "skipped component is reported");

    // Reflection.
    const AckeeComponentInfo* mover = find(*desc, "Mover");
    check(mover != nullptr, "Mover registered");
    if (mover == nullptr) {
        return 1;
    }
    check(mover->size == sizeof(Mover) && mover->align == alignof(Mover), "size and alignment");
    check(mover->field_count == 5, "five reflected properties (the std::string is not reflected)");
    const AckeeFieldInfo* speed = field(*mover, "speed");
    const AckeeFieldInfo* direction = field(*mover, "direction");
    check(speed != nullptr && speed->type_ == ACKEE_PROPERTY_F32, "speed is f32");
    check(direction != nullptr && direction->type_ == ACKEE_PROPERTY_VEC3, "direction is vec3");
    check(field(*mover, "explode") != nullptr && field(*mover, "explode")->type_ == ACKEE_PROPERTY_BOOL, "bool");
    check(field(*mover, "ticks")->type_ == ACKEE_PROPERTY_I32, "i32");
    check(field(*mover, "elapsed_seen")->type_ == ACKEE_PROPERTY_F64, "f64");
    check(find(*desc, "Empty") != nullptr && find(*desc, "Empty")->field_count == 0, "empty component");

    // Construct in host-allocated memory and read properties through reflection offsets.
    auto memory = allocate(*mover);
    check(mover->construct(memory.get()) == ACKEE_OK, "construct");
    auto* bytes = static_cast<const unsigned char*>(memory.get());
    float speed_value = 0.0f;
    std::memcpy(&speed_value, bytes + speed->offset, sizeof(float));
    check(speed_value == 2.0f, "default property value readable at reflected offset");
    ackee::Vec3 dir_value{};
    std::memcpy(&dir_value, bytes + direction->offset, sizeof(ackee::Vec3));
    check(dir_value == ackee::Vec3{1.0f, 0.0f, 0.0f}, "vec3 property readable at reflected offset");

    // Write a property the way a hot reload would restore it.
    const float restored = 5.0f;
    std::memcpy(static_cast<unsigned char*>(memory.get()) + speed->offset, &restored, sizeof(float));

    AckeeContext ctx{&g_api, &g_engine, AckeeEntity{7, 3}};
    check(mover->on_begin_play(memory.get(), &ctx) == ACKEE_OK, "begin play");
    check(g_engine.transform.translation.y == 10.0f, "TransformRef wrote back via operator->");
    check(mover->on_tick(memory.get(), &ctx, 0.5f) == ACKEE_OK, "tick");
    check(std::fabs(g_engine.transform.translation.x - 2.5f) < 1e-6f, "moved by restored speed * dt");

    auto* object = static_cast<Mover*>(memory.get());
    check(object->ticks == 1, "ticks incremented through Property::operator+=");
    check(object->elapsed_seen == 42.5, "engine call went through the context");
    check(object->name.size() > 40, "non-reflected members intact");

    // Exceptions are contained and logged.
    object->explode = true;
    check(mover->on_tick(memory.get(), &ctx, 0.5f) == ACKEE_ERROR, "exception becomes ACKEE_ERROR");
    check(!g_engine.logs.empty() && g_engine.logs.back().find("Mover::on_tick threw: boom") != std::string::npos,
          "exception message logged");

    // ABI 1.10: the physical camera, and the global material parameters.
    {
        RenderProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        const ackee::Entity camera{AckeeEntity{7, 1}};
        check(probe.focus(camera, 4.5f) && g_render.focus == 4.5f,
              "set_camera_focus passes the distance through");
        check(probe.compensate(camera, -1.5f) && g_render.compensation == -1.5f,
              "set_camera_exposure_compensation passes the stops through");
        g_render.has_camera = false;
        check(!probe.focus(camera, 4.5f), "a camera with no lens cannot be focused");
        g_render.has_camera = true;

        const float wetness[4]{0.25f, 0.5f, 0.75f, 1.0f};
        const std::array<float, 4> expected{0.25f, 0.5f, 0.75f, 1.0f};
        check(probe.write("wetness", wetness) && g_render.parameter == "wetness" &&
                  g_render.value == expected,
              "set_material_parameter passes the name and the four floats");
        check(probe.read("wetness") == expected, "material_parameter reads one back");
        check(probe.read("dustiness") == std::array<float, 4>{1.0f, 1.0f, 1.0f, 1.0f},
              "a parameter nobody has set reads as ones");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.11 to 1.13: what a game with a front end needs.
    {
        FrontEndProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        check(probe.set_graphics("render_scale", 0.5f) && probe.graphics("render_scale") == 0.5f,
              "a graphics setting is set and read back by name");
        check(!probe.set_graphics("no_such_setting", 1.0f) && probe.graphics("no_such_setting") == 0.0f,
              "an unknown graphics setting writes false and reads 0");
        // Phase 22's upscalers are more names through the same two calls, not more ABI.
        check(probe.set_graphics("anti_aliasing", 3.0f) && probe.graphics("anti_aliasing") == 3.0f,
              "an upscaler is chosen by name");
        check(probe.set_graphics("upscaler_quality", 2.0f) &&
                  probe.graphics("upscaler_quality") == 2.0f,
              "its quality mode is set and read back by name");
        check(probe.set_graphics("sharpness", 0.25f) && probe.graphics("sharpness") == 0.25f,
              "so is its sharpness");
        check(!probe.set_graphics("upscaler_available_fsr", 0.0f) &&
                  probe.graphics("upscaler_available_fsr") == 1.0f,
              "whether an upscaler is available is read, not written");
        check(probe.set_resolution(1280, 720) && probe.resolution().x == 1280.0f &&
                  probe.resolution().y == 720.0f,
              "set_resolution asks the window for a size");
        g_front.has_window = false;
        check(!probe.set_resolution(640, 360), "without a window there is nothing to resize");
        g_front.has_window = true;

        const ackee::Vec2 moved = probe.mouse_delta();
        check(moved.x == 3.0f && moved.y == -2.0f, "mouse_delta is the raw motion");
        probe.capture_mouse(true);
        check(g_front.captured, "capture_mouse reaches the engine");

        check(probe.save_exists("slot1") && !probe.save_exists("slot2"),
              "save_exists tells a filled slot from an empty one");
        check(probe.save_peek("slot1", "score") == 4250.0, "save_peek reads a global out of a save");
        check(probe.save_peek("slot1", "missing") == 0.0, "a global the save lacks reads as 0");
        check(!probe.save_peek("slot2", "score").has_value(), "an empty slot has nothing to peek at");

        check(!probe.setting("volume").has_value(), "a setting nobody stored is nothing, not 0");
        probe.set_setting("volume", 0.0);
        check(probe.setting("volume") == 0.0, "a stored zero is a zero");
        probe.set_setting("volume", 0.8);
        check(probe.setting("volume") == 0.8, "set_setting reads back at once");
        probe.clear_setting("volume");
        check(!probe.setting("volume").has_value(), "clear_setting forgets it");

        probe.reload_scene();
        check(g_front.reloaded, "reload_scene reaches the engine");
        check(probe.load_scene("levels/two.ron"), "load_scene is accepted");
        check(g_front.scene_loaded == "levels/two.ron", "load_scene reaches the engine with its path");
        check(!probe.load_scene(""), "an empty path is refused");
        probe.quit();
        check(g_front.quit, "quit reaches the engine");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.14: characters. The context's entity (7) is the character; entity 8 has none of it.
    {
        CharacterProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        const ackee::Entity hero{AckeeEntity{7, 3}};
        const ackee::Entity nobody{AckeeEntity{8, 1}};
        check(probe.has_characters(), "the fake host is ABI 1.14 or newer");

        // One call per parameter type, through the tagged union.
        check(probe.set_animation_parameter(hero, "Speed", 3.2f) &&
                  probe.animation_parameter(hero, "Speed")->as_float() == 3.2f,
              "a float parameter is set and read back");
        check(probe.set_animation_parameter(hero, "Crouching", true) &&
                  probe.animation_parameter(hero, "Crouching")->as_bool() == true,
              "a bool parameter");
        check(probe.set_animation_parameter(hero, "Stance", std::int32_t{2}) &&
                  probe.animation_parameter(hero, "Stance")->as_int() == 2,
              "an int parameter");
        check(probe.set_animation_parameter(hero, "Aim", ackee::Vec3{0.0f, 1.0f, 2.0f}) &&
                  probe.animation_parameter(hero, "Aim")->as_vec3() == ackee::Vec3{0.0f, 1.0f, 2.0f},
              "a vector parameter");
        check(probe.set_animation_parameter(hero, "Weapon", "Rifle") &&
                  probe.animation_parameter(hero, "Weapon")->as_text() == "Rifle",
              "a text parameter, which is how an enumerator is named");
        check(probe.animation_parameter(hero, "Speed")->as_bool() == std::nullopt,
              "a parameter read as the wrong type is nothing, not a zero");
        check(!probe.set_animation_parameter(hero, "NoSuchParameter", 1.0f) &&
                  !probe.animation_parameter(hero, "NoSuchParameter"),
              "a name the graph has not got");
        check(!probe.set_animation_parameter(nobody, "Speed", 1.0f) && !probe.animation_parameter(nobody, "Speed"),
              "an entity with no animation graph");

        check(probe.play_animation_graph(hero, "characters/swimming.animgraph.ron") &&
                  g_character.graph == "characters/swimming.animgraph.ron",
              "play_animation_graph passes the path through");
        check(!probe.play_animation_graph(hero, "characters/missing.animgraph.ron"),
              "a graph that will not load leaves the old one");
        check(probe.animation_state(hero, "Locomotion") == "Idle", "animation_state reads the machine's state");
        check(!probe.animation_state(hero, "NoSuchMachine") && !probe.animation_state(nobody, "Locomotion"),
              "no machine, no state");

        check(probe.ik_target(hero, "RightHand", {1.0f, 2.0f, 3.0f}, std::nullopt, 0.75f) &&
                  g_character.ik_chain == "RightHand" && g_character.ik_position == ackee::Vec3{1.0f, 2.0f, 3.0f} &&
                  g_character.ik_weight == 0.75f && !g_character.ik_rotated,
              "ik_target without a rotation passes a null one");
        check(probe.ik_target(hero, "RightHand", {1.0f, 2.0f, 3.0f}, ackee::Quat::identity(), 1.0f) &&
                  g_character.ik_rotated,
              "ik_target with a rotation passes it");
        check(!probe.ik_target(hero, "Tail", {}, std::nullopt, 1.0f), "a chain the rig has not got");
        check(probe.ik_target_socket(hero, "LeftHand", nobody, "Grip", 0.5f) && g_character.ik_socket == "Grip" &&
                  g_character.ik_socket_other.index == 8,
              "ik_target_socket names the other entity's socket");
        check(probe.clear_ik_target(hero, "RightHand") && g_character.ik_chain.empty(), "clear_ik_target releases it");
        check(probe.look_at(hero, "Head", {0.0f, 1.6f, -4.0f}, 1.0f) && g_character.look_chain == "Head" &&
                  g_character.look_target == ackee::Vec3{0.0f, 1.6f, -4.0f},
              "look_at passes the world point");
        check(probe.clear_look_at(hero, "Head") && g_character.look_chain.empty(), "clear_look_at stops it");
        check(probe.set_foot_placement(hero, true) && g_character.feet && !probe.set_foot_placement(nobody, true),
              "foot placement on a rig, and nothing without one");

        const auto socket = probe.socket_transform(hero, "RightHand");
        check(socket && socket->position == ackee::Vec3{0.3f, 1.2f, 0.1f} && socket->rotation.w == 1.0f,
              "socket_transform reads the world position and rotation");
        check(!probe.socket_transform(hero, "NoSuchSocket"), "a name that is neither joint nor socket");

        check(probe.set_morph_weight(hero, "browInnerUp", 0.4f) && probe.morph_weight(hero, "browInnerUp") == 0.4f,
              "a blendshape is held by name and read back");
        check(probe.set_morph_weight(hero, "browInnerUp", -1.0f) && probe.morph_weight(hero, "browInnerUp") == 0.0f,
              "a negative weight gives the target back");
        check(!probe.set_morph_weight(hero, "noSuchShape", 1.0f) && probe.morph_weight(nobody, "browInnerUp") == 0.0f,
              "a target the model has not got reads zero");
        check(probe.set_face_weight(hero, "jawOpen", 0.8f) && g_character.face.at("jawOpen") == 0.8f,
              "an ARKit shape is held over whatever is playing");
        check(!probe.set_face_weight(hero, "notAnArkitShape", 0.5f), "only the fifty-two shapes");
        check(probe.play_face_performance(hero, "faces/line1.facecap.ron", true) &&
                  g_character.performance == "faces/line1.facecap.ron" && g_character.performance_looping,
              "play_face_performance passes the path and the loop");
        check(probe.stop_face(hero) && g_character.performance.empty(), "stop_face falls back to blinking");
        check(!probe.stop_face(nobody), "an entity with no face");
        check(probe.set_character_variant(hero, "Winter") && g_character.variant == "Winter",
              "set_character_variant wears one");
        check(!probe.set_character_variant(hero, "NoSuchVariant"), "a variant the model has not got");

        const std::vector<ackee::AnimationEvent> events = probe.animation_events(hero);
        check(events.size() == 2 && events[0] == ackee::AnimationEvent{"Walk", "Footstep"} &&
                  events[1] == ackee::AnimationEvent{"Walk", "Shout"},
              "animation_events reads the clip and the name of each, in the order they fired");
        check(probe.animation_events(hero) == events, "and reading them again takes none of them away");
        check(probe.animation_event_fired(hero, "Footstep") && !probe.animation_event_fired(hero, "Reload"),
              "animation_event_fired asks for one by name");
        check(probe.animation_events(nobody).empty() && !probe.animation_event_fired(nobody, "Footstep"),
              "an entity with no animation graph fired nothing");

        // The weather: one wind for the world, so it takes no entity at all.
        check(probe.wind() == ackee::Vec3{}, "the wind starts as still air");
        check(probe.set_wind(ackee::Vec3{-0.5f, 0.0f, 2.2f}) && probe.wind() == ackee::Vec3{-0.5f, 0.0f, 2.2f},
              "set_wind blows and wind reads it back");
        check(!probe.set_wind(ackee::Vec3{std::numeric_limits<float>::infinity(), 0.0f, 0.0f}),
              "a wind that is not finite is refused");
        check(probe.wind() == ackee::Vec3{-0.5f, 0.0f, 2.2f}, "and leaves the wind as it was");
        check(probe.set_wind(ackee::Vec3{}), "and still air is a wind like any other");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.15: the weather, the clock, the sun, this step's events and looping sounds. None
    // of these takes an entity: there is one weather for the world.
    {
        WeatherProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        check(probe.has_weather(), "the fake host is ABI 1.15 or newer");

        const std::optional<ackee::Weather> now = probe.weather();
        check(now.has_value(), "a scene with weather has weather to read");
        check(now->time_of_day == 18.5f && now->date == 172 && now->latitude == 51.5f,
              "the clock and the place come through");
        check(now->precipitation == ackee::Precipitation::Rain && now->wind_speed == 6.0f,
              "the kind and the fields come through");
        check(probe.time_of_day() == 18.5f, "time_of_day agrees with the state");
        check(probe.sun_direction().y < 0.0f, "the sun is below the horizon at half past six");

        // Read, change what the game cares about, set it back.
        ackee::Weather storm = *now;
        storm.cloud_cover = 1.0f;
        storm.wind_speed = 22.0f;
        storm.precipitation = ackee::Precipitation::Snow;
        check(probe.set_weather(storm, 90.0f), "the weather is set over ninety seconds");
        check(g_weather.seconds == 90.0f, "the transition time went through");
        check(probe.weather()->wind_speed == 22.0f && probe.weather()->cloud_cover == 1.0f,
              "the fields the game changed are what it reads back");
        check(probe.weather()->precipitation == ackee::Precipitation::Snow, "and the kind");
        check(probe.weather()->latitude == 51.5f, "and the ones it did not are unchanged");

        storm.temperature = std::numeric_limits<float>::quiet_NaN();
        check(!probe.set_weather(storm, 1.0f), "a field that is not a number sets nothing");
        check(probe.weather()->wind_speed == 22.0f, "and leaves the weather as it was");

        check(probe.set_weather_preset("blizzard", 30.0f) && g_weather.preset == "blizzard" &&
                  g_weather.preset_seconds == 30.0f,
              "a preset goes through by name");
        check(!probe.set_weather_preset("nonesuch", 1.0f), "a preset that will not load is false");
        check(probe.set_time_of_day(6.25f) && probe.time_of_day() == 6.25f, "the clock moves");
        check(!probe.set_time_of_day(std::numeric_limits<float>::infinity()),
              "an hour that is not a number is refused");

        // A client owns none of it and is told so rather than quietly corrected a second later.
        g_weather.authority = false;
        check(!probe.set_weather(*now, 1.0f) && !probe.set_weather_preset("storm", 1.0f) &&
                  !probe.set_time_of_day(1.0f),
              "without authority every setter is false");
        check(probe.weather().has_value() && probe.time_of_day() == 6.25f,
              "but reading is the same on every machine");
        g_weather.authority = true;

        // The events of this step, polled.
        const std::vector<ackee::WeatherEvent> events = probe.weather_events();
        check(events.size() == 2, "both events of the step");
        check(events[0].kind == ackee::WeatherEventKind::Changed && events[0].tick == 40, "the change");
        check(events[1].kind == ackee::WeatherEventKind::Lightning &&
                  events[1].position == ackee::Vec3{300.0f, 0.0f, -400.0f} && events[1].distance == 500.0f &&
                  events[1].tick == 41,
              "the bolt, with where it struck and how far off");
        check(probe.weather_changed(), "weather_changed sees the change");
        check(probe.lightning_struck().has_value() && *probe.lightning_struck() == 500.0f,
              "lightning_struck gives the nearest bolt's distance");
        check(probe.weather_events().size() == 2, "reading takes nothing away");

        // Loops: a handle back at once, changed and stopped by it.
        const ackee::Sound wind_bed = probe.play_loop("sounds/wind.ogg", 0.4f);
        check(wind_bed.is_valid() && g_weather.started.back() == "sounds/wind.ogg", "a loop starts");
        check(g_weather.loops.at(wind_bed.handle) == 0.4f, "at the volume it was given");
        probe.set_loop_volume(wind_bed, 0.9f);
        check(g_weather.loops.at(wind_bed.handle) == 0.9f, "and its volume can be changed");
        probe.set_loop_volume(ackee::Sound{}, 1.0f);
        check(g_weather.loops.size() == 1, "a handle that names no loop changes nothing");
        probe.stop_loop(wind_bed, 2.0f);
        check(g_weather.loops.empty() && g_weather.stopped.back() == std::pair{wind_bed.handle, 2.0f},
              "and it stops with its fade");
        probe.stop_loop(wind_bed, 0.0f);
        check(g_weather.stopped.size() == 1, "stopping twice is safe");

        // A scene with no weather answers as a game with no weather should.
        g_weather.present = false;
        check(!probe.weather().has_value() && probe.time_of_day() == 0.0f &&
                  probe.sun_direction() == ackee::Vec3{} && !probe.set_weather(*now, 1.0f),
              "a scene with no weather has none to read or set");
        g_weather.present = true;
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    check(mover->on_end_play(memory.get(), &ctx) == ACKEE_OK, "end play");
    check(g_engine.despawned.size() == 1 && g_engine.despawned[0].index == 7, "despawn used the context entity");
    mover->destruct(memory.get());

    // ABI 1.1 wrappers.
    const AckeeComponentInfo* gameplay = find(*desc, "Gameplay");
    check(gameplay != nullptr, "Gameplay registered");
    auto gameplay_memory = allocate(*gameplay);
    check(gameplay->construct(gameplay_memory.get()) == ACKEE_OK, "construct gameplay");
    check(gameplay->on_tick(gameplay_memory.get(), &ctx, 0.016f) == ACKEE_OK, "gameplay tick");
    check(static_cast<Gameplay*>(gameplay_memory.get())->ok.get(), "all ABI 1.1 wrappers returned the expected values");
    check(g_score == 1.0 && g_status == "status line", "globals and status text");
    check(static_cast<Gameplay*>(gameplay_memory.get())->media_ok, "all ABI 1.2 wrappers returned the expected values");
    check(static_cast<Gameplay*>(gameplay_memory.get())->physics_ok, "all ABI 1.5 wrappers returned the expected values");
    check(static_cast<Gameplay*>(gameplay_memory.get())->ragdoll_ok, "all ABI 1.6 wrappers returned the expected values");
    check(static_cast<Gameplay*>(gameplay_memory.get())->terrain_ok, "all ABI 1.8 wrappers returned the expected values");
    check(g_media.text == "Score" && g_media.align == ACKEE_ALIGN_RIGHT, "ui text and alignment");
    check(g_media.rect.height == 40.0f && g_media.color.g == 0.5f, "ui rect and color");
    check(g_media.burst == 12 && g_media.animation == "Walk", "particles and animation");
    check(g_media.profile_depth == 0, "profile scope closed");
    gameplay->destruct(gameplay_memory.get());

    // ABI 1.7: networking wrappers, RPCs by member pointer, and the new callbacks.
    const AckeeComponentInfo* networked = find(*desc, "Networked");
    check(networked != nullptr && desc->ext != nullptr, "Networked registered");
    if (networked != nullptr && desc->ext != nullptr) {
        const auto index = static_cast<std::size_t>(networked - desc->components);
        const AckeeComponentExt& ext = desc->ext->component_ext[index];
        check(ext.function_count == 3 &&
                  ext.functions[0].flags == (ACKEE_FUNCTION_RPC_SERVER | ACKEE_FUNCTION_RELIABLE) &&
                  ext.functions[1].flags == ACKEE_FUNCTION_RPC_MULTICAST && ext.functions[2].flags == 0,
              "ACKEE_RPC flags");
        check(ext.on_rep_notify != nullptr && ext.on_client_connected != nullptr &&
                  ext.on_client_disconnected != nullptr,
              "networking callbacks exported");
        auto networked_memory = allocate(*networked);
        check(networked->construct(networked_memory.get()) == ACKEE_OK, "construct networked");
        check(networked->on_tick(networked_memory.get(), &ctx, 0.016f) == ACKEE_OK, "networked tick");
        auto* n = static_cast<Networked*>(networked_memory.get());
        check(n->ok, "all ABI 1.7 wrappers returned the expected values");
        check(g_rpc_calls == "Networked.fire;Networked.hop;Networked.plain;Other.remote;",
              "rpc() named each function");
        const char field_name[] = "health";
        check(ext.on_rep_notify(networked_memory.get(), &ctx, AckeeStr{field_name, 6}) == ACKEE_OK &&
                  n->notified == "health",
              "on_rep_notify gets the property name");
        check(ext.on_client_connected(networked_memory.get(), &ctx, 3) == ACKEE_OK && n->connected == 3,
              "on_client_connected");
        check(ext.on_client_disconnected(networked_memory.get(), &ctx, 8) == ACKEE_OK && n->disconnected == 8,
              "on_client_disconnected");
        networked->destruct(networked_memory.get());
    }

    // ABI 1.3: the extension table parallels the components and carries on_fixed_tick.
    check(desc->ext != nullptr && desc->ext->struct_size == sizeof(AckeeModuleExt) &&
              desc->ext->component_ext_size == sizeof(AckeeComponentExt) && desc->ext->component_ext != nullptr,
          "module extension table");
    const AckeeComponentInfo* rigged = find(*desc, "Rigged");
    check(rigged != nullptr, "Rigged registered");
    if (rigged != nullptr && desc->ext != nullptr) {
        const auto index = static_cast<std::size_t>(rigged - desc->components);
        const AckeeComponentExt& ext = desc->ext->component_ext[index];
        check(ext.on_fixed_tick != nullptr, "on_fixed_tick exported");
        // ABI 1.49: what `ACKEE_REQUIRE` declared, in order.
        check(ext.requirement_count == 2 && ext.requirement_size == sizeof(AckeeRequirementInfo) &&
                  ext.requirements != nullptr &&
                  std::string_view(ext.requirements[0].required.data, ext.requirements[0].required.length) ==
                      "Mover" &&
                  std::string_view(ext.requirements[1].required.data, ext.requirements[1].required.length) ==
                      "Transform",
              "Rigged's requirements");
        const AckeeComponentExt& mover_ext = desc->ext->component_ext[static_cast<std::size_t>(mover - desc->components)];
        check(mover_ext.requirement_count == 0 && mover_ext.requirements == nullptr, "Mover requires nothing");
        auto rigged_memory = allocate(*rigged);
        check(rigged->construct(rigged_memory.get()) == ACKEE_OK, "construct rigged");
        check(ext.on_fixed_tick(rigged_memory.get(), &ctx, 0.02f) == ACKEE_OK, "fixed tick");
        auto* r = static_cast<Rigged*>(rigged_memory.get());
        check(r->fixed_ticks == 1 && r->hierarchy_ok, "all ABI 1.3 wrappers returned the expected values");
        rigged->destruct(rigged_memory.get());
    }

    // ABI 1.4: property metadata, enums, structs, functions and events.
    const AckeeComponentInfo* reflected = find(*desc, "Reflected");
    check(reflected != nullptr, "Reflected registered");
    if (reflected != nullptr && desc->ext != nullptr) {
        const AckeeModuleExt& module_ext = *desc->ext;
        check(module_ext.struct_size == sizeof(AckeeModuleExt) && module_ext.enum_count == 1 &&
                  module_ext.struct_count == 1,
              "one enum and one struct registered");
        const AckeeEnumInfo& level_info = module_ext.enums[0];
        check(std::string_view(level_info.name) == "Level" && level_info.value_count == 2 &&
                  std::string_view(level_info.values[1].name) == "High" && level_info.values[1].value == 5,
              "enum names and values");
        const AckeeStructInfo& point_info = module_ext.structs[0];
        check(std::string_view(point_info.name) == "Point" && point_info.field_count == 2 &&
                  point_info.size == sizeof(Point) && std::string_view(point_info.fields[1].name) == "label" &&
                  point_info.fields[1].type_ == ACKEE_PROPERTY_STRING &&
                  (point_info.field_ext[0].flags & ACKEE_FIELD_HAS_RANGE) != 0 &&
                  point_info.field_ext[0].range_min == -1.0,
              "struct fields and metadata");

        const auto index = static_cast<std::size_t>(reflected - desc->components);
        const AckeeComponentExt& ext = desc->ext->component_ext[index];
        check(reflected->field_count == 7 && ext.field_ext != nullptr && ext.field_ext_size == sizeof(AckeeFieldExt),
              "seven properties with metadata");
        const auto field_index = [&](std::string_view name) {
            for (std::uint32_t i = 0; i < reflected->field_count; ++i) {
                if (name == reflected->fields[i].name) {
                    return static_cast<std::size_t>(i);
                }
            }
            return std::size_t{0};
        };
        const AckeeFieldExt& title_ext = ext.field_ext[field_index("title")];
        check((title_ext.flags & ACKEE_FIELD_REPLICATED) != 0 && std::string_view(title_ext.tooltip) == "Shown on top",
              "flags and tooltip");
        const AckeeFieldExt& level_ext = ext.field_ext[field_index("level")];
        check(reflected->fields[field_index("level")].type_ == ACKEE_PROPERTY_ENUM &&
                  std::string_view(level_ext.type_name) == "Level" && (level_ext.flags & ACKEE_FIELD_REP_NOTIFY) != 0 &&
                  std::string_view(level_ext.notify) == "on_level",
              "enum property with notify");
        const AckeeFieldExt& points_ext = ext.field_ext[field_index("points")];
        check(reflected->fields[field_index("points")].type_ == ACKEE_PROPERTY_ARRAY &&
                  points_ext.element_type == ACKEE_PROPERTY_STRUCT && std::string_view(points_ext.type_name) == "Point",
              "array of structs");
        const AckeeFieldExt& triple_ext = ext.field_ext[field_index("triple")];
        check(reflected->fields[field_index("triple")].type_ == ACKEE_PROPERTY_FIXED_ARRAY &&
                  triple_ext.array_length == 3 && triple_ext.element_type == ACKEE_PROPERTY_I32 &&
                  (triple_ext.flags & ACKEE_FIELD_TRANSIENT) != 0,
              "fixed array");
        const AckeeFieldExt& icon_ext = ext.field_ext[field_index("icon")];
        check(reflected->fields[field_index("icon")].type_ == ACKEE_PROPERTY_ASSET &&
                  std::string_view(icon_ext.category) == "Look",
              "asset path with category");

        check(ext.function_count == 3 && ext.event_count == 1, "three functions and one event");
        const AckeeFunctionInfo& add = ext.functions[0];
        check(std::string_view(add.name) == "add" && add.flags == ACKEE_FUNCTION_PURE && add.param_count == 2 &&
                  std::string_view(add.params[1].name) == "b" && add.params[1].type_ == ACKEE_PROPERTY_I32 &&
                  add.return_type == ACKEE_PROPERTY_I32,
              "function signature");
        const AckeeFunctionInfo& raise = ext.functions[1];
        check(raise.return_type == ACKEE_PROPERTY_ENUM && std::string_view(raise.return_type_name) == "Level" &&
                  std::string_view(raise.params[0].type_name) == "Level",
              "enum parameters and results");
        const AckeeEventInfo& greeted = ext.events[0];
        check(std::string_view(greeted.name) == "greeted" && greeted.param_count == 2 &&
                  greeted.params[0].type_ == ACKEE_PROPERTY_STRING && greeted.params[1].type_ == ACKEE_PROPERTY_ENUM,
              "event signature");

        // Construct with the fake allocator and call functions through the table.
        auto reflected_memory = allocate(*reflected);
        check(reflected->construct(reflected_memory.get()) == ACKEE_OK, "construct reflected");
        auto* r = static_cast<Reflected*>(reflected_memory.get());
        check(r->title.get() == "hello" && r->tags->size() == 2 && r->tags.get()[1] == "b" &&
                  r->point->label.get() == "origin" && r->triple.get()[2] == 3,
              "string, array and struct defaults");
        r->tags->push_back("c");
        r->points->push_back(Point{});
        r->points->emplace_back();
        r->points.get()[1].label = "second";
        ackee::Array<ackee::String> copy = r->tags.get();
        check(copy.size() == 3 && copy[2] == "c" && r->points->size() == 2 && r->points.get()[0].label.get() == "origin" &&
                  r->points.get()[1].label.get() == "second",
              "arrays grow, copy and hold structs");
        r->tags->pop_back();
        check(r->tags->size() == 2, "pop");

        AckeeValue args[2]{};
        args[0].type_ = ACKEE_PROPERTY_I32;
        args[0].data.i32_ = 40;
        args[1].type_ = ACKEE_PROPERTY_I32;
        args[1].data.i32_ = 2;
        AckeeValue out{};
        check(add.invoke(reflected_memory.get(), &ctx, args, 2, &out) == ACKEE_OK && out.type_ == ACKEE_PROPERTY_I32 &&
                  out.data.i32_ == 42,
              "invoke returns the result");
        check(add.invoke(reflected_memory.get(), &ctx, args, 1, &out) == ACKEE_ERROR, "wrong argument count is refused");
        AckeeValue level_arg{};
        level_arg.type_ = ACKEE_PROPERTY_ENUM;
        level_arg.data.i32_ = 1;
        check(raise.invoke(reflected_memory.get(), &ctx, &level_arg, 1, &out) == ACKEE_OK && out.data.i32_ == 5, "enum result");
        level_arg.data.i32_ = 2;
        check(raise.invoke(reflected_memory.get(), &ctx, &level_arg, 1, &out) == ACKEE_ERROR, "unknown enum value is refused");
        AckeeValue who{};
        who.type_ = ACKEE_PROPERTY_STRING;
        who.data.string = AckeeStr{"Ferris", 6};
        check(ext.functions[2].invoke(reflected_memory.get(), &ctx, &who, 1, &out) == ACKEE_OK && out.type_ == 0 &&
                  r->title.get() == "Ferris",
              "void function with a string argument");
        check(g_calls.event == "greeted" && g_calls.event_text == "Ferris" && g_calls.event_level == 5,
              "emit_event passes typed arguments");
        ackee::detail::ComponentAccess::set_context(*r, &ctx);
        const auto answer = r->ask_other();
        ackee::detail::ComponentAccess::set_context(*r, nullptr);
        check(answer == 42 && g_calls.function == "Other.answer" && g_calls.argument == 1.5f,
              "call_function passes arguments and reads the result");
        reflected->destruct(reflected_memory.get());
    }

    // ABI 1.17: gamepads, on this host and on one from before them.
    {
        PadProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        check(probe.has_pads(), "the fake host is ABI 1.17 or newer");
        check(probe.pad_count() == 1 && probe.pad_connected(), "one pad, the player's");
        check(probe.pad_connected(ackee::Pad::slot(2)) && !probe.pad_connected(ackee::Pad::slot(0)),
              "a pad by its slot");
        check(probe.pad_down(ackee::PadButton::South) && !probe.pad_down(ackee::PadButton::West),
              "pad_down reads the player's pad");
        check(probe.pad_pressed(ackee::PadButton::North) && !probe.pad_pressed(ackee::PadButton::South),
              "pad_pressed is this frame's presses");
        check(probe.pad_released(ackee::PadButton::East), "pad_released is this frame's releases");
        check(!probe.pad_down(ackee::PadButton::South, ackee::Pad::slot(5)),
              "a pad that is not there holds nothing");
        check(probe.pad_axis(ackee::PadAxis::RightTrigger) == 0.5f, "pad_axis reads a trigger");
        const ackee::Vec2 stick = probe.pad_stick(ackee::PadStick::Left);
        check(stick.x == 0.6f && stick.y == 0.8f, "pad_stick is the stick's vector");
        check(probe.pad_family() == ackee::PadFamily::PlayStation, "the pad's family, for prompts");
        check(!probe.pad_family(ackee::Pad::slot(5)).has_value(), "no pad, no family");
        check(probe.rumble(0.75f, 0.25f, 0.2f) && g_pads.strong == 0.75f && g_pads.weak == 0.25f &&
                  g_pads.seconds == 0.2f,
              "rumble reaches the engine with both motors");
        check(!probe.rumble(1.0f, 1.0f, 1.0f, ackee::Pad::slot(5)), "no pad, no rumble");
        probe.set_pad_deadzones(0.2f, 0.4f);
        check(g_pads.stick_deadzone == 0.2f && g_pads.trigger_threshold == 0.4f,
              "set_pad_deadzones reaches the engine");
        check(probe.last_input_device() == ackee::InputDevice::Gamepad,
              "the device the player last touched");
        check(probe.binding_names("Jump", ackee::InputDevice::Gamepad) ==
                  std::vector<std::string>{"PadSouth"},
              "a binding's name on the pad");
        check(probe.binding_names("Jump", ackee::InputDevice::KeyboardMouse) ==
                  std::vector<std::string>{"Space"},
              "and on the keyboard");
        check(probe.binding_names("Long", ackee::InputDevice::Gamepad).at(0).size() == 66,
              "a long name is read whole");
        check(probe.binding_names("Nothing", ackee::InputDevice::Gamepad).empty(),
              "an unbound action has no names");
        check(probe.mouse_wheel().y == -2.0f && probe.mouse_wheel().x == 0.0f,
              "mouse_wheel is this frame's wheel, in lines");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);

        // A host from before 1.17 has none of these calls; the SDK must not reach for them.
        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_GAMEPAD_MINOR - 1;
        old_api.pad_count = nullptr;
        old_api.pad_connected = nullptr;
        old_api.pad_button_down = nullptr;
        old_api.pad_stick = nullptr;
        old_api.pad_rumble = nullptr;
        old_api.last_input_device = nullptr;
        old_api.input_binding_name = nullptr;
        old_api.mouse_wheel = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        const std::uint32_t rumbles = g_pads.rumbled;
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_pads() && probe.pad_count() == 0 && !probe.pad_connected() &&
                  !probe.pad_down(ackee::PadButton::South),
              "an older host has no pads");
        check(probe.pad_stick(ackee::PadStick::Left).x == 0.0f && !probe.rumble(1.0f, 1.0f, 1.0f) &&
                  g_pads.rumbled == rumbles,
              "and nothing rumbles");
        check(probe.last_input_device() == ackee::InputDevice::KeyboardMouse &&
                  probe.binding_names("Jump", ackee::InputDevice::Gamepad).empty() &&
                  probe.mouse_wheel().y == 0.0f,
              "and the keyboard is all there is, without a wheel");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.18: navigation, on this host and on one from before it.
    {
        NavProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        check(probe.has_navigation(), "the fake host is ABI 1.18 or newer");
        const auto hollow = probe.nav_agent("hollow");
        check(hollow.has_value() && hollow->raw() == 0 && probe.nav_agent("wisp")->raw() == 1,
              "agent types by name");
        check(!probe.nav_agent("nobody").has_value(), "an agent type the scene has not got");
        const auto path = probe.nav_path(*hollow, ackee::Vec3{0.0f, 0.0f, 0.0f}, ackee::Vec3{10.0f, 3.0f, 0.0f});
        check(path.has_value() && path->points.size() == 3 && !path->partial && path->version == 3,
              "a path, complete, at the version it was found");
        check(path->points[1].link.has_value() && path->points[1].link->kind == ackee::NavLinkKind::Ladder &&
                  path->points[1].link->entity == ackee::Entity{AckeeEntity{9, 1}},
              "a link point carries its kind and entity");
        check(!path->points[0].link.has_value() && path->points[2].position.x == 10.0f,
              "the other points are plain");
        check(path->length() > 10.0f, "a path measures itself");
        const std::uint32_t calls = g_nav.path_calls;
        const auto longer = probe.nav_path(*hollow, ackee::Vec3{}, ackee::Vec3{200.0f, 0.0f, 0.0f});
        check(longer.has_value() && longer->points.size() == 40 && g_nav.path_calls == calls + 2,
              "a long path is asked for again with room for it");
        check(probe.nav_path(*hollow, ackee::Vec3{}, ackee::Vec3{1.0f, -1.0f, 0.0f})->partial,
              "a path that cannot reach says so");
        check(!probe.nav_path(ackee::NavAgent{5}, ackee::Vec3{}, ackee::Vec3{1.0f, 0.0f, 0.0f}).has_value(),
              "no path for an agent type that is not there");
        check(probe.nav_nearest(*hollow, ackee::Vec3{1.0f, 2.0f, 3.0f}, ackee::Vec3{1.0f, 1.0f, 1.0f}) ==
                  ackee::Vec3{1.0f, 0.0f, 3.0f},
              "the nearest point on the mesh");
        check(probe.nav_random_point(*hollow, ackee::Vec3{}, 4.0f, 1)->x == 4.0f &&
                  probe.nav_random_point(*hollow, ackee::Vec3{}, 4.0f, 2)->x == 0.0f,
              "a random point from its seed");
        const auto hit = probe.nav_raycast(*hollow, ackee::Vec3{}, ackee::Vec3{10.0f, 0.0f, 0.0f});
        check(hit.has_value() && hit->point.x == 5.0f && hit->normal.x == -1.0f && hit->fraction == 0.5f,
              "a raycast along the floor meets its wall");
        check(!probe.nav_raycast(*hollow, ackee::Vec3{}, ackee::Vec3{4.0f, 0.0f, 0.0f}).has_value(),
              "and a clear way meets none");
        check(probe.nav_height(*hollow, ackee::Vec3{0.0f, 2.5f, 0.0f}) == 3.0f, "the floor's height");
        check(probe.nav_area("water") == std::uint8_t{2} && !probe.nav_area("lava").has_value(),
              "area ids by name");
        check(probe.nav_set_area_cost(*hollow, 2, 4.0f) && g_nav.water_cost == 4.0f && !g_nav.water_excluded,
              "an area's cost");
        check(probe.nav_set_area_cost(*hollow, 2, std::nullopt) && g_nav.water_excluded,
              "no cost keeps the agent out");
        check(probe.nav_set_link_enabled(ackee::Entity{AckeeEntity{9, 1}}, false) && !g_nav.ladder_enabled,
              "a link switched off");
        check(!probe.nav_set_link_enabled(ackee::Entity{AckeeEntity{8, 1}}, false), "an entity with no link");
        check(probe.nav_rebuild(ackee::Vec3{-1.0f, 0.0f, -2.0f}, ackee::Vec3{1.0f, 3.0f, 2.0f}) &&
                  g_nav.rebuild_max.y == 3.0f && probe.nav_version() == 4,
              "a rebuild asked for, and the version it bumps");
        check(probe.nav_path_stale(*hollow, *path), "a path from before the rebuild is stale");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);

        // A host from before 1.18 has none of these calls; the SDK must not reach for them.
        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_NAVIGATION_MINOR - 1;
        old_api.nav_agent = nullptr;
        old_api.nav_find_path = nullptr;
        old_api.nav_rebuild = nullptr;
        old_api.nav_version = nullptr;
        old_api.nav_path_stale = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_navigation() && !probe.nav_agent("hollow").has_value() &&
                  !probe.nav_path(*hollow, ackee::Vec3{}, ackee::Vec3{1.0f, 0.0f, 0.0f}).has_value(),
              "an older host has no navigation");
        check(!probe.nav_rebuild(ackee::Vec3{}, ackee::Vec3{}) && probe.nav_version() == 0 &&
                  !probe.nav_path_stale(*hollow, *path),
              "and nothing to rebuild or go stale");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.19: reverb on a bus, on this host and on one from before it.
    {
        ReverbProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        check(probe.has_bus_reverb(), "the fake host is ABI 1.19 or newer");
        check(probe.set_bus_reverb(ackee::Bus::Sfx, ackee::Reverb::cavern(), 0.5f) &&
                  g_reverb.bus == ACKEE_BUS_SFX && g_reverb.mix == 0.45f && g_reverb.feedback == 0.88f &&
                  g_reverb.damping == 0.3f && g_reverb.pre_delay == 0.045f && g_reverb.seconds == 0.5f &&
                  !g_reverb.cleared,
              "a bus's reverb set from a preset");
        check(probe.set_bus_reverb(ackee::Bus::Ambience, ackee::Reverb{0.1f, 0.2f, 0.3f, 0.01f}) &&
                  g_reverb.bus == ACKEE_BUS_AMBIENCE && g_reverb.seconds == 0.0f,
              "and from numbers, at once");
        check(probe.clear_bus_reverb(ackee::Bus::Sfx, 1.0f) && g_reverb.cleared && g_reverb.bus == ACKEE_BUS_SFX,
              "a bus handed back to the zones");
        check(ackee::reverb_presets[0] == ackee::Reverb::tunnel() &&
                  ackee::reverb_presets[4] == ackee::Reverb::cavern() && ackee::Reverb{} == ackee::Reverb::off(),
              "the presets in the engine's order");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);

        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_REVERB_MINOR - 1;
        old_api.sound_set_reverb = nullptr;
        old_api.sound_clear_reverb = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_bus_reverb() && !probe.set_bus_reverb(ackee::Bus::Sfx, ackee::Reverb::tunnel()) &&
                  !probe.clear_bus_reverb(ackee::Bus::Sfx),
              "an older host has no bus reverb");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.25: bindings and components by type, here and on 1.24, where the SDK answers for
    // the engine without calling it.
    {
        BindingsProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        check(probe.has_event_bindings(), "the fake host is ABI 1.25 or newer");
        const ackee::Entity door{AckeeEntity{7, 3}};
        const ackee::Entity guard{AckeeEntity{9, 1}};
        check(probe.bind_event(door, "opened", guard, "game.Guard", "on_opened") && g_bindings.source == 7 &&
                  g_bindings.listener == 9 && g_bindings.event == "opened" && g_bindings.component == "game.Guard",
              "a binding goes to the engine as given");
        check(!probe.bind_event(door, "opened", guard, "game.Guard", "nowhere"), "a refused binding is false");
        check(probe.unbind_event(door, "opened", guard, "game.Guard", "on_opened") &&
                  !probe.unbind_event(door, "shut", guard, "game.Guard", "on_opened"),
              "an unbinding");
        check(probe.has_component(door, "game.Door") && !probe.has_component(guard, "game.Door"),
              "a component by type");
        check(probe.add_component(guard, "game.Torch") && g_bindings.added == "game.Torch" &&
                  !probe.add_component(door, "game.Door"),
              "an addition, and one the entity already has refused");
        check(probe.remove_component(door, "game.Door") && !probe.remove_component(door, "game.Torch"),
              "a removal");
        const auto doors = probe.entities_with("game.Door");
        check(doors.size() == 20 && doors.front().raw().index == 100 && doors.back().raw().index == 119 &&
                  g_bindings.capacity_asked == 20,
              "every entity holding it, the buffer grown to fit");
        check(probe.entities_with("game.Nothing").empty(), "none of a type nobody holds");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);

        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_EVENT_BIND_MINOR - 1;
        old_api.event_bind = nullptr;
        old_api.event_unbind = nullptr;
        old_api.component_has = nullptr;
        old_api.component_add = nullptr;
        old_api.component_remove = nullptr;
        old_api.entities_with_component = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        const std::uint32_t binds = g_bindings.binds;
        check(!probe.has_event_bindings() && !probe.bind_event(door, "opened", guard, "game.Guard", "on_opened") &&
                  !probe.unbind_event(door, "opened", guard, "game.Guard", "on_opened") &&
                  !probe.has_component(door, "game.Door") && !probe.add_component(guard, "game.Torch") &&
                  !probe.remove_component(door, "game.Door") && probe.entities_with("game.Door").empty() &&
                  g_bindings.binds == binds,
              "an older host has none of them, and nothing is called");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.26: bus volumes, overlaps without a sensor and a crouch, here and on 1.25.
    {
        ShipshapeProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        check(probe.has_shipshape(), "the fake host is ABI 1.26 or newer");
        check(probe.set_bus_volume(ackee::Bus::Music, 0.3f) && g_ship.bus == ACKEE_BUS_MUSIC && g_ship.volume == 0.3f &&
                  probe.bus_volume(ackee::Bus::Music) == 0.3f && probe.bus_volume(ackee::Bus::Sfx) == 1.0f,
              "a bus volume set and read back");
        const auto sphere = probe.overlap_sphere(ackee::Vec3{1.0f, 2.0f, 3.0f}, 1.5f, ackee::LayerMask{6});
        check(sphere.size() == 2 && sphere[0].raw().index == 4 && sphere[1].raw().index == 9 &&
                  g_ship.center.y == 2.0f && g_ship.radius == 1.5f && g_ship.mask == 6,
              "a sphere's overlaps, every one");
        check(probe.overlap_box(ackee::Vec3{}, ackee::Vec3{0.5f, 1.0f, 0.5f}, ackee::Quat::identity()).size() == 2 &&
                  g_ship.half_extents.y == 1.0f && g_ship.mask == ackee::LayerMask::all().bits,
              "a box's");
        check(probe.overlap_capsule(ackee::Vec3{}, 0.8f, 0.3f, ackee::Quat::identity()).size() == 2 &&
                  g_ship.half_height == 0.8f && g_ship.radius == 0.3f,
              "a capsule's");
        check(probe.resize_character(0.2f) && !probe.resize_character(0.9f) && g_ship.half_height == 0.9f,
              "a crouch, and standing up refused");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);

        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_SHIPSHAPE_MINOR - 1;
        old_api.audio_bus_volume_set = nullptr;
        old_api.audio_bus_volume_get = nullptr;
        old_api.overlap_sphere = nullptr;
        old_api.overlap_box = nullptr;
        old_api.overlap_capsule = nullptr;
        old_api.character_resize = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_shipshape() && !probe.set_bus_volume(ackee::Bus::Music, 0.5f) &&
                  probe.bus_volume(ackee::Bus::Music) == 1.0f && probe.overlap_sphere(ackee::Vec3{}, 1.0f).empty() &&
                  !probe.resize_character(0.2f),
              "an older host has none of them");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.28: sequences, property clips and montages, here and on 1.27.
    {
        ActionProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        check(probe.has_action(), "the fake host is ABI 1.28 or newer");
        const ackee::SequenceHandle intro = probe.play_sequence("cutscenes/intro.sequence.ron");
        check(intro && intro.handle == 5 && probe.sequence_time(intro) == 1.25f, "a sequence plays");
        check(!probe.play_sequence("missing.sequence.ron"), "one that does not load has no handle");
        check(probe.stop_sequence(intro) && !probe.sequence_time(intro).has_value() && !probe.stop_sequence(intro),
              "and stops once");
        const ackee::Entity hero{AckeeEntity{12, 2}};
        const ackee::MontageId punch = probe.play_montage(hero, "UpperBody", "montages/punch.montage.ron", "Second");
        check(punch.id == 9 && g_action.slot == "UpperBody" && g_action.montage == "montages/punch.montage.ron" &&
                  g_action.section == "Second" && g_action.entity == ((std::uint64_t{2} << 32) | 12),
              "a montage into a slot, from a section");
        probe.play_montage(hero, "UpperBody", "Wave");
        check(g_action.section.empty(), "no section is its start");
        check(probe.montage_state(hero, punch) == ackee::MontageState::Interrupted &&
                  probe.montage_state(hero, ackee::MontageId{3}) == ackee::MontageState::Unknown,
              "its state");
        check(probe.stop_montage(hero, "UpperBody") && g_action.seconds == 0.2f, "stopped over the default blend");
        check(probe.jump_montage(hero, "UpperBody", "Finish") && !probe.jump_montage(hero, "UpperBody", "Nowhere"),
              "jumped to a section");
        check(probe.play_property_clip(hero, "clips/door.propclip.ron") &&
                  !probe.play_property_clip(hero, "clips/door.txt") && probe.stop_property_clip(hero),
              "a property clip");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);

        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_ACTION_MINOR - 1;
        old_api.sequence_play = nullptr;
        old_api.sequence_stop = nullptr;
        old_api.sequence_time = nullptr;
        old_api.montage_play = nullptr;
        old_api.montage_stop = nullptr;
        old_api.montage_jump = nullptr;
        old_api.montage_state = nullptr;
        old_api.property_clip_play = nullptr;
        old_api.property_clip_stop = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_action() && !probe.play_sequence("cutscenes/intro.sequence.ron") &&
                  !probe.sequence_time(ackee::SequenceHandle{5}).has_value() &&
                  !probe.play_montage(hero, "UpperBody", "Wave") &&
                  probe.montage_state(hero, ackee::MontageId{9}) == ackee::MontageState::Unknown &&
                  !probe.play_property_clip(hero, "clips/door.propclip.ron") && !probe.stop_property_clip(hero),
              "an older host has none of them");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.51: 2D extras, here and on 1.50.
    {
        TwoDExtrasProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        const ackee::Entity me{AckeeEntity{7, 3}};
        const auto events = probe.skeleton2d_events(me);
        check(probe.has_2d_extras() && events.size() == 2 && events[0].name == "step" &&
                  events[0].kind == ackee::Skeleton2dEventKind::Event && events[1].name == g_long_event &&
                  events[1].kind == ackee::Skeleton2dEventKind::Sound,
              "a skeleton's events, one past the first buffer");
        check(probe.set_light_2d_shape(me, 2.0f, 0.5f, 0.25f) && g_light_shape[0] == 2.0f &&
                  g_light_shape[1] == 0.5f && g_light_shape[2] == 0.25f,
              "a light shaped");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_TWO_D_EXTRAS_MINOR - 1;
        old_api.skeleton2d_event_count = nullptr;
        old_api.skeleton2d_event = nullptr;
        old_api.light2d_set_shape = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        g_light_shape[0] = -1.0f;
        check(!probe.has_2d_extras() && probe.skeleton2d_events(me).empty() &&
                  !probe.set_light_2d_shape(me, 1.0f, 1.0f, 1.0f) && g_light_shape[0] == -1.0f,
              "an older host has no events and shapes nothing");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.51: weather surfaces and the weather an entity feels, here and on 1.50.
    {
        WeatherSurfacesProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        const ackee::Entity me{AckeeEntity{7, 3}};
        const ackee::Entity other{AckeeEntity{8, 1}};
        check(probe.has_weather_surfaces() && probe.deep_snow_resistance({4.0f, 0.0f, 0.0f}) == 0.5f &&
                  probe.deep_snow_at({0.0f, 0.0f, 1.0f}) == 1.5f && probe.mud_at({0.0f, 0.0f, 0.0f}) == 0.75f,
              "deep snow and mud at points");
        const auto felt = probe.weather_for(me);
        check(felt && felt->temperature == -20.0f && felt->kind == ackee::PrecipitationKind::Snow &&
                  !probe.weather_for(other),
              "the weather an entity feels");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_WEATHER_SURFACES_MINOR - 1;
        old_api.weather_deep_snow_resistance = nullptr;
        old_api.weather_deep_snow_depth = nullptr;
        old_api.weather_mud = nullptr;
        old_api.weather_for = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_weather_surfaces() && probe.deep_snow_resistance({4.0f, 0.0f, 0.0f}) == 0.0f &&
                  probe.deep_snow_at({0.0f, 0.0f, 1.0f}) == 0.0f && probe.mud_at({0.0f, 0.0f, 0.0f}) == 0.0f &&
                  !probe.weather_for(me),
              "an older host has no surfaces and feels no weather");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.51: the far field, here and on 1.50.
    {
        FarFieldProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        g_layer_calls.clear();
        check(probe.has_far_field() && probe.data_layer("night") == false && probe.set_data_layer("night", true) &&
                  probe.data_layer("night") == true && !probe.set_data_layer("nowhere", true) &&
                  !probe.data_layer("nowhere"),
              "a data layer switched, and one the scene lacks");
        check(g_layer_calls == "night on;nowhere on;", std::format("the switches: {}", g_layer_calls));
        check(probe.grid_cell("main", {10.0f, 0.0f, 0.0f}) == ackee::GridCell::InWorld &&
                  probe.grid_cell("main", {500.0f, 0.0f, 0.0f}) == ackee::GridCell::Loading &&
                  probe.grid_cell("far", {10.0f, 0.0f, 0.0f}) == ackee::GridCell::None,
              "the grid's cells");
        check(probe.world_ready_at({10.0f, 0.0f, 0.0f}) && !probe.world_ready_at({500.0f, 0.0f, 0.0f}) &&
                  probe.world_streaming_held(),
              "ready, and the clock held");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_FAR_FIELD_MINOR - 1;
        old_api.data_layer_set = nullptr;
        old_api.data_layer_get = nullptr;
        old_api.grid_cell_state = nullptr;
        old_api.grid_ready_at = nullptr;
        old_api.grid_hold_clock = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_far_field() && !probe.set_data_layer("night", false) && !probe.data_layer("night") &&
                  probe.grid_cell("main", {10.0f, 0.0f, 0.0f}) == ackee::GridCell::None &&
                  probe.world_ready_at({500.0f, 0.0f, 0.0f}) && !probe.world_streaming_held(),
              "an older host has no layers and no grid to wait for");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.51: material parameters on one entity, here and on 1.50.
    {
        EntityMaterialsProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        const ackee::Entity me{AckeeEntity{7, 3}};
        const float glow[4] = {1.0f, 0.5f, 0.25f, 1.0f};
        check(probe.has_entity_materials() && probe.set_material_parameter(me, "glow", glow) &&
                  g_entity_material_name == "glow",
              "a parameter set on an entity");
        const auto read = probe.material_parameter(me, "glow");
        check(read && (*read)[1] == 0.5f && !probe.material_parameter(me, "other"), "and read back");
        check(probe.clear_material_parameters(me) && !probe.material_parameter(me, "glow"), "and cleared");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_ENTITY_MATERIALS_MINOR - 1;
        old_api.material_entity_parameter_set = nullptr;
        old_api.material_entity_parameter_get = nullptr;
        old_api.material_entity_parameters_clear = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_entity_materials() && !probe.set_material_parameter(me, "glow", glow) &&
                  !probe.material_parameter(me, "glow") && !probe.clear_material_parameters(me) &&
                  !g_entity_material_set,
              "an older host sets nothing on an entity");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.51: effects' data channels, here and on 1.50.
    {
        FxChannelsProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        g_channel_written = 0;
        check(probe.has_fx_channels() && probe.write_channel("impacts", {1.0f, 0.0f, 2.0f}, {0.0f, 1.0f, 0.0f}) &&
                  g_channel_strength == 1.0f && g_channel_struct_size == sizeof(AckeeChannelEvent) &&
                  probe.write_channel("impacts", {1.0f, 0.0f, 2.0f}, {0.0f, 1.0f, 0.0f}, 0.5f) &&
                  g_channel_strength == 0.5f && !probe.write_channel("nowhere", {}, {0.0f, 1.0f, 0.0f}),
              "events written, at full strength by default");
        const auto stats = probe.channel_stats("impacts");
        check(stats && stats->written == 2 && stats->taken == 1 && stats->culled == 2 && stats->over_budget == 3 &&
                  stats->particles == 12 && !probe.channel_stats("nowhere"),
              "what a channel did");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_FX_CHANNELS_MINOR - 1;
        old_api.fx_channel_write = nullptr;
        old_api.fx_channel_stats = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_fx_channels() && !probe.write_channel("impacts", {}, {0.0f, 1.0f, 0.0f}) &&
                  !probe.channel_stats("impacts") && g_channel_written == 2,
              "an older host has no channels");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.51: text, here and on 1.50.
    {
        static_assert(static_cast<std::uint32_t>(ackee::Key::Home) == 57 &&
                      static_cast<std::uint32_t>(ackee::Key::End) == 58 &&
                      static_cast<std::uint32_t>(ackee::Key::Delete) == 59);
        const auto bound = ackee::InputBinding::from_raw(AckeeBinding{ACKEE_BINDING_KEY, ACKEE_KEY_DELETE, 0, 0.0f});
        check(bound && bound->code == ACKEE_KEY_DELETE, "Delete is a key a binding names");
        TextExtrasProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        const auto composing = probe.input_composition();
        check(probe.has_text_extras() && composing && composing->text.size() == 69 && composing->caret == 66 &&
                  composing->text.substr(66) == "\xE3\x81\xAB",
              "the composition, read again when long");
        probe.set_ime_area(ackee::Rect{1.0f, 2.0f, 3.0f, 4.0f});
        const bool placed = g_ime_area && g_ime_area->x == 1.0f && g_ime_area->height == 4.0f;
        probe.set_ime_area(std::nullopt);
        check(placed && !g_ime_area && g_ime_calls == 2, "the candidate window placed and let go");
        const std::string long_copy = std::string(80, 'c') + "\xC3\xA9";
        probe.set_clipboard(long_copy);
        check(g_clipboard == long_copy && probe.clipboard() == long_copy, "the clipboard, read again when long");
        ackee::TextStyle style;
        style.distance_field = true;
        style.justify = true;
        style.max_lines = 3;
        style.outline_width = 2.0f;
        style.shadow_offset = ackee::Vec2{1.0f, 2.0f};
        probe.ui_text_styled(ackee::Font{}, ackee::Vec2{1.0f, 2.0f}, 20.0f, 100.0f, "styled", ackee::Color::white(),
                             ackee::Align::Right, style);
        check(g_styled_text == "styled" && g_styled.struct_size == sizeof(AckeeTextStyle) &&
                  g_styled.flags == (ACKEE_TEXT_DISTANCE_FIELD | ACKEE_TEXT_JUSTIFY) && g_styled.max_lines == 3 &&
                  g_styled.outline_width == 2.0f && g_styled.shadow_offset.y == 2.0f &&
                  g_styled.outline_color.a == 0.0f && g_styled_align == ACKEE_ALIGN_RIGHT,
              "styled text, its style as the ABI carries it");
        check(probe.set_locale("de") && g_locale_set == "de" && !probe.set_locale(""), "the language switched");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_TEXT_EXTRAS_MINOR - 1;
        old_api.input_composition = nullptr;
        old_api.input_ime_area = nullptr;
        old_api.clipboard_get = nullptr;
        old_api.clipboard_set = nullptr;
        old_api.ui_text_styled = nullptr;
        old_api.locale_set = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        probe.set_ime_area(ackee::Rect{});
        probe.set_clipboard("lost");
        g_styled_text.clear();
        probe.ui_text_styled(ackee::Font{}, ackee::Vec2{}, 20.0f, 100.0f, "plain", ackee::Color::white(),
                             ackee::Align::Left, style);
        check(!probe.has_text_extras() && !probe.input_composition() && g_ime_calls == 2 &&
                  probe.clipboard().empty() && g_clipboard == long_copy && g_styled_text.empty() &&
                  g_house.text == "plain" && !probe.set_locale("de"),
              "an older host composes nothing, keeps no clipboard and draws styled text as a text box");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.51: online, here and on 1.50.
    {
        OnlineProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        check(probe.has_online_extras() && probe.request_scores("arena", ackee::ScoreRange::around_player(3, 4)) &&
                  g_score_range == ACKEE_SCORES_AROUND_PLAYER && g_score_a == 3 && g_score_b == 4 &&
                  probe.request_scores("arena", ackee::ScoreRange::friends()) && g_score_range == ACKEE_SCORES_FRIENDS,
              "a range of a board asked for");
        const auto rows = probe.scores("arena");
        check(rows && rows->size() == 2 && (*rows)[0] == ackee::LeaderboardEntry{1, "carol", 90} &&
                  (*rows)[1].name == g_long_player && (*rows)[1].rank == 2 && (*rows)[1].score == 70 &&
                  !probe.scores("ghost"),
              "a board's rows, a long name read again");
        ackee::LobbyQuery query;
        query.open_slots = 1;
        query.distance = ackee::LobbyDistance::Far;
        query.max_results = 5;
        query.text("mode", ackee::LobbyComparison::Equal, "coop")
            .number("level", ackee::LobbyComparison::GreaterOrEqual, 5);
        const std::array<std::string_view, 2> keys{"name", "missing"};
        const auto found = probe.search_lobbies(query, keys);
        check(found && found->size() == 1 && (*found)[0].id == 77 && (*found)[0].members == 2 &&
                  (*found)[0].max_members == 4 && (*found)[0].data.size() == 1 && (*found)[0].get("name") == "Alpha" &&
                  !(*found)[0].get("missing"),
              "the lobbies found, with the data asked for");
        check(g_lobby_query.filter_count == 2 && g_lobby_key == "mode" && !g_lobby_query.filters[0].is_number &&
                  g_lobby_query.filters[1].is_number && g_lobby_query.filters[1].number == 5 &&
                  g_lobby_query.filters[1].comparison == ACKEE_LOBBY_GREATER_OR_EQUAL &&
                  g_lobby_query.filters[2].key.data == nullptr && g_lobby_query.open_slots == 1 &&
                  g_lobby_query.distance == ACKEE_LOBBY_DISTANCE_FAR && g_lobby_query.max_results == 5,
              "the query as the ABI carries it");
        ackee::LobbyQuery crowded;
        for (int i = 0; i < 9; ++i) {
            crowded.number("k", ackee::LobbyComparison::Equal, i);
        }
        check(!probe.search_lobbies(crowded) && g_lobby_searches == 1, "more filters than a query holds");
        check(probe.net_refusal() == "the server is full (4 clients)", "why the server refused");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_ONLINE_EXTRAS_MINOR - 1;
        old_api.leaderboard_request = nullptr;
        old_api.leaderboard_count = nullptr;
        old_api.leaderboard_entry = nullptr;
        old_api.lobby_search = nullptr;
        old_api.lobby_search_result = nullptr;
        old_api.lobby_search_data = nullptr;
        old_api.net_refusal = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_online_extras() && !probe.request_scores("arena", ackee::ScoreRange::top(1, 3)) &&
                  !probe.scores("arena") && !probe.search_lobbies(query) && !probe.net_refusal() &&
                  g_score_requests == 2 && g_lobby_searches == 1,
              "an older host has no boards, lobbies or refusal");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.51: instruments, here and on 1.50.
    {
        InstrumentsProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        const std::array<std::string_view, 3> modes{"easy", "normal", "hard"};
        check(probe.has_instruments() &&
                  probe.register_cvar(ackee::CvarDef{"game.mode", ackee::CvarKind::Choice, "normal", "how hard", 0.0,
                                                     0.0, modes, true, false}) &&
                  g_cvar_name == "game.mode" && g_cvar_default == "normal" && g_cvar_choices == "easy|normal|hard" &&
                  g_cvar_desc.struct_size == sizeof(AckeeCvarDesc) && g_cvar_desc.kind == ACKEE_CVAR_CHOICE &&
                  g_cvar_desc.flags == ACKEE_CVAR_SHIPPING,
              "a choice registered as the ABI carries it");
        check(probe.register_cvar(ackee::CvarDef{"game.lives", ackee::CvarKind::Int, "3", "", 1.0, 9.0, {}, false,
                                                 true}) &&
                  g_cvar_desc.kind == ACKEE_CVAR_INT && g_cvar_desc.min == 1.0 && g_cvar_desc.max == 9.0 &&
                  g_cvar_desc.flags == ACKEE_CVAR_CHEAT && g_cvar_choices.empty(),
              "an int with a range, a cheat");
        check(probe.cvar_bool("game.god") && !probe.cvar_bool("game.mode") && probe.cvar_number("game.gravity") == 9.5 &&
                  !probe.cvar_number("game.mode") && probe.cvar_text("game.motd") == std::string(80, 'm') &&
                  probe.cvar_text("game.none").empty() && probe.cvar_generation() == 41,
              "values read, long text read again");
        check(probe.set_cvar("game.lives", "5") && g_cvar_set == "game.lives=5" && !probe.set_cvar("game.lives", "bad"),
              "a value set");
        check(probe.register_console_command("give", "<item>", "gives", true) && g_command == "give" &&
                  g_command_flags == ACKEE_CVAR_CHEAT && !probe.register_console_command("help", "", ""),
              "a cheat command registered");
        check(probe.take_console_command("give") == "sword 3" &&
                  probe.take_console_command("give") == std::string(90, 'x') && !probe.take_console_command("give") &&
                  !probe.take_console_command("wave"),
              "lines taken, a long one read again and not lost");
        probe.console_print("hello");
        check(g_printed == "hello", "a line printed");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_INSTRUMENTS_MINOR - 1;
        old_api.cvar_register = nullptr;
        old_api.cvar_get_bool = nullptr;
        old_api.cvar_get_number = nullptr;
        old_api.cvar_get_text = nullptr;
        old_api.cvar_set = nullptr;
        old_api.cvar_generation = nullptr;
        old_api.console_command_register = nullptr;
        old_api.console_command_next = nullptr;
        old_api.console_print = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        const int registers = g_cvar_registers;
        check(!probe.has_instruments() &&
                  !probe.register_cvar(ackee::CvarDef{"game.x", ackee::CvarKind::Bool, "true", "", 0.0, 0.0}) &&
                  !probe.cvar_bool("game.god") && !probe.cvar_number("game.gravity") &&
                  probe.cvar_text("game.motd").empty() && !probe.set_cvar("game.lives", "5") &&
                  probe.cvar_generation() == 0 && !probe.register_console_command("give", "", "") &&
                  !probe.take_console_command("give") && g_cvar_registers == registers,
              "an older host registers nothing and has no variables or lines");
        probe.console_print("nothing");
        check(g_printed != "nothing", "an older host prints nothing");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.51: game rules, here and on 1.50.
    {
        GameRulesProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        const ackee::Entity me = probe.entity();
        const std::string dash = "abilities/dash.ability.ron";
        check(probe.has_game_rules() && probe.start_state_machine(me, "ai/sentry.states.ron") &&
                  !probe.start_state_machine(me, "ai/other.states.ron") && probe.send_state_event(me, "alert") &&
                  probe.current_state(me) == "after alert" + std::string(60, '.'),
              "a machine started, told and read, its long state read again");
        check(probe.grant_ability(me, dash) && !probe.grant_ability(me, "abilities/none.ability.ron") &&
                  probe.revoke_ability(me, dash) && !probe.cancel_ability(me, dash) && probe.ability_active(me, dash),
              "an ability granted, revoked, cancelled and asked after");
        const ackee::AbilityActivation predicted = probe.activate_ability(me, dash, true);
        const ackee::AbilityActivation refused = probe.activate_ability(me, dash);
        check(predicted && predicted.id == 9 && !refused && refused.blocked == ackee::AbilityBlocked::OnCooldown,
              "a predicted activation's id, and a cooldown's refusal");
        check(probe.send_ability_event(me, "Hit") && probe.finish_ability_task(me, "Aim", true) == 2 &&
                  probe.finish_ability_task(me, "Aim", false) == 0,
              "an ability's event and its external task");
        g_cues_left = 1;
        const std::optional<ackee::AbilityCue> cue = probe.next_ability_cue(me);
        check(cue && cue->ability == dash && cue->cue == g_long_cue && cue->serial == 3 && cue->predicted &&
                  !probe.next_ability_cue(me),
              "a cue past the first buffer, taken once");
        ackee::CameraShake shake;
        shake.duration = 0.5f;
        shake.position = ackee::Vec3{0.0f, 0.2f, 0.0f};
        shake.seed = 77;
        ackee::CameraModifier kick;
        kick.fov = 10.0f;
        kick.duration = 1.0f;
        check(probe.set_view_target(ackee::Entity{AckeeEntity{2, 1}}, ackee::Entity{AckeeEntity{5, 1}}, 0.5f,
                                    ackee::CameraBlend::EaseOut) &&
                  probe.shake_camera(shake, 1.5f) && probe.add_camera_modifier(kick) == std::uint64_t{4} &&
                  probe.remove_camera_modifier(4) && !probe.remove_camera_modifier(5) &&
                  probe.turn_camera_rig(me, 90.0f, -10.0f),
              "the camera directed, shaken, kicked and turned");
        check(g_rules_calls == "event Hit;view 2 5 5 2;shake " + std::to_string(sizeof(AckeeShake)) + " 77 2 15;",
              "the camera calls as the ABI carries them");
        g_rules_calls.clear();
        const std::optional<ackee::MatchPlayer> ada = probe.match_player(0);
        check(probe.join_match("Ada") == std::uint32_t{0} && !probe.join_match("Bo") && ada && ada->name == "Ada" &&
                  ada->team == g_long_team && ada->score == 15 && ada->kills == 3 && ada->deaths == 1 && ada->alive &&
                  !probe.match_player(1),
              "a player joined and read, their long team read again");
        check(probe.add_score(0, 5) && !probe.add_score(0, 1) && probe.player_killed(0, 1) && probe.player_killed(1) &&
                  probe.match_phase() == ackee::MatchPhase::Playing && probe.possess(0, me) && probe.pawn_of(0) == me &&
                  !probe.pawn_of(1) && g_rules_calls == "killed 0 by 1;killed 1 by -1;possess 0 7;",
              "scores, kills, the phase and pawns");
        const std::string long_text = "a name kept across levels: " + std::string(60, 'n');
        check(probe.persist("run.coins", std::int64_t{42}) && probe.persist("run.hard", true) &&
                  probe.persist("run.speed", 2.5) && probe.persist("run.hero", long_text) &&
                  probe.persisted("run.coins") == ackee::PersistValue{std::int64_t{42}} &&
                  probe.persisted("run.hard") == ackee::PersistValue{true} &&
                  probe.persisted("run.speed") == ackee::PersistValue{2.5} &&
                  probe.persisted("run.hero") == ackee::PersistValue{long_text} && probe.forget_persisted("run.coins") &&
                  !probe.forget_persisted("run.coins") && !probe.persisted("run.coins"),
              "values kept, read, a long text read again, and forgotten");
        check(probe.save_record("progress.schema.ron", "slot1",
                                {{"coins", std::int64_t{42}},
                                 {"visited", std::vector<std::string>{"docks", "mill"}},
                                 {"speed", 2.25},
                                 {"hard", true},
                                 {"hero", std::string("Bo")}}) &&
                  g_record_text == "coinsvisiteddocks\nmillspeedhardheroBo" &&
                  g_record_fields.size() == 5 && g_record_fields[1].type_ == ACKEE_RECORD_TEXT_LIST &&
                  g_record_fields[1].text_start == 12 && g_record_fields[1].text_length == 10,
              "a record as the ABI carries it");
        const std::optional<ackee::Record> record = probe.load_record("progress.schema.ron", "slot1");
        check(record && record->written_at == 2 && record->fields.size() == 5 && record->get("coins") &&
                  *record->get("coins") == ackee::RecordValue{std::int64_t{42}} &&
                  *record->get("visited") == ackee::RecordValue{std::vector<std::string>{"docks", "mill"}} &&
                  *record->get("hero") == ackee::RecordValue{std::string("Bo")} && !record->get("gold") &&
                  !probe.load_record("other.schema.ron", "slot1"),
              "a record read back");
        // Twenty fields with long texts: past the first 16 fields and 256 bytes, read again.
        std::vector<std::string> names;
        std::vector<ackee::RecordField> many;
        for (int i = 0; i < 20; ++i) {
            names.push_back("field_" + std::to_string(i));
        }
        for (const std::string& name : names) {
            many.push_back({name, std::string(30, 'x')});
        }
        check(probe.save_record("progress.schema.ron", "slot2", many), "twenty fields saved");
        const std::optional<ackee::Record> big = probe.load_record("progress.schema.ron", "slot2");
        check(big && big->fields.size() == 20 && big->fields[19].first == "field_19" &&
                  big->fields[19].second == ackee::RecordValue{std::string(30, 'x')},
              "twenty fields read again into room for them");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_GAME_RULES_MINOR - 1;
        old_api.state_machine_start = nullptr;
        old_api.state_machine_send = nullptr;
        old_api.state_machine_state = nullptr;
        old_api.ability_grant = nullptr;
        old_api.ability_revoke = nullptr;
        old_api.ability_activate = nullptr;
        old_api.ability_cancel = nullptr;
        old_api.ability_active = nullptr;
        old_api.ability_event = nullptr;
        old_api.ability_finish_task = nullptr;
        old_api.ability_cue_next = nullptr;
        old_api.camera_view_target = nullptr;
        old_api.camera_shake = nullptr;
        old_api.camera_modifier_add = nullptr;
        old_api.camera_modifier_remove = nullptr;
        old_api.camera_rig_turn = nullptr;
        old_api.rules_join = nullptr;
        old_api.rules_player = nullptr;
        old_api.rules_score = nullptr;
        old_api.rules_killed = nullptr;
        old_api.rules_phase = nullptr;
        old_api.pawn_possess = nullptr;
        old_api.pawn_of = nullptr;
        old_api.persist_set = nullptr;
        old_api.persist_get = nullptr;
        old_api.record_save = nullptr;
        old_api.record_load = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        g_cues_left = 1;
        g_rules_calls.clear();
        check(!probe.has_game_rules() && !probe.start_state_machine(me, "ai/sentry.states.ron") &&
                  !probe.send_state_event(me, "alert") && !probe.current_state(me) && !probe.grant_ability(me, dash) &&
                  !probe.revoke_ability(me, dash) && !probe.activate_ability(me, dash, true) &&
                  probe.activate_ability(me, dash).blocked == ackee::AbilityBlocked::Refused &&
                  !probe.cancel_ability(me, dash) && !probe.ability_active(me, dash) &&
                  !probe.send_ability_event(me, "Hit") && probe.finish_ability_task(me, "Aim", true) == 0 &&
                  !probe.next_ability_cue(me) && !probe.set_view_target(me, me, 0.0f) && !probe.shake_camera(shake) &&
                  !probe.add_camera_modifier(kick) && !probe.remove_camera_modifier(4) &&
                  !probe.turn_camera_rig(me, 90.0f, -10.0f) && !probe.join_match("Ada") && !probe.match_player(0) &&
                  !probe.add_score(0, 5) && !probe.player_killed(0) && !probe.match_phase() && !probe.possess(0, me) &&
                  !probe.pawn_of(0) && !probe.persist("run.hard", true) && !probe.persisted("run.hard") &&
                  !probe.forget_persisted("run.hard") && !probe.save_record("progress.schema.ron", "slot1", many) &&
                  !probe.load_record("progress.schema.ron", "slot1") && g_rules_calls.empty(),
              "an older host has no game rules, and nothing is called");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.51: servers, here and on 1.50.
    {
        ServersProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        const ackee::Entity crate_entity = probe.entity();
        check(probe.has_servers() && probe.net_set_groups(crate_entity, 5) && probe.net_groups(crate_entity) == 5,
              "an entity grouped");
        check(probe.net_set_client_groups(1, 4) && !probe.net_set_client_groups(9, 1) &&
                  probe.net_set_dormant(crate_entity, true) && probe.net_flush_dormancy(crate_entity) &&
                  probe.net_set_spectator(1, true) && probe.net_record_start(30, 600) &&
                  g_net_calls == "client 1 4;client 9 1;dormant true;flush;spectator 1 true;record 30 600;",
              "the server's controls as the ABI carries them");
        check(probe.net_record_save("replays/a.acknrep") && g_net_path == "replays/a.acknrep", "a recording saved");
        check(!probe.net_replay_state() && !probe.net_replay_start("replays/b.acknrep") &&
                  probe.net_replay_start("replays/a.acknrep") &&
                  probe.net_replay_state() == ackee::ReplayState{140, 100, 400, 11, false} &&
                  probe.net_replay_seek(120) && !probe.net_replay_seek(50),
              "a replay played, read and sought");
        probe.net_replay_set_speed(0.5f);
        probe.net_replay_stop();
        check(g_replay_speed == 0.5f && !probe.net_replay_state(), "a replay paced and stopped");
        check(probe.net_anti_cheat_violation() == "the client's memory was modified: " + std::string(60, 'x'),
              "the anti-cheat's word, read again");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_SERVERS_MINOR - 1;
        old_api.net_set_groups = nullptr;
        old_api.net_groups = nullptr;
        old_api.net_set_client_groups = nullptr;
        old_api.net_set_dormant = nullptr;
        old_api.net_flush_dormancy = nullptr;
        old_api.net_set_spectator = nullptr;
        old_api.net_record_start = nullptr;
        old_api.net_record_save = nullptr;
        old_api.net_replay_start = nullptr;
        old_api.net_replay_seek = nullptr;
        old_api.net_replay_set_speed = nullptr;
        old_api.net_replay_stop = nullptr;
        old_api.net_replay_state = nullptr;
        old_api.net_anti_cheat_violation = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        probe.net_replay_set_speed(2.0f);
        probe.net_replay_stop();
        check(!probe.has_servers() && !probe.net_set_groups(crate_entity, 1) && probe.net_groups(crate_entity) == 0 &&
                  !probe.net_set_client_groups(1, 1) && !probe.net_set_dormant(crate_entity, true) &&
                  !probe.net_flush_dormancy(crate_entity) && !probe.net_set_spectator(1, true) &&
                  !probe.net_record_start() && !probe.net_record_save("replays/a.acknrep") &&
                  !probe.net_replay_start("replays/a.acknrep") && !probe.net_replay_seek(120) &&
                  !probe.net_replay_state() && !probe.net_anti_cheat_violation() && g_replay_speed == 0.5f,
              "an older host groups, sleeps, records and plays nothing");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.51: the mix desk, here and on 1.50.
    {
        MixDeskProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        g_mix_calls.clear();
        g_hrtf = false;
        check(probe.has_mix_desk() && probe.set_control("duck", 0.5f) && !probe.set_control("swell", 1.0f) &&
                  probe.gate_control("swell", true) && !probe.gate_control("duck", false) &&
                  probe.control("duck") == 0.25f && !probe.control("nothing"),
              "control buses set, gated and read");
        const ackee::Sound beat = probe.play_on_beat(ackee::Bus::Ambience, "sounds/hit.wav", 0.8f, ackee::Quantize::Bar);
        check(beat.handle == 41 && probe.set_sound_shape(beat, ackee::SoundShape::sphere(3.0f)) &&
                  g_shape.struct_size == sizeof(AckeeSoundShape) && g_shape.kind == ACKEE_SOUND_SHAPE_SPHERE &&
                  g_shape.radius == 3.0f && !probe.set_sound_shape(ackee::Sound{}, ackee::SoundShape::point()),
              "a sound on the bar, given a sphere");
        check(probe.set_sound_shape(beat, ackee::SoundShape::cone({0.0f, 0.0f, 1.0f}, 60.0f, 120.0f, 0.25f)) &&
                  g_shape.kind == ACKEE_SOUND_SHAPE_CONE && g_shape.forward.z == 1.0f && g_shape.outer_gain == 0.25f &&
                  g_shape.rotation.w == 1.0f,
              "a cone, its rotation the identity");
        check(probe.find_audio_curve("muffled") == ackee::rolloff_curve(3) &&
                  static_cast<std::uint32_t>(ackee::rolloff_curve(3)) == ACKEE_ROLLOFF_CURVE_BASE + 3 &&
                  !probe.find_audio_curve("none") &&
                  static_cast<std::uint32_t>(ackee::Rolloff::Logarithmic) == ACKEE_ROLLOFF_LOGARITHMIC,
              "a curve found as a rolloff");
        probe.set_headphones(true);
        check(probe.headphones(), "headphones on");
        const ackee::Entity me = probe.entity();
        const auto posted = probe.post_middleware_event("event:/Wind", me);
        const auto global = probe.post_middleware_event("event:/Music");
        const auto refused = probe.post_middleware_event("");
        probe.set_middleware_parameter("Wind", 0.7f, me);
        probe.set_middleware_parameter("Time", 0.5f);
        probe.stop_middleware_event(*posted, 1.0f);
        check(posted == 5u && global == 5u && !refused &&
                  g_mix_calls == "set duck 0.500000;set swell 1.000000;gate swell on;gate duck off;"
                                 "beat 1 sounds/hit.wav 2;post event:/Wind 7;post event:/Music 0;post  0;"
                                 "parameter Wind 7;parameter Time 0;stop 5;",
              "middleware posted on the entity and on none, a parameter, a stop");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_MIX_DESK_MINOR - 1;
        old_api.audio_control_set = nullptr;
        old_api.audio_control_gate = nullptr;
        old_api.audio_control_get = nullptr;
        old_api.sound_play_quantized = nullptr;
        old_api.sound_shape_set = nullptr;
        old_api.audio_curve_find = nullptr;
        old_api.audio_hrtf_set = nullptr;
        old_api.audio_hrtf_get = nullptr;
        old_api.audio_middleware_post = nullptr;
        old_api.audio_middleware_stop = nullptr;
        old_api.audio_middleware_parameter = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        g_mix_calls.clear();
        probe.set_headphones(false);
        probe.stop_middleware_event(5, 0.0f);
        probe.set_middleware_parameter("Wind", 0.1f);
        check(!probe.has_mix_desk() && !probe.set_control("duck", 0.5f) && !probe.gate_control("swell", true) &&
                  !probe.control("duck") && !probe.play_on_beat(ackee::Bus::Sfx, "a.wav").is_valid() &&
                  !probe.set_sound_shape(beat, ackee::SoundShape::sphere(1.0f)) && !probe.find_audio_curve("muffled") &&
                  !probe.headphones() && !probe.post_middleware_event("event:/Wind") && g_hrtf && g_mix_calls.empty(),
              "an older host has no mix desk");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.51: splines, here and on 1.50.
    {
        SplinesProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        const ackee::Entity road{AckeeEntity{9, 1}};
        const ackee::Entity rock{AckeeEntity{4, 1}};
        const auto frame = probe.spline_at(road, 3.5f);
        check(probe.has_splines() && frame && frame->position == ackee::Vec3{3.5f, 0.0f, 0.0f} &&
                  frame->forward == ackee::Vec3{1.0f, 0.0f, 0.0f} && frame->right == ackee::Vec3{0.0f, 0.0f, 1.0f} &&
                  frame->up == ackee::Vec3{0.0f, 1.0f, 0.0f} && !probe.spline_at(rock, 1.0f),
              "a frame along a spline, and none without one");
        check(probe.spline_length(road) == 12.5f && !probe.spline_length(rock) &&
                  probe.spline_nearest(road, {2.0f, 0.0f, 0.0f}) == 4.0f && !probe.spline_nearest(rock, {}),
              "a spline's length and the nearest distance along it");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_SPLINES_MINOR - 1;
        old_api.spline_sample = nullptr;
        old_api.spline_length = nullptr;
        old_api.spline_nearest = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_splines() && !probe.spline_at(road, 1.0f) && !probe.spline_length(road) &&
                  !probe.spline_nearest(road, {}),
              "an older host has no splines");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.51: animators, here and on 1.50.
    {
        AnimatorsProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        g_anim_calls.clear();
        const ackee::Entity hero{AckeeEntity{9, 1}};
        const ackee::Entity rock{AckeeEntity{4, 1}};
        check(probe.has_animators() && probe.animation_curve(hero, "Glow") == 0.5f && !probe.animation_curve(hero, "Nope") &&
                  !probe.animation_curve(rock, "Glow"),
              "a curve, and none");
        check(probe.animation_notify_active(hero, "Trail") && !probe.animation_notify_active(hero, "Hit"),
              "an open notify state");
        check(probe.link_animation_layer(hero, "Guarded") && !probe.link_animation_layer(hero, "Nope") &&
                  probe.unlink_animation_layer(hero, "Guarded") && !probe.unlink_animation_layer(rock, "Guarded"),
              "layers linked and unlinked");
        check(probe.set_warp_target(hero, "Vault", {2.0f, 0.5f, -3.0f}, 0.75f) && probe.clear_warp(hero, "Vault") &&
                  !probe.clear_warp(hero, "Ledge") && !probe.set_warp_target(rock, "Vault", {}, 1.0f),
              "a warp set and cleared");
        const auto choice = probe.motion_match_state(hero);
        check(choice && choice->clip == g_match_clip && choice->time == 0.25f && choice->cost == 1.5f && choice->searched &&
                  !choice->switched && !probe.motion_match_state(rock),
              "the motion-matching choice, its long clip read again");
        check(probe.has_clip(hero, "Swing") && !probe.has_clip(hero, "Fly") && !probe.has_clip(rock, "Swing"), "has a clip");
        check(g_anim_calls == "link Guarded;link Nope;unlink Guarded;unlink Guarded;warp Vault 2 0.5 -3 0.75;warp Vault 0 0 0 1;match;match;",
              std::format("the calls: {}", g_anim_calls));
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_ANIMATORS_MINOR - 1;
        old_api.animation_curve = nullptr;
        old_api.animation_notify_active = nullptr;
        old_api.animation_link_layer = nullptr;
        old_api.animation_unlink_layer = nullptr;
        old_api.animation_warp_target = nullptr;
        old_api.animation_clear_warp = nullptr;
        old_api.animation_match_state = nullptr;
        old_api.animation_has_clip = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_animators() && !probe.animation_curve(hero, "Glow") && !probe.animation_notify_active(hero, "Trail") &&
                  !probe.link_animation_layer(hero, "Guarded") && !probe.unlink_animation_layer(hero, "Guarded") &&
                  !probe.set_warp_target(hero, "Vault", {}, 1.0f) && !probe.clear_warp(hero, "Vault") &&
                  !probe.motion_match_state(hero) && !probe.has_clip(hero, "Swing"),
              "an older host has no animators' calls");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.51: procedural volumes, here and on 1.50.
    {
        ProceduralProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        g_procedural_calls.clear();
        const ackee::Entity meadow{AckeeEntity{5, 1}};
        const ackee::Entity rock{AckeeEntity{4, 1}};
        const auto cells = probe.procedural_cells(meadow);
        check(probe.has_procedural() && cells.size() == 20 && cells[19] == ackee::ProceduralCell{{19, -19}, 119} &&
                  probe.procedural_cells(rock).empty(),
              "twenty cells, past the first sixteen");
        const std::array<ackee::CellXZ, 2> wanted{ackee::CellXZ{3, 0}, ackee::CellXZ{-6, -1}};
        check(probe.request_procedural_cells(meadow, wanted) && probe.request_procedural_cells(meadow, {}) &&
                  !probe.request_procedural_cells(rock, {{1, 1}}) && probe.follow_streaming_sources(meadow) &&
                  !probe.follow_streaming_sources(rock),
              "cells asked for, and the sources followed again");
        check(g_procedural_calls == "request 3,0 -6,-1;request;request 1,1;follow;follow;",
              std::format("the calls: {}", g_procedural_calls));
        const auto near = probe.procedural_near(meadow, {1.0f, 0.0f, 0.0f}, 8.0f);
        check(near.size() == 40 && near[39] == ackee::Entity{AckeeEntity{239, 1}} &&
                  probe.procedural_near(rock, {1.0f, 0.0f, 0.0f}, 8.0f).empty(),
              "forty instances near, past the first thirty-two");
        check(probe.procedural_key(ackee::Entity{AckeeEntity{6, 1}}) == 0xabu && !probe.procedural_key(rock),
              "a generated instance's key");
        check(probe.procedural_remove(meadow, 0xab) && !probe.procedural_remove(rock, 0xab), "an instance removed");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_PROCEDURAL_MINOR - 1;
        old_api.procedural_cells = nullptr;
        old_api.procedural_request_cells = nullptr;
        old_api.procedural_follow_sources = nullptr;
        old_api.procedural_instances_near = nullptr;
        old_api.procedural_point_key = nullptr;
        old_api.procedural_remove = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_procedural() && probe.procedural_cells(meadow).empty() &&
                  !probe.request_procedural_cells(meadow, wanted) && !probe.follow_streaming_sources(meadow) &&
                  probe.procedural_near(meadow, {1.0f, 0.0f, 0.0f}, 8.0f).empty() &&
                  !probe.procedural_key(ackee::Entity{AckeeEntity{6, 1}}) && !probe.procedural_remove(meadow, 0xab),
              "an older host has no procedural calls");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.51: spawning with values, here and on 1.50.
    {
        SpawnWithProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        g_spawn_calls.clear();
        ackee::Transform at;
        at.translation = ackee::Vec3{3.0f, 0.0f, 0.0f};
        const auto bolt = probe.spawn_prefab_with("prefabs/bolt.ron", at,
                                                  {{"Bolt", "dir_x", 0.5f}, {"Bolt", "owner", std::string_view{"ranger"}},
                                                   {"probe_cpp20.Health", "hp", std::int32_t{3}}});
        check(probe.has_spawn_with() && bolt == ackee::Entity{AckeeEntity{42, 1}}, "a prefab spawned with values");
        check(g_spawn_calls == std::format("prefabs/bolt.ron at 3: Bolt.dir_x={} Bolt.owner={} probe_cpp20.Health.hp={};",
                                           ACKEE_PROPERTY_F32, ACKEE_PROPERTY_STRING, ACKEE_PROPERTY_I32),
              std::format("the call: {}", g_spawn_calls));
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_SPAWN_WITH_MINOR - 1;
        old_api.prefab_spawn_with = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_spawn_with() && probe.spawn_prefab_with("prefabs/bolt.ron", at, {{"Bolt", "dir_x", 0.5f}}) == ackee::Entity{} &&
                  g_spawn_calls.find("dir_x") == g_spawn_calls.rfind("dir_x"),
              "an older host spawns nothing");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.51: cinematics, here and on 1.50.
    {
        CinematicsProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        g_cine_calls.clear();
        const ackee::SequenceHandle playing{3};
        const ackee::SequenceHandle gone{9};
        const ackee::Entity rig{AckeeEntity{8, 1}};
        const ackee::Entity rock{AckeeEntity{2, 1}};
        check(probe.has_cinematics() && probe.pause_sequence(playing, true) && !probe.pause_sequence(gone, false) &&
                  probe.seek_sequence(playing, 0.75f) && !probe.seek_sequence(playing, -1.0f) &&
                  probe.bind_sequence(playing, "Hero", rock) && !probe.bind_sequence(playing, "Nobody", rock),
              "a sequence paused, sought and bound");
        check(probe.play_shot("cut.sequence.ron", "close") == ackee::SequenceHandle{4} &&
                  !probe.play_shot("cut.sequence.ron", "missing") && probe.screen_fade() == 0.25f,
              "a shot played, and the fade");
        check(probe.set_cine_camera(rig, ackee::CineControl::CraneArm, 2.5f) &&
                  !probe.set_cine_camera(rock, ackee::CineControl::Rail, 0.5f) &&
                  probe.cine_camera(rig, ackee::CineControl::Shake) == 5.5f &&
                  !probe.cine_camera(rock, ackee::CineControl::Rail) && probe.cine_look_at(rig, "Hero", 0.5f) &&
                  probe.cine_focus_on(rig, "Hero", 1.0f, 0.25f) && !probe.cine_look_at(rock, ""),
              "a rig driven");
        const std::array<std::string_view, 2> targets{"Hero", "Hero/Sword"};
        check(probe.record_take(targets) && probe.record_take({}) && probe.stop_take("takes/run.sequence.ron") &&
                  !probe.stop_take("takes/run.ron"),
              "a take recorded");
        check(g_cine_calls == "pause 3 true;pause 9 false;seek 3 0.75;seek 3 -1;bind 3 Hero 2;bind 3 Nobody 2;"
                              "shot cut.sequence.ron close;shot cut.sequence.ron missing;set 8 3 2.5;set 2 0 0.5;"
                              "look 8 Hero 0.5;focus 8 Hero 1 0.25;look 2  0;record Hero Hero/Sword;record;"
                              "stop takes/run.sequence.ron;stop takes/run.ron;",
              std::format("the calls: {}", g_cine_calls));
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_CINEMATICS_MINOR - 1;
        old_api.sequence_pause = nullptr;
        old_api.sequence_seek = nullptr;
        old_api.sequence_bind = nullptr;
        old_api.sequence_play_shot = nullptr;
        old_api.sequence_fade = nullptr;
        old_api.cine_camera_set = nullptr;
        old_api.cine_camera_get = nullptr;
        old_api.cine_camera_look_at = nullptr;
        old_api.cine_camera_focus_on = nullptr;
        old_api.take_record_start = nullptr;
        old_api.take_record_stop = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_cinematics() && !probe.pause_sequence(playing, true) && !probe.seek_sequence(playing, 0.5f) &&
                  !probe.bind_sequence(playing, "Hero", rock) && !probe.play_shot("cut.sequence.ron", "close") &&
                  probe.screen_fade() == 0.0f && !probe.set_cine_camera(rig, ackee::CineControl::Rail, 0.5f) &&
                  !probe.cine_camera(rig, ackee::CineControl::Rail) && !probe.cine_look_at(rig, "Hero") &&
                  !probe.cine_focus_on(rig, "Hero") && !probe.record_take(targets) &&
                  !probe.stop_take("takes/run.sequence.ron"),
              "an older host has no cinematics calls");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.51: the UI designer, here and on 1.50.
    {
        UiDesignerProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        g_ui_calls.clear();
        g_layout_text = "// " + std::string(5000, '-') +
                        "\n(root: (kind: Overlay, slot: (anchor: (0.0, 0.0, 1.0, 1.0)), children: [(id: \"title\", kind: Text(text: \"HP {hp}\"))]))";
        g_layout_generation = 1;
        const std::optional<std::string> text = probe.read_asset_text("ui/hud.ui.ron");
        check(probe.has_ui_designer() && text == g_layout_text && !probe.read_asset_text("ui/missing.ui.ron") &&
                  probe.asset_generation("ui/hud.ui.ron") == 1u && !probe.asset_generation("ui/missing.ui.ron"),
              "a text asset read again with room, and its generation");
        ackee::layout::Error error;
        std::optional<ackee::layout::Ui> ui = ackee::layout::Ui::load(probe, "ui/hud.ui.ron", &error);
        check(ui && ui->path == "ui/hud.ui.ron" && ui->generation == 1u && ui->layout.nodes.size() == 2 &&
                  !ackee::layout::Ui::load(probe, "ui/missing.ui.ron", &error) && error.line == 0 &&
                  error.message.find("ui/missing.ui.ron") != std::string::npos,
              "a layout loaded from the assets");
        check(!ui->reload_if_changed(probe), "nothing changed, nothing reloaded");
        g_layout_text += "\n";
        g_layout_text.insert(g_layout_text.find("[(id") + 1, "(id: \"bar\", kind: Rect), ");
        g_layout_generation = 2;
        check(ui->reload_if_changed(probe) && ui->generation == 2u && ui->layout.nodes.size() == 3 &&
                  !ui->reload_if_changed(probe),
              "a changed file reloaded once");
        g_layout_text = "(root: (kind: Nope))";
        g_layout_generation = 3;
        check(!ui->reload_if_changed(probe) && ui->generation == 3u && ui->layout.nodes.size() == 3,
              "a file that no longer reads is not taken");
        g_ui_calls.clear();
        const ackee::LayoutHandle hud = probe.open_layout("ui/hud.ui.ron");
        const ackee::LayoutHandle gone{9};
        check(hud == ackee::LayoutHandle{5} && !probe.open_layout("ui/missing.ui.ron") &&
                  probe.set_layout_number(hud, "hp", 120.0) && !probe.set_layout_number(gone, "hp", 1.0) &&
                  probe.set_layout_text(hud, "name", "Ada") && probe.set_layout_bool(hud, "sound", true) &&
                  probe.layout_number(hud, "hp") == 120.0 && !probe.layout_number(gone, "hp") &&
                  probe.layout_text(hud, "name") == g_long_screen && probe.layout_text(gone, "name").empty(),
              "values set and read");
        check(probe.set_layout_theme(hud, "contrast") && probe.play_layout_animation(hud, "in") &&
                  !probe.play_layout_animation(hud, "out") && probe.go_to_layout_state(hud, "open") &&
                  probe.draw_layout(hud) && !probe.draw_layout(gone) && probe.layout_fired(hud, "play") &&
                  !probe.layout_fired(hud, "quit"),
              "a layout drawn");
        check(probe.push_screen(hud, "menu") && probe.top_screen() == g_long_screen && probe.draw_screens() &&
                  probe.pop_screen() && probe.close_layout(hud) && !probe.close_layout(gone),
              "a stack of screens");
        check(g_ui_calls == "open ui/hud.ui.ron;open ui/missing.ui.ron;number 5 hp 120;number 9 hp 1;text 5 name Ada;"
                            "bool 5 sound true;theme 5 contrast;play 5 in;play 5 out;go 5 open;draw 5;draw 9;"
                            "push 5 menu;screens;pop;close 5;close 9;",
              std::format("the calls: {}", g_ui_calls));
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_UI_DESIGNER_MINOR - 1;
        old_api.asset_read_text = nullptr;
        old_api.asset_generation = nullptr;
        old_api.ui_layout_open = nullptr;
        old_api.ui_layout_close = nullptr;
        old_api.ui_layout_set_number = nullptr;
        old_api.ui_layout_set_text = nullptr;
        old_api.ui_layout_set_bool = nullptr;
        old_api.ui_layout_get_number = nullptr;
        old_api.ui_layout_get_text = nullptr;
        old_api.ui_layout_set_theme = nullptr;
        old_api.ui_layout_play = nullptr;
        old_api.ui_layout_go_to = nullptr;
        old_api.ui_layout_draw = nullptr;
        old_api.ui_layout_fired = nullptr;
        old_api.ui_screen_push = nullptr;
        old_api.ui_screen_pop = nullptr;
        old_api.ui_screen_top = nullptr;
        old_api.ui_screens_draw = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_ui_designer() && !probe.read_asset_text("ui/hud.ui.ron") &&
                  !probe.asset_generation("ui/hud.ui.ron") && !ackee::layout::Ui::load(probe, "ui/hud.ui.ron") &&
                  !ui->reload_if_changed(probe) && !probe.open_layout("ui/hud.ui.ron") && !probe.close_layout(hud) &&
                  !probe.set_layout_number(hud, "hp", 1.0) && !probe.set_layout_text(hud, "name", "Ada") &&
                  !probe.set_layout_bool(hud, "sound", true) && !probe.layout_number(hud, "hp") &&
                  probe.layout_text(hud, "name").empty() && !probe.set_layout_theme(hud, "") &&
                  !probe.play_layout_animation(hud, "in") && !probe.go_to_layout_state(hud, "open") &&
                  !probe.draw_layout(hud) && !probe.layout_fired(hud, "play") && !probe.push_screen(hud, "menu") &&
                  !probe.pop_screen() && !probe.top_screen() && !probe.draw_screens(),
              "an older host has no UI designer calls");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.51: low latency, here and on 1.50.
    {
        LowLatencyProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        g_latency_technology = ACKEE_LATENCY_TECH_NONE;
        g_latency_mode = ACKEE_LOW_LATENCY_OFF;
        g_latency_frame = 0;
        g_latency_driver_frames = 0;
        check(probe.has_low_latency() && !probe.low_latency_technology() &&
                  probe.low_latency_reason() == g_latency_reason,
              "no technology, and the reason read again with room");
        check(probe.low_latency() == ackee::LowLatencyMode::Off && probe.set_low_latency(ackee::LowLatencyMode::Boost) &&
                  probe.low_latency() == ackee::LowLatencyMode::Boost && g_latency_mode == ACKEE_LOW_LATENCY_BOOST &&
                  probe.set_low_latency(ackee::LowLatencyMode::On) && probe.low_latency() == ackee::LowLatencyMode::On &&
                  !probe.set_low_latency(static_cast<ackee::LowLatencyMode>(7)) &&
                  probe.low_latency() == ackee::LowLatencyMode::On,
              "a mode kept, and a value that is not a mode refused");
        check(!probe.latency_report(), "no report before a frame was presented");
        g_latency_frame = 42;
        check(probe.latency_report() == ackee::LatencyReport{42, 21.5f, std::nullopt},
              "the engine's own measure, with nothing from the driver yet");
        g_latency_technology = ACKEE_LATENCY_TECH_NVIDIA_REFLEX;
        g_latency_driver_frames = 2;
        const std::optional<ackee::LatencyTechnology> technology = probe.low_latency_technology();
        check(technology == ackee::LatencyTechnology::NvidiaReflex &&
                  ackee::latency_technology_name(*technology) == "NVIDIA Reflex" && !probe.low_latency_reason(),
              "a technology with its name, and no reason");
        const ackee::DriverLatency driver{2, 10.0f, 5.5f, 7.75f, 2.0f, 3.0f, 0.5f, 3.5f, 3.75f, 7.25f};
        check(probe.latency_report() == ackee::LatencyReport{42, 21.5f, driver}, "the driver's figures");
        g_latency_technology = 9;
        g_latency_mode = 9;
        check(!probe.low_latency_technology() && probe.low_latency() == ackee::LowLatencyMode::Off,
              "a technology and a mode newer than the SDK read as none and off");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_LOW_LATENCY_MINOR - 1;
        old_api.low_latency_technology = nullptr;
        old_api.low_latency_reason = nullptr;
        old_api.low_latency_set = nullptr;
        old_api.low_latency_get = nullptr;
        old_api.latency_report = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_low_latency() && !probe.low_latency_technology() && !probe.low_latency_reason() &&
                  !probe.set_low_latency(ackee::LowLatencyMode::On) &&
                  probe.low_latency() == ackee::LowLatencyMode::Off && !probe.latency_report(),
              "an older host has no low latency calls");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.50: DLC, here and on 1.49.
    {
        DlcProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        g_dlc_calls.clear();
        check(probe.has_dlc() && probe.dlc_owned(1001) && !probe.dlc_owned(1002), "owned DLC");
        check(probe.open_store(1002, true) && probe.open_store(1003, false), "the store's pages");
        check(probe.take_dlc_installed() == 1002u && !probe.take_dlc_installed(), "a DLC installed, once");
        check(g_dlc_calls == "store 1002 cart;store 1003 page;", std::format("the calls: {}", g_dlc_calls));
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_DLC_MINOR - 1;
        old_api.dlc_owned = nullptr;
        old_api.store_open = nullptr;
        old_api.dlc_take_installed = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        g_dlc_installed = 1004;
        check(!probe.has_dlc() && !probe.dlc_owned(1001) && !probe.open_store(1002, true) &&
                  !probe.take_dlc_installed(),
              "an older host owns nothing");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.49: what the phases since 1.44 left for a call, here and on 1.48.
    {
        FollowUpsProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        g_follow_up_calls.clear();
        const ackee::Entity nine = ackee::Entity(AckeeEntity{9, 1});
        const ackee::Entity other = ackee::Entity(AckeeEntity{3, 1});
        check(probe.has_host_migration() && probe.net_set_host_migration(true) && probe.net_host_migration() &&
                  !probe.net_set_host_migration(false) && !probe.net_host_migration(),
              "host migration");
        check(probe.has_services_reason() && probe.platform_services_reason() == "the game has no Steam app id",
              "the store's reason");
        check(probe.has_save_delete() && probe.delete_save("slot1") && !probe.delete_save("slot2"), "saves deleted");
        check(probe.has_sky_night(), "the sky's night");
        probe.sky_image_weight(0.25f);
        probe.sky_night(2.0f, true);
        check(probe.has_eq() && probe.set_bus_eq(ackee::Bus::Music, ackee::EqBand::Peak, 3000.0f, -6.0f, 1.4f, 0.5f) &&
                  probe.set_sound_eq(ackee::Sound{7}, ackee::EqBand::HighShelf, 8000.0f, 3.0f, 0.7f) &&
                  !probe.set_sound_eq(ackee::Sound{}, ackee::EqBand::LowShelf, 100.0f, 0.0f, 1.0f),
              "equalisers");
        check(probe.has_lens_drops() && probe.lens_drops(), "lens drops on");
        probe.set_lens_drops(false);
        check(!probe.lens_drops(), "lens drops off");
        g_lens_drops = true;
        const std::vector<ackee::InputBinding> bindings = probe.input_bindings("", "forward");
        check(probe.has_input_bindings() && bindings.size() == 2 &&
                  bindings[0] == ackee::InputBinding::key(ackee::Key::W) &&
                  bindings[1] == ackee::InputBinding::pad_axis(ackee::PadAxis::LeftY, false, 0.5f) &&
                  probe.input_bindings("", "jump").empty(),
              "bindings read");
        const std::vector<ackee::InputBinding> two{ackee::InputBinding::key(ackee::Key::Up),
                                                   ackee::InputBinding::pad_axis(ackee::PadAxis::LeftY, true, 0.25f)};
        check(probe.set_input_bindings("on_foot", "forward", two) &&
                  !probe.set_input_bindings("", "jump", std::span<const ackee::InputBinding>{}),
              "bindings set");
        check(probe.has_accessible(), "widgets for a screen reader");
        probe.ui_accessible(ackee::AccessRole::Slider, "Volume: 80%", true);
        check(probe.set_world_canvas_depth_test(nine, true) && !probe.set_world_canvas_depth_test(other, false),
              "a world canvas's depth test");
        check(probe.has_crowd_bands() && probe.crowd_bands(nine) == ackee::CrowdBands{20.0f, 50.0f, 300.0f} &&
                  !probe.crowd_bands(other) && probe.set_crowd_bands(nine, ackee::CrowdBands{10.0f, 40.0f, 0.0f}) &&
                  !probe.set_crowd_bands(other, ackee::CrowdBands{}),
              "a crowd's bands");
        check(probe.has_impostors() && probe.set_impostor(nine, ackee::Impostor{}) &&
                  !probe.set_impostor(other, ackee::Impostor{30.0f, 2.0f, 4, 64, false, false}) &&
                  probe.clear_impostor(nine) && !probe.clear_impostor(other),
              "impostors");
        check(probe.has_particle_state() && probe.particle_count(nine) == 42 && probe.particle_count(other) == 0 &&
                  probe.particle_state_hash(nine) == 0x1234'5678'9abc'def0ull && probe.particle_state_hash(other) == 0,
              "particles");
        check(g_follow_up_calls ==
                  "delete slot1;delete slot2;image 0.25;night 2 true;bus eq 3 1 3000 -6 1.4 0.5;"
                  "sound eq 7 2 8000 3 0.7 0;sound eq 0 0 100 0 1 0;bind on_foot/forward 0:44:0:0 4:1:1:0.25;"
                  "bind /jump;widget 3 Volume: 80% true;depth 9 true;depth 3 false;bands 9 10 40 0;bands 3 0 0 0;"
                  "impostor 9 60 6 8 128 1 1;impostor 3 30 2 4 64 0 0;",
              std::format("the calls: {}", g_follow_up_calls));
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_REQUIREMENTS_MINOR - 1;
        old_api.net_set_host_migration = nullptr;
        old_api.net_host_migration = nullptr;
        old_api.platform_services_reason = nullptr;
        old_api.save_delete = nullptr;
        old_api.sky_image_weight = nullptr;
        old_api.sky_night_set = nullptr;
        old_api.audio_bus_eq_set = nullptr;
        old_api.sound_eq_set = nullptr;
        old_api.weather_lens_drops_set = nullptr;
        old_api.weather_lens_drops_get = nullptr;
        old_api.input_bindings_get = nullptr;
        old_api.input_bindings_set = nullptr;
        old_api.ui_accessible = nullptr;
        old_api.ui_world_canvas_depth_test = nullptr;
        old_api.crowd_bands_set = nullptr;
        old_api.crowd_bands_get = nullptr;
        old_api.impostor_set = nullptr;
        old_api.impostor_clear = nullptr;
        old_api.particle_count = nullptr;
        old_api.particle_state_hash = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        g_follow_up_calls.clear();
        probe.sky_image_weight(0.5f);
        probe.sky_night(1.0f, false);
        probe.set_lens_drops(false);
        probe.ui_accessible(ackee::AccessRole::Button, "Quit", false);
        check(!probe.has_host_migration() && !probe.net_set_host_migration(true) && !probe.net_host_migration() &&
                  !probe.has_services_reason() && !probe.platform_services_reason() && !probe.has_save_delete() &&
                  !probe.delete_save("slot1") && !probe.has_sky_night() && !probe.has_eq() &&
                  !probe.set_bus_eq(ackee::Bus::Music, ackee::EqBand::Peak, 3000.0f, -6.0f, 1.4f) &&
                  !probe.set_sound_eq(ackee::Sound{7}, ackee::EqBand::Peak, 3000.0f, -6.0f, 1.4f) &&
                  !probe.has_lens_drops() && !probe.lens_drops() && !probe.has_input_bindings() &&
                  probe.input_bindings("", "forward").empty() && !probe.set_input_bindings("", "forward", two) &&
                  !probe.has_accessible() && !probe.set_world_canvas_depth_test(nine, true) &&
                  !probe.has_crowd_bands() && !probe.crowd_bands(nine) &&
                  !probe.set_crowd_bands(nine, ackee::CrowdBands{}) && !probe.has_impostors() &&
                  !probe.set_impostor(nine, ackee::Impostor{}) && !probe.clear_impostor(nine) &&
                  !probe.has_particle_state() && probe.particle_count(nine) == 0 &&
                  probe.particle_state_hash(nine) == 0 && g_follow_up_calls.empty() && g_lens_drops,
              "an older host has none of the 1.49 calls");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.48: crowd agents, here and on 1.47.
    {
        CrowdAgentsProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        g_crowd_agent_calls.clear();
        const ackee::Entity crowd = ackee::Entity(AckeeEntity{9, 1});
        const ackee::Entity other = ackee::Entity(AckeeEntity{3, 1});
        check(probe.has_crowd_agents() && probe.crowd_agent_count(crowd) == 30 && probe.crowd_agent_count(other) == 0 &&
                  probe.crowd_arrived_count(crowd) == 4 && probe.crowd_arrived_count(other) == 0,
              "a walking crowd's counts");
        check(probe.add_crowd_agent(crowd, ackee::Vec3{0.0f, 5.0f, -5.0f}, ackee::Vec3{20.0f, 0.0f, 10.0f}) == 30u &&
                  !probe.add_crowd_agent(other, ackee::Vec3{}, ackee::Vec3{}),
              "agents added");
        const std::optional<ackee::CrowdAgent> agent = probe.crowd_agent(crowd, 3);
        check(agent ==
                      ackee::CrowdAgent{ackee::Vec3{1.0f, 0.0f, 2.0f}, ackee::Vec3{0.5f, 0.0f, -0.5f},
                                        ackee::Vec3{20.0f, 0.0f, 10.0f}, true, 2} &&
                  !probe.crowd_agent(crowd, 4)->arrived && !probe.crowd_agent(crowd, 30) &&
                  !probe.crowd_agent(other, 0),
              "an agent read");
        check(probe.set_crowd_agent_goal(crowd, 3, ackee::Vec3{-20.0f, 1.0f, 10.0f}) &&
                  !probe.set_crowd_agent_goal(crowd, 30, ackee::Vec3{}) && probe.remove_crowd_agent(crowd, 3) &&
                  !probe.remove_crowd_agent(other, 3),
              "agents sent and removed");
        check(g_crowd_agent_calls ==
                  "add 9 0 -5 20 10;add 3 0 0 0 0;goal 9 3 -20 10;goal 9 30 0 0;remove 9 3;remove 3 3;",
              std::format("the calls: {}", g_crowd_agent_calls));
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_CROWD_AGENTS_MINOR - 1;
        old_api.crowd_agent_count = nullptr;
        old_api.crowd_arrived_count = nullptr;
        old_api.crowd_agent_add = nullptr;
        old_api.crowd_agent_remove = nullptr;
        old_api.crowd_agent_set_goal = nullptr;
        old_api.crowd_agent = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_crowd_agents() && probe.crowd_agent_count(crowd) == 0 &&
                  probe.crowd_arrived_count(crowd) == 0 &&
                  !probe.add_crowd_agent(crowd, ackee::Vec3{}, ackee::Vec3{}) && !probe.remove_crowd_agent(crowd, 3) &&
                  !probe.set_crowd_agent_goal(crowd, 3, ackee::Vec3{}) && !probe.crowd_agent(crowd, 3),
              "an older host has no crowd agents");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.47: required components and observers, here and on 1.46.
    {
        ReactivityProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        g_reactivity_calls.clear();
        const ackee::Entity me = ackee::Entity(AckeeEntity{7, 3});
        const ackee::Entity hero = ackee::Entity(AckeeEntity{6, 1});
        check(probe.has_reactivity() && probe.require_component("Ward", "Shield") &&
                  !probe.require_component("Ward", "Ward") && !probe.require_component("Ward", "Nothing"),
              "requirements");
        check(probe.observe(me, "CppObserver", "seen", ackee::Observe::added, "Shield") == 40u &&
                  probe.observe(me, "CppObserver", "heard", ackee::Observe::event, "ping") == 43u &&
                  !probe.observe(hero, "CppObserver", "lost", ackee::Observe::removed, "Shield") &&
                  !probe.observe(me, "CppObserver", "seen", ackee::Observe::added, "Nothing"),
              "observers added");
        const std::optional<std::uint32_t> changed =
            probe.observe(me, "CppObserver", "seen", ackee::Observe::changed, "Ward");
        check(changed == 41u && probe.stop_observing(*changed) && !probe.stop_observing(99), "an observer stopped");
        check(probe.trigger_event(hero, "ping") && !probe.trigger_event(hero, "") && !probe.trigger_event(me, "ping"),
              "events triggered");
        check(g_reactivity_calls == "require Ward Shield;require Ward Ward;require Ward Nothing;observe 7 CppObserver "
                                    "seen 0 Shield;observe 7 CppObserver heard 3 ping;observe 6 CppObserver lost 2 "
                                    "Shield;observe 7 CppObserver seen 0 Nothing;observe 7 CppObserver seen 1 Ward;stop "
                                    "41;stop 99;trigger 6 ping;trigger 6 ;trigger 7 ping;",
              std::format("the calls: {}", g_reactivity_calls));
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_REACTIVITY_MINOR - 1;
        old_api.component_require = nullptr;
        old_api.observer_add = nullptr;
        old_api.observer_remove = nullptr;
        old_api.event_trigger = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_reactivity() && !probe.require_component("Ward", "Shield") &&
                  !probe.observe(me, "CppObserver", "seen", ackee::Observe::added, "Shield") &&
                  !probe.stop_observing(41) && !probe.trigger_event(hero, "ping"),
              "an older host has no reactivity");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.46: full-body IK, here and on 1.45.
    {
        FullBodyProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        g_full_body_calls.clear();
        const ackee::Entity hero = ackee::Entity(AckeeEntity{6, 1});
        const ackee::Entity other = ackee::Entity(AckeeEntity{3, 1});
        check(probe.has_full_body() &&
                  probe.set_effector(hero, "left_hand", ackee::Vec3{0.5f, 1.5f, 0.0f}, std::nullopt, 1.0f) &&
                  probe.set_effector(hero, "head", ackee::Vec3{0.0f, 1.75f, 0.0f}, ackee::Quat::identity(), 0.5f) &&
                  !probe.set_effector(hero, "tail", ackee::Vec3{}, std::nullopt, 1.0f) &&
                  !probe.set_effector(other, "left_hand", ackee::Vec3{}, std::nullopt, 1.0f),
              "effectors set");
        check(probe.pin_effector(hero, "left_foot", 1.0f) && probe.clear_effector(hero, "head") &&
                  probe.set_ik_joint(hero, "spine", 0.5f, 30.0f) && !probe.set_ik_joint(hero, "tail", 0.5f, 30.0f) &&
                  probe.set_ik_body(hero, 0.25f, 0.75f) && !probe.set_ik_body(other, 1.0f, 1.0f),
              "pins, joints and the body");
        check(probe.effector_error(hero, "left_hand") == 0.125f && !probe.effector_error(hero, "head") &&
                  !probe.effector_error(other, "left_hand"),
              "an effector's error");
        check(g_full_body_calls == "set left_hand 1.5 false 1;set head 1.75 true 0.5;set tail 0 false 1;set left_hand 0 "
                                   "false 1;pin left_foot 1;clear head;joint spine 0.5 30;joint tail 0.5 30;body 0.25 "
                                   "0.75;body 1 1;",
              std::format("the calls: {}", g_full_body_calls));
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_FULL_BODY_MINOR - 1;
        old_api.fbik_set_effector = nullptr;
        old_api.fbik_effector_error = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_full_body() && !probe.set_effector(hero, "left_hand", ackee::Vec3{}, std::nullopt, 1.0f) &&
                  !probe.effector_error(hero, "left_hand"),
              "an older host has no full body");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.45: synths, here and on 1.44.
    {
        SynthProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        g_synth_calls.clear();
        const auto engine = probe.play_synth("engine.synth.ron", 0.8f);
        check(probe.has_synths() && engine == ackee::SynthHandle{4} && !probe.play_synth("nope.synth.ron", 1.0f),
              "a synth starts by path");
        const auto horn = probe.play_synth_at("horn.synth.ron", ackee::Vec3{3.0f, 0.0f, 1.0f}, 1.0f);
        check(horn == ackee::SynthHandle{5} && probe.set_synth_position(*horn, ackee::Vec3{0.0f, 0.0f, 9.0f}),
              "a synth at a point");
        check(probe.set_synth_parameter(*engine, "rpm", 2500.0f) && !probe.set_synth_parameter(*engine, "load", 1.0f) &&
                  probe.synth_parameter(*engine, "rpm") == 2500.0f && !probe.synth_parameter(*horn, "rpm") &&
                  probe.fire_synth_trigger(*engine, "backfire") && probe.synth_playing(*engine) &&
                  !probe.synth_playing(*horn) && probe.stop_synth(*engine, 0.5f),
              "parameters, triggers and a stop");
        check(g_synth_calls == "play engine.synth.ron 0.8;play nope.synth.ron 1;at 3;move 5 9;set 4 rpm 2500;set 4 load "
                               "1;trigger 4 backfire;stop 4 0.5;",
              std::format("the calls: {}", g_synth_calls));
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_SYNTH_MINOR - 1;
        old_api.synth_play = nullptr;
        old_api.synth_set = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_synths() && !probe.play_synth("engine.synth.ron", 1.0f) &&
                  !probe.set_synth_parameter(ackee::SynthHandle{4}, "rpm", 1.0f),
              "an older host plays no synths");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.44: crowds and post effects, here and on 1.43.
    {
        ExtrasProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        g_extras_calls.clear();
        const ackee::Entity crowd = ackee::Entity(AckeeEntity{9, 1});
        const ackee::Entity other = ackee::Entity(AckeeEntity{3, 1});
        check(probe.has_render_extras() && probe.crowd_member_count(crowd) == 12 &&
                  probe.crowd_member_count(other) == 0,
              "a crowd's size");
        check(probe.crowd_member(crowd, 4) ==
                      ackee::CrowdMember{ackee::Vec3{1.0f, 0.0f, 2.0f}, 0.5f, 1.0f, 1, 0.25f, 1.5f} &&
                  !probe.crowd_member(crowd, 12) && !probe.crowd_member(other, 0),
              "a member");
        ackee::CrowdMember walker;
        walker.clip = 2;
        walker.speed = 0.5f;
        check(probe.set_crowd_member(crowd, 3, walker) && probe.add_crowd_member(crowd, walker) == 12u &&
                  !probe.add_crowd_member(other, walker) && probe.play_crowd_clip(crowd, 5, "wave", 0.5f, 2.0f),
              "members placed and played");
        check(probe.set_post_effect_parameter("vignette", "strength", {0.7f, 0.0f, 0.0f, 1.0f}) &&
                  probe.post_effect_parameter("vignette", "strength") == std::array<float, 4>{0.4f, 0.0f, 0.0f, 1.0f} &&
                  !probe.post_effect_parameter("grain", "amount") && probe.enable_post_effect("vignette", false),
              "post effects");
        check(g_extras_calls == "set 3 2 0.5;play 5 wave 0.5 2;post vignette strength 0.7 1;enable vignette false;",
              std::format("the calls: {}", g_extras_calls));
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_RENDER_EXTRAS_MINOR - 1;
        old_api.vat_member_count = nullptr;
        old_api.post_effect_set = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_render_extras() && probe.crowd_member_count(crowd) == 0 &&
                  !probe.set_post_effect_parameter("vignette", "strength", {1.0f, 0.0f, 0.0f, 0.0f}),
              "an older host has no crowds");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.43: destruction and soft bodies, here and on 1.42.
    {
        DestructionProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        g_destruction_calls.clear();
        const ackee::Entity wall = ackee::Entity(AckeeEntity{7, 1});
        const ackee::Entity jelly = ackee::Entity(AckeeEntity{8, 1});
        check(probe.has_destruction() && probe.destruction_damage_at(ackee::Vec3{0.0f, 2.0f, 0.0f}, 1.5f, 400.0f) == 3 &&
                  probe.destructible_damage(wall, ackee::Vec3{}, 1.0f, 50.0f) == 2 &&
                  probe.destructible_shatter(wall) == 40,
              "blows");
        check(probe.destructible_state(wall) == ackee::DestructibleState{16, 5, 40, 12} &&
                  !probe.destructible_state(jelly) && probe.destructible_hash(wall) == 0x1234'5678'9abc'def0ULL,
              "a destructible's state and hash");
        check(probe.soft_body_impulse(jelly, ackee::Vec3{}, 0.5f, ackee::Vec3{0.0f, 9.0f, 0.0f}) &&
                  probe.soft_body_volume(jelly) == 0.97f && !probe.soft_body_volume(wall) &&
                  probe.soft_body_set_compliance(jelly, 0.01f, 0.0f),
              "a soft body");
        check(g_destruction_calls == "area 2 1.5 400;hit 7 50;push 8 9;soft 8 0.01;",
              std::format("the calls: {}", g_destruction_calls));
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_DESTRUCTION_MINOR - 1;
        old_api.destruction_damage_at = nullptr;
        old_api.destructible_state = nullptr;
        old_api.soft_body_volume = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_destruction() && probe.destruction_damage_at(ackee::Vec3{}, 1.0f, 1.0f) == 0 &&
                  !probe.destructible_state(wall) && !probe.soft_body_volume(jelly),
              "an older host breaks nothing");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.42: staying connected, here and on 1.41.
    {
        ConnectionProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        g_voice_calls.clear();
        probe.voice_set_mode(ackee::TalkMode::PushToTalk);
        probe.voice_set_push_to_talk(true);
        probe.voice_set_muted(false);
        probe.voice_mute_player(3, true);
        probe.voice_set_volume(2, 1.5f);
        probe.voice_set_range(20.0f);
        probe.voice_set_range(std::nullopt);
        check(g_voice_calls == "mode 1;ptt true;muted false;mute 3 true;volume 2 1.5;range 20;range 0;",
              std::format("the voice calls: {}", g_voice_calls));
        check(probe.has_staying_connected() && probe.voice_talking(2) && !probe.voice_talking(3) &&
                  probe.voice_sending() && probe.net_reconnecting(),
              "who talks, and the line");
        const auto events = probe.connection_events();
        check(events.size() == 2 &&
                  events[0] == ackee::ConnectionEvent{ackee::ConnectionEvent::Kind::Rejoined, 2, 5} &&
                  events[1].kind == ackee::ConnectionEvent::Kind::HostLeft && events[1].client == 1,
              "the connection's events, an unknown kind skipped");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_STAYING_CONNECTED_MINOR - 1;
        old_api.voice_set_mode = nullptr;
        old_api.voice_talking = nullptr;
        old_api.net_connection_events = nullptr;
        old_api.net_reconnecting = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        g_voice_calls.clear();
        probe.voice_set_mode(ackee::TalkMode::Off);
        check(!probe.has_staying_connected() && !probe.voice_talking(2) && probe.connection_events().empty() &&
                  !probe.net_reconnecting() && g_voice_calls.empty(),
              "an older host has no voice and no events");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.41: local players and the pads' extras, here and on 1.40.
    {
        PlayersProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        probe.set_players_joining(true);
        check(probe.has_local_players() && g_joining && probe.player_count() == 2, "joining and a count");
        const auto keyboard = probe.player_info(0);
        const auto second = probe.player_info(1);
        check(keyboard && !keyboard->pad && !keyboard->family && !keyboard->lost, "a keyboard player");
        check(second && second->pad == ackee::Pad::slot(2) && second->family == ackee::PadFamily::Steam &&
                  second->lost && !probe.player_info(2),
              "a lost Steam pad player, and nobody third");
        const auto events = probe.player_events();
        check(events.size() == 2 && events[0] == ackee::PlayerEvent{ackee::PlayerEvent::Kind::Joined, 1} &&
                  events[1].kind == ackee::PlayerEvent::Kind::Lost,
              "the frame's events");
        check(probe.player_action_down(1, "Jump") && !probe.player_action_down(0, "Jump") &&
                  probe.player_action_pressed(0, "Jump") && probe.player_axis(1, "MoveRight") == -0.5f &&
                  probe.player_vector(0, "Move").y == 1.0f,
              "a player's actions");
        g_player_calls.clear();
        probe.player_push_context(1, "Driving");
        probe.player_pop_context(1, "Driving");
        probe.player_rebind(0, "", "Jump");
        check(probe.player_rumble(1, 0.5f, 0.0f, 0.1f) && !probe.remove_player(0) && probe.remove_player(1),
              "rumble and removal");
        const ackee::Pad pad = ackee::Pad::slot(3);
        const auto caps = probe.pad_capabilities(pad);
        check(caps.motion && caps.adaptive_triggers && !caps.hd_haptics && probe.pad_capabilities().motion == false,
              "capabilities");
        check(probe.pad_motion(pad)->gyro.y == 2.0f && !probe.pad_motion(), "motion");
        check(probe.set_trigger_effect(pad, true, ackee::TriggerEffect{ackee::TriggerEffect::Kind::Weapon, 0.2f, 0.6f, 1.0f}) &&
                  !probe.haptic_pulse(pad, false, 0.5f, 0.1f) && probe.on_steam_deck(),
              "trigger effects, haptics and the deck");
        check(g_player_calls == "push 1 Driving;pop 1 Driving;rebind 0 /Jump;rumble 1 0.5;trigger 4 true 2 0.6;haptic 4 false 0.5;",
              std::format("the calls: {}", g_player_calls));
        // ABI 1.53: which pad Steam Input reads.
        check(probe.has_pad_steam_input() && probe.pad_steam_input(ackee::Pad::slot(7)) && !probe.pad_steam_input(pad) &&
                  !probe.pad_steam_input(),
              "Steam Input reads slot 7, not slot 3 or the player's pad");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
        {
            // A 1.52 host has no `pad_steam_input`; the SDK must not reach for it.
            AckeeApi api_1_52 = g_api;
            api_1_52.abi_minor = ACKEE_STEAM_INPUT_MINOR - 1;
            api_1_52.pad_steam_input = nullptr;
            AckeeContext ctx_1_52{&api_1_52, &g_engine, AckeeEntity{7, 3}};
            ackee::detail::ComponentAccess::set_context(probe, &ctx_1_52);
            check(!probe.has_pad_steam_input() && !probe.pad_steam_input(ackee::Pad::slot(7)),
                  "a 1.52 host's pads are none of them Steam's");
            ackee::detail::ComponentAccess::set_context(probe, nullptr);
        }
        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_LOCAL_PLAYERS_MINOR - 1;
        old_api.player_count = nullptr;
        old_api.player_info = nullptr;
        old_api.pad_capabilities = nullptr;
        old_api.steam_deck = nullptr;
        old_api.pad_steam_input = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_local_players() && probe.player_count() == 0 && !probe.player_info(0) &&
                  probe.pad_capabilities(pad) == ackee::PadCapabilities{} && !probe.on_steam_deck(),
              "an older host has no players and no extras");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.40: UI and accessibility, here and on 1.39.
    {
        UiProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        const ackee::Rect r{0.0f, 0.0f, 10.0f, 10.0f};
        g_ui_draws.clear();
        probe.ui_rounded_rect(r, 4.0f, ackee::Color::white());
        probe.ui_border(r, 2.0f, 4.0f, ackee::Color::white());
        probe.ui_linear_gradient(r, 0.0f, ackee::Color{0.5f, 0.0f, 0.0f, 1.0f}, ackee::Color::white());
        probe.ui_radial_gradient(r, ackee::Color::white(), ackee::Color{0.0f, 0.0f, 0.0f, 0.0f});
        probe.ui_nine_slice(r, "ui/panel.png", ackee::Rect{0.25f, 0.25f, 0.25f, 0.25f}, ackee::Rect{8.0f, 8.0f, 8.0f, 8.0f});
        probe.ui_quad({5.0f, 5.0f}, {4.0f, 4.0f}, 1.5f, ackee::Color::white());
        probe.ui_rich_text({0.0f, 0.0f}, 20.0f, "[b]Go[/b]", ackee::Color::white(), ackee::Align::Center,
                           ackee::Font{}, ackee::Font{3});
        check(probe.has_ui_v2() && g_ui_draws == "rounded 4 border 2 linear 0.5 radial 0 nine ui/panel.png 0.25 "
                                                 "quad 1.5 0 1 rich 1 3 [b]Go[/b] ",
              std::format("the draws: {}", g_ui_draws));
        const std::string coins = probe.text_count("hud.coins", 3);
        check(coins.starts_with("hud.coins count=3") && coins.size() == 17 + 80, "a string read twice, with its count");
        check(probe.text("menu.play").starts_with("menu.play."), "a string without arguments");
        check(probe.locale() == "pt-BR", "the locale");
        check(probe.show_caption("Ada", "line.1", 2.0f) && g_caption == "Ada: line.1", "a caption");
        bool drew = false;
        check(probe.ui_on_world(ackee::Entity{AckeeEntity{6, 1}}, [&] { drew = true; }) && drew && g_world_target == 0,
              "a world canvas drawn on, then the screen again");
        drew = false;
        check(!probe.ui_on_world(ackee::Entity{AckeeEntity{4, 1}}, [&] { drew = true; }) && !drew,
              "no world canvas, nothing drawn");
        const auto hit = probe.ui_world_hit(ackee::Entity{AckeeEntity{5, 1}});
        check(hit && hit->x == 12.0f && !probe.ui_world_hit(ackee::Entity{AckeeEntity{6, 1}}), "a world hit");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_UI_MINOR - 1;
        old_api.text_get = nullptr;
        old_api.ui_world_hit = nullptr;
        old_api.caption_show = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_ui_v2() && probe.text("menu.play") == "menu.play" && probe.locale() == "en" &&
                  !probe.show_caption("", "x", 1.0f) && !probe.ui_world_hit(ackee::Entity{AckeeEntity{5, 1}}),
              "an older host answers with the key and has no captions or world canvases");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.39: 2D, here and on 1.38.
    {
        TwoDProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        const ackee::Entity me{AckeeEntity{7, 3}};
        const auto velocity = probe.body2d_velocity(me);
        check(probe.has_2d() && velocity && velocity->linear.x == 1.5f && velocity->angular == 0.25f, "a velocity");
        check(probe.set_body2d_velocity(me, {3.0f, 0.0f}, 0.0f) && g_velocity_set == 3.0f, "a velocity set");
        check(probe.body2d_impulse(me, {5.0f, 0.0f}) && g_impulse_x == 5.0f, "an impulse");
        const auto hit = probe.raycast_2d({0.0f, 0.0f}, {1.0f, 0.0f}, 10.0f);
        check(hit && hit->distance == 3.0f && hit->point.x == 4.0f && hit->normal.y == 1.0f, "a 2D ray");
        const auto moved = probe.move_character_2d(me, {0.1f, 0.0f});
        check(moved.moved && moved.grounded, "a 2D move");
        check(probe.tile(me, "ground", 0, 0) == 46u && !probe.tile(me, "ground", 1, 0), "tiles read");
        check(probe.set_tile(me, "ground", 0, 0, std::nullopt) && g_tile_set == ACKEE_NO_TILE, "a tile emptied");
        check(probe.paint_terrain(me, "ground", "grass", 0, 0) && g_terrain == "grass", "terrain painted");
        check(probe.play_skeleton_2d(me, "walk") && g_clip2d == "walk", "a clip played");
        check(probe.set_light_2d(me, {1.0f, 1.0f, 1.0f}, 2.0f, 6.0f) && g_light_radius == 6.0f, "a light set");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_TWO_D_MINOR - 1;
        old_api.body2d_velocity = nullptr;
        old_api.tile_get = nullptr;
        old_api.raycast_2d = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_2d() && !probe.body2d_velocity(me) && !probe.tile(me, "ground", 0, 0) &&
                  !probe.raycast_2d({0.0f, 0.0f}, {1.0f, 0.0f}, 1.0f),
              "an older host has none of them");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.38: a floating origin, here and on 1.37.
    {
        OriginProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        const auto origin = probe.world_origin();
        check(probe.has_world_origin() && origin.floating && origin.x == 30720.0 && origin.z == -2048.0 &&
                  origin.epoch == 15,
              "the origin");
        check(probe.rebase_world_origin(40960.0, 0.0, 0.0) && g_rebased_x == 40960.0, "a rebase asked for");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_WORLD_ORIGIN_MINOR - 1;
        old_api.world_origin_get = nullptr;
        old_api.world_origin_rebase = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_world_origin() && probe.world_origin().x == 0.0 && !probe.world_origin().floating &&
                  !probe.rebase_world_origin(1.0, 2.0, 3.0),
              "an older host has none of them");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.37: gameplay frameworks, here and on 1.36.
    {
        FrameworksProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        const ackee::Entity me{AckeeEntity{7, 3}};
        check(probe.has_gameplay_frameworks(), "the fake host is ABI 1.37 or newer");
        check(probe.add_tag(me, "Status.Burning") && probe.has_tag(me, "Status") && !probe.has_tag(me, "Weapon") &&
                  probe.remove_tag(me, "Status.Burning") && !probe.has_tag(me, "Status"),
              "tags");
        check(probe.set_attribute_base(me, "health", 80.0f) && probe.attribute_base(me, "health") == 80.0f &&
                  probe.attribute(me, "health") == 40.0f && !probe.attribute(me, "mana"),
              "attributes");
        check(probe.apply_effect(me, "effects/burn.effect.ron") == std::uint64_t{7} &&
                  probe.apply_effect(me, "effects/hit.effect.ron", true) == std::uint64_t{8} &&
                  probe.remove_effect(me, 7) && probe.settle_effect(me, 8, false),
              "effects");
        const auto damage = probe.table_cell("tables/weapons.table.ron", "rifle", "damage");
        const auto label = probe.table_cell("tables/weapons.table.ron", "rifle", "label");
        const auto rows = probe.table_rows("tables/weapons.table.ron");
        check(damage && damage->kind == ackee::CellKind::Float && damage->number == 12.5 && label &&
                  label->text == "Rifle, \"M4\"" && rows.size() == 2 && rows[1] == "pistol" &&
                  !probe.table_cell("tables/weapons.table.ron", "rifle", "weight"),
              "tables");
        const auto slots = probe.find_smart_slots("Interaction.Sit, !Status.Broken", ackee::Vec3{}, 5.0f);
        check(slots.size() == 1 && slots[0].object.index() == 9 && slots[0].slot == 1 && slots[0].yaw == 90.0f &&
                  probe.claim_slot(slots[0].object, slots[0].slot, me) &&
                  probe.release_slot(slots[0].object, slots[0].slot, me),
              "smart objects");
        check(probe.push_input_context("Vehicle") && probe.pop_input_context("Vehicle") &&
                  probe.input_vector("Move") == ackee::Vec2{-0.5f, 0.5f} && probe.rebind_action("OnFoot", "Interact") &&
                  g_frameworks.rebound == "OnFoot/Interact" && probe.reset_binding("", "Jump"),
              "input contexts");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);

        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_GAMEPLAY_MINOR - 1;
        old_api.tag_add = nullptr;
        old_api.tag_has = nullptr;
        old_api.attribute_get = nullptr;
        old_api.effect_apply = nullptr;
        old_api.table_get = nullptr;
        old_api.smart_object_find = nullptr;
        old_api.input_context_push = nullptr;
        old_api.input_vector = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_gameplay_frameworks() && !probe.add_tag(me, "A") && !probe.has_tag(me, "A") &&
                  !probe.attribute(me, "health") && !probe.apply_effect(me, "x") &&
                  !probe.table_cell("t", "k", "c") && probe.find_smart_slots("", ackee::Vec3{}, 1.0f).empty() &&
                  !probe.push_input_context("Vehicle") && probe.input_vector("Move") == ackee::Vec2{},
              "an older host has none of them");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.36: the weather over the world, here and on 1.35.
    {
        WeatherMapProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        check(probe.has_weather_map(), "the fake host is ABI 1.36 or newer");
        const auto summit = probe.weather_at(ackee::Vec3{0.0f, 2000.0f, 0.0f});
        const auto shore = probe.weather_at(ackee::Vec3{0.0f, 2.0f, 0.0f});
        check(summit && summit->kind == ackee::PrecipitationKind::Snow && summit->temperature == -4.0f &&
                  shore && shore->kind == ackee::PrecipitationKind::Rain && shore->visibility == 800.0f,
              "the weather at two places");
        ackee::StormCell cell;
        cell.radius = 900.0f;
        check(probe.spawn_storm(ackee::Vec3{-300.0f, 0.0f, 20.0f}, cell) == std::uint64_t{42} &&
                  g_weather_map.storm_radius == 900.0f,
              "a storm spawned");
        const auto storms = probe.storms();
        check(storms.size() == 1 && storms[0].id == 42 && storms[0].position.x == -300.0f && storms[0].strength == 0.5f,
              "the storms read back");
        check(probe.set_forecast("weather/week.forecast.ron") && g_weather_map.forecast == "weather/week.forecast.ron",
              "a forecast set");
        const auto season = probe.season();
        check(season && season->season == ackee::Season::Autumn && season->progress == 0.25f, "the season");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);

        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_WEATHER_MAP_MINOR - 1;
        old_api.weather_at = nullptr;
        old_api.weather_storm_spawn = nullptr;
        old_api.weather_storms = nullptr;
        old_api.weather_forecast_set = nullptr;
        old_api.season_get = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_weather_map() && !probe.weather_at(ackee::Vec3{}) && !probe.spawn_storm(ackee::Vec3{}) &&
                  probe.storms().empty() && !probe.set_forecast("x") && !probe.season(),
              "an older host has none of them");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.35: water, here and on 1.34.
    {
        WaterProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        check(probe.has_water(), "the fake host is ABI 1.35 or newer");
        check(probe.water_height_at(ackee::Vec3{3.0f, 0.0f, 1.0f}) == 1.5f &&
                  probe.water_depth_at(ackee::Vec3{3.0f, 0.0f, 1.0f}) == 4.0f,
              "the surface and the depth");
        const auto flow = probe.water_flow_at(ackee::Vec3{3.0f, 0.0f, 1.0f});
        check(flow && flow->x == 2.0f && flow->z == -1.0f, "the flow");
        check(!probe.water_height_at(ackee::Vec3{-1.0f, 0.0f, 0.0f}) && !probe.water_flow_at(ackee::Vec3{-1.0f, 0.0f, 0.0f}),
              "no water off the bodies");
        check(probe.set_buoyancy(ackee::Entity{AckeeEntity{9, 1}}, 1025.0f, 0.8f, 0.4f) && g_water.density == 1025.0f &&
                  g_water.angular_drag == 0.4f,
              "buoyancy set");
        check(probe.in_water(ackee::Entity{AckeeEntity{7, 3}}) && !probe.in_water(ackee::Entity{AckeeEntity{8, 3}}), "in the water");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);

        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_WATER_MINOR - 1;
        old_api.water_height_at = nullptr;
        old_api.water_depth_at = nullptr;
        old_api.water_flow_at = nullptr;
        old_api.buoyancy_set = nullptr;
        old_api.in_water = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_water() && !probe.water_height_at(ackee::Vec3{}) && !probe.in_water(ackee::Entity{AckeeEntity{7, 3}}) &&
                  !probe.set_buoyancy(ackee::Entity{AckeeEntity{9, 1}}, 1.0f, 1.0f, 1.0f),
              "an older host has none of them");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.34: procedural terrain, here and on 1.33.
    {
        TerrainGenProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        check(probe.has_terrain_gen(), "the fake host is ABI 1.34 or newer");
        const auto biome = probe.terrain_biome_at(ackee::Vec3{4.0f, 0.0f, 2.0f});
        check(biome && biome->index == 2 &&
                  biome->name == "temperate broadleaf and mixed forest of the lower valley floor",
              "a biome and its whole name");
        check(!probe.terrain_biome_at(ackee::Vec3{-1.0f, 0.0f, 0.0f}), "no biome off the map");
        const auto points = probe.terrain_scatter_near("ferns", ackee::Vec3{10.0f, 1.0f, 0.0f}, 8.0f);
        check(points.size() == 3 && points[2].position.x == 12.0f && points[1].yaw == 0.5f &&
                  g_terrain_gen.layer == "ferns" && g_terrain_gen.radius == 8.0f,
              "scatter points, nearest first");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);

        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_TERRAIN_GEN_MINOR - 1;
        old_api.terrain_biome_at = nullptr;
        old_api.terrain_scatter_near = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_terrain_gen() && !probe.terrain_biome_at(ackee::Vec3{}) &&
                  probe.terrain_scatter_near("ferns", ackee::Vec3{}, 8.0f).empty(),
              "an older host has none of them");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.33: the sky, here and on 1.32.
    {
        SkyProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        check(probe.has_sky(), "the fake host is ABI 1.33 or newer");
        check(probe.sky_set("skies/noon.sky.ron") && g_sky.set == "skies/noon.sky.ron", "a sky set");
        check(probe.sky_blend("", 2.5f) && g_sky.blended == "<none>" && g_sky.seconds == 2.5f,
              "an empty name blends to no sky");
        probe.sky_rotation(90.0f);
        probe.sky_exposure(-2.0f);
        check(g_sky.rotation == 90.0f && g_sky.exposure == -2.0f, "turned and exposed");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);

        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_SKY_MINOR - 1;
        old_api.sky_set = nullptr;
        old_api.sky_blend = nullptr;
        old_api.sky_rotation = nullptr;
        old_api.sky_exposure = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        probe.sky_rotation(10.0f);
        check(!probe.has_sky() && !probe.sky_set("a.hdr") && !probe.sky_blend("a.hdr", 1.0f) &&
                  g_sky.rotation == 90.0f,
              "an older host has none of them");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.32: vehicles, here and on 1.31.
    {
        VehicleProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        const ackee::Entity buggy{AckeeEntity{7, 3}};
        const ackee::Entity rock{AckeeEntity{2, 1}};
        check(probe.has_vehicles(), "the fake host is ABI 1.32 or newer");
        check(probe.set_vehicle_input(buggy, ackee::VehicleInput{0.8f, 0.0f, -0.5f, true}) &&
                  g_vehicle.input.throttle == 0.8f && g_vehicle.input.steer == -0.5f && g_vehicle.input.handbrake,
              "an input reaches the vehicle");
        check(!probe.set_vehicle_input(rock, ackee::VehicleInput{}), "a rock is no vehicle");
        const auto state = probe.vehicle_state(buggy);
        check(state && state->gear == 2 && state->speed == 12.5f && state->wheels_on_ground == 3,
              "its state");
        const auto wheel = probe.vehicle_wheel(buggy, 2);
        check(wheel && wheel->position.x == 2.0f && wheel->contact && wheel->load == 1700.0f, "a wheel");
        check(!probe.vehicle_wheel(buggy, 4).has_value(), "one it lacks");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);

        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_VEHICLE_MINOR - 1;
        old_api.vehicle_set_input = nullptr;
        old_api.vehicle_state = nullptr;
        old_api.vehicle_wheel = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_vehicles() && !probe.set_vehicle_input(buggy, ackee::VehicleInput{}) &&
                  !probe.vehicle_state(buggy).has_value() && !probe.vehicle_wheel(buggy, 0).has_value(),
              "an older host has none of them");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.31: blackboards, behaviour trees, perception and queries, here and on 1.30.
    {
        AgentsProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        const ackee::Entity self{AckeeEntity{7, 3}};
        const ackee::Entity hero{AckeeEntity{2, 1}};
        check(probe.has_agents(), "the fake host is ABI 1.31 or newer");
        check(probe.set_blackboard_float(self, "alarm", 0.5f) && probe.blackboard_float(self, "alarm") == 0.5f &&
                  !probe.blackboard_float(self, "missing").has_value() && !probe.set_blackboard_float(self, "mood", 1.0f),
              "a float key, and keys it does not have");
        check(probe.set_blackboard_vector(self, "home", ackee::Vec3{1.0f, 2.0f, 3.0f}) &&
                  probe.blackboard_vector(self, "home")->z == 3.0f,
              "a vector key");
        check(!probe.blackboard_is_set(self, "target") && !probe.blackboard_entity(self, "target").has_value() &&
                  probe.set_blackboard_entity(self, "target", hero) && probe.blackboard_entity(self, "target") == hero &&
                  probe.blackboard_is_set(self, "target"),
              "an entity key");
        check(probe.blackboard_name(self, "mood") == "calm" && probe.set_blackboard_name(self, "mood", "furious") &&
                  probe.blackboard_name(self, "mood") == "furious",
              "a name key");
        check(probe.start_behaviour(self, "ai/hound.behaviour.ron") && g_agents.tree == "ai/hound.behaviour.ron",
              "a tree starts");
        check(probe.behaviour_task(self) == "taunt" && probe.finish_behaviour_task(self, "taunt", true) &&
                  !probe.behaviour_task(self).has_value() && !probe.finish_behaviour_task(self, "taunt", true),
              "an external task is finished once");
        probe.report_noise(ackee::Vec3{}, 12.0f);
        check(g_agents.loudness == 12.0f, "a noise");
        check(probe.perception_target(self) == hero && probe.perception_sense(self, hero) == ackee::Sense::Sight,
              "what it perceives");
        const auto items = probe.env_query(self, "cover.query.ron");
        check(items && items->size() == 2 && (*items)[0].score == 1.5f && (*items)[1].position.x == -1.0f &&
                  !probe.env_query(self, "missing.query.ron").has_value(),
              "a query's points, best first");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);

        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_AGENTS_MINOR - 1;
        old_api.blackboard_get_float = nullptr;
        old_api.blackboard_set_float = nullptr;
        old_api.behaviour_start = nullptr;
        old_api.perception_target = nullptr;
        old_api.env_query = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_agents() && !probe.blackboard_float(self, "alarm").has_value() &&
                  !probe.set_blackboard_float(self, "alarm", 1.0f) && !probe.start_behaviour(self, "x.behaviour.ron") &&
                  !probe.perception_target(self).has_value() && !probe.env_query(self, "cover.query.ron").has_value(),
              "an older host has none of them");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.30: platform services, lobbies, the relay and tests, here and on 1.29.
    {
        StorefrontProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        check(probe.has_storefront(), "the fake host is ABI 1.30 or newer");
        check(probe.unlock_achievement("first_blood") && probe.achievement_unlocked("first_blood") &&
                  !probe.achievement_unlocked("nope"),
              "an achievement");
        check(!probe.stat("kills").has_value() && probe.set_stat("kills", 3.0) && probe.stat("kills") == 3.0,
              "a stat");
        probe.submit_score("arena", 40);
        probe.set_presence("status", "In the arena");
        check(probe.create_lobby(4, true) == 77u && !probe.take_lobby_invite().has_value() &&
                  probe.host_over_relay(),
              "a lobby and its host");
        check(probe.check(true, "fine") && !probe.check(false, "the door is shut"), "check");
        probe.test_pass();
        const std::vector<std::string> calls{"unlock first_blood", "stat kills", "score arena 40",
                                             "presence status=In the arena", "fail the door is shut", "pass"};
        check(g_store.calls == calls, "the calls, in order");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);

        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_STOREFRONT_MINOR - 1;
        old_api.achievement_unlock = nullptr;
        old_api.achievement_unlocked = nullptr;
        old_api.stat_set = nullptr;
        old_api.stat_get = nullptr;
        old_api.lobby_create = nullptr;
        old_api.net_host_relay = nullptr;
        old_api.test_fail = nullptr;
        old_api.test_pass = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        probe.test_fail("unheard");
        probe.test_pass();
        check(!probe.has_storefront() && !probe.unlock_achievement("first_blood") &&
                  !probe.stat("kills").has_value() && !probe.create_lobby(4, true).has_value() &&
                  !probe.host_over_relay() && g_store.calls.size() == calls.size(),
              "an older host has none of them");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.29: additive scenes and scene changes, here and on 1.28.
    {
        StreamingProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        check(probe.has_streaming(), "the fake host is ABI 1.29 or newer");
        const ackee::SceneHandle east = probe.add_scene("levels/east.ron");
        check(east && east.handle == 3 && g_streaming.path == "levels/east.ron" &&
                  probe.added_scene(east) == ackee::AddedScene::Loaded,
              "a scene is added");
        check(!probe.add_scene(""), "an empty path is not");
        check(probe.remove_scene(east) && probe.added_scene(east) == ackee::AddedScene::None &&
                  !probe.remove_scene(east),
              "and removed once");
        check(!probe.scene_change_progress().has_value(), "no change in progress");
        check(probe.change_scene("levels/next.ron") && g_streaming.path == "levels/next.ron" &&
                  probe.scene_change_progress() == 0.25f,
              "a scene change, with its progress");
        check(!probe.change_scene("levels/other.ron"), "not two at once");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);

        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_STREAMING_MINOR - 1;
        old_api.scene_add = nullptr;
        old_api.scene_remove = nullptr;
        old_api.scene_added_state = nullptr;
        old_api.scene_change = nullptr;
        old_api.scene_change_progress = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_streaming() && !probe.add_scene("levels/east.ron") &&
                  !probe.remove_scene(ackee::SceneHandle{3}) &&
                  probe.added_scene(ackee::SceneHandle{3}) == ackee::AddedScene::None &&
                  !probe.change_scene("levels/next.ron") && !probe.scene_change_progress().has_value(),
              "an older host has none of them");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.27: the mix, sound containers and music, here and on 1.26.
    {
        HeardProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        check(probe.has_heard(), "the fake host is ABI 1.27 or newer");
        const auto dialogue = probe.find_bus("dialogue");
        check(dialogue.has_value() && static_cast<std::uint32_t>(*dialogue) == 4 &&
                  probe.find_bus("music") == ackee::Bus::Music && !probe.find_bus("nowhere").has_value(),
              "buses found by name, the project's own included");
        check(probe.set_bus_filter(*dialogue, 3000.0f, 200.0f, 0.5f) && g_heard.bus == 4 && g_heard.low == 3000.0f &&
                  g_heard.high == 200.0f && g_heard.seconds == 0.5f,
              "a bus's filters");
        check(probe.set_bus_volume(*dialogue, 0.4f) && g_ship.bus == 4, "a project's bus takes a volume too");
        check(probe.blend_snapshot("underwater", 1.0f, 2.0f) && g_heard.weight == 1.0f &&
                  !probe.blend_snapshot("pause", 1.0f),
              "a snapshot, and one the project has not");
        const ackee::Sound step = probe.play_container("sounds/steps.sound.ron", 0.8f);
        check(step.handle == 41 && g_heard.last == "sounds/steps.sound.ron" && g_heard.volume == 0.8f,
              "a container's voice");
        const ackee::Sound shot = probe.play_container_at("sounds/shot.sound.ron", ackee::Vec3{1.0f, 2.0f, 3.0f});
        check(shot.handle == 42 && g_heard.position.z == 3.0f && g_heard.volume == 1.0f, "and one at a point");
        check(probe.set_sound_filter(step, 900.0f, 0.0f) && g_heard.sound == 41 && g_heard.low == 900.0f,
              "a loop's filters");
        check(probe.play_music("music/combat.music.ron", ackee::Quantize::Bar, 1.5f) &&
                  g_heard.quantize == ACKEE_QUANTIZE_BAR && g_heard.seconds == 1.5f,
              "music on the bar");
        check(probe.music_stinger("music/hit.ogg") && g_heard.quantize == ACKEE_QUANTIZE_BEAT,
              "a stinger on the beat by default");
        probe.set_music_intensity(0.7f, 2.0f);
        check(g_heard.intensity == 0.7f && g_heard.seconds == 2.0f, "the intensity");
        probe.stop_music(ackee::Quantize::Now, 3.0f);
        check(g_heard.quantize == ACKEE_QUANTIZE_NOW && g_heard.seconds == 3.0f, "and a stop");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);

        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_HEARD_MINOR - 1;
        old_api.audio_bus_find = nullptr;
        old_api.audio_bus_filter_set = nullptr;
        old_api.audio_snapshot_blend = nullptr;
        old_api.sound_filter_set = nullptr;
        old_api.sound_container_play = nullptr;
        old_api.sound_container_play_at = nullptr;
        old_api.music_play = nullptr;
        old_api.music_stinger = nullptr;
        old_api.music_intensity_set = nullptr;
        old_api.music_stop = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        probe.set_music_intensity(0.1f);
        probe.stop_music();
        check(!probe.has_heard() && !probe.find_bus("music").has_value() &&
                  !probe.set_bus_filter(ackee::Bus::Sfx, 500.0f, 0.0f) && !probe.blend_snapshot("underwater", 1.0f) &&
                  !probe.play_container("a.sound.ron").is_valid() && !probe.play_music("a.music.ron") &&
                  g_heard.intensity == 0.7f,
              "an older host has none of them");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.20: the window's mode and the monitors, on this host and on one from before it.
    {
        DisplayProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        check(probe.has_display_modes(), "the fake host is ABI 1.20 or newer");
        const std::optional<ackee::WindowState> state = probe.window_mode();
        check(state && state->mode == ackee::WindowMode::BorderlessFullscreen && state->monitor == 0u &&
                  state->width == 2560 && state->height == 1440 && state->refresh_millihertz == 144000,
              "the window's mode read back");
        const std::vector<ackee::Monitor> monitors = probe.monitors();
        check(monitors.size() == 1 && monitors[0].name == "DELL U2720Q" && monitors[0].x == -2560 &&
                  monitors[0].width == 2560 && monitors[0].primary && monitors[0].has_window &&
                  monitors[0].scale_factor == 1.5f,
              "the monitors read back, names and all");
        const std::vector<ackee::DisplayMode> modes = probe.display_modes(0);
        check(modes.size() == 2 && modes[1] == ackee::DisplayMode{2560, 1440, 144000} &&
                  modes[1].refresh_hz() == 144.0f && probe.display_modes(1).empty(),
              "a monitor's display modes");
        check(probe.set_window_mode(ackee::WindowMode::BorderlessWindow, std::nullopt, 1600, 900) &&
                  g_display.asked.mode == ACKEE_WINDOW_BORDERLESS && g_display.asked.monitor == ACKEE_MONITOR_CURRENT &&
                  g_display.asked.width == 1600 && g_display.asked.height == 900 &&
                  g_display.asked.refresh_millihertz == 0,
              "a borderless window asked for");
        check(probe.set_fullscreen_mode(0u, ackee::DisplayMode{1920, 1080, 60000}) &&
                  g_display.asked.mode == ACKEE_WINDOW_FULLSCREEN && g_display.asked.monitor == 0 &&
                  g_display.asked.refresh_millihertz == 60000,
              "exclusive fullscreen at a display mode");
        check(!probe.set_window_mode(ackee::WindowMode::Windowed, std::nullopt, 1600, 0) &&
                  !probe.set_window_mode(ackee::WindowMode::Windowed, 3u) &&
                  !probe.set_fullscreen_mode(std::nullopt, ackee::DisplayMode{}),
              "a size with a side of zero, or a monitor not there, is refused");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);

        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_DISPLAY_MINOR - 1;
        old_api.window_mode_get = nullptr;
        old_api.window_mode_set = nullptr;
        old_api.monitor_count = nullptr;
        old_api.monitor_get = nullptr;
        old_api.display_mode_count = nullptr;
        old_api.display_mode_get = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_display_modes() && !probe.window_mode() && probe.monitors().empty() &&
                  probe.display_modes(0).empty() && !probe.set_window_mode(ackee::WindowMode::Windowed),
              "an older host has no window modes");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.21: consent, on this host and on one from before it.
    {
        ConsentProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        check(probe.has_consent(), "the fake host is ABI 1.21 or newer");
        check(probe.consent(ackee::Sharing::CrashReports) == ackee::Consent::Unset &&
                  probe.consent(ackee::Sharing::Telemetry) == ackee::Consent::Refused,
              "consent read back per kind");
        check(probe.set_consent(ackee::Sharing::CrashReports, true) &&
                  probe.consent(ackee::Sharing::CrashReports) == ackee::Consent::Granted &&
                  g_consent.answers[ACKEE_CONSENT_CRASH_REPORTS] == ACKEE_CONSENT_GRANTED,
              "an answer recorded");
        check(probe.crash_reports_pending() == 2, "the reports waiting");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);

        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_CONSENT_MINOR - 1;
        old_api.consent_get = nullptr;
        old_api.consent_set = nullptr;
        old_api.crash_reports_pending = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_consent() && probe.consent(ackee::Sharing::Telemetry) == ackee::Consent::Unset &&
                  !probe.set_consent(ackee::Sharing::Telemetry, true) && probe.crash_reports_pending() == 0,
              "an older host has no consent calls");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.22: positional sounds, fonts, the clip, typed text, key labels and debug lines, on
    // this host and on one from before them.
    {
        FrontOfHouseProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        check(probe.has_spatial_sound() && probe.has_fonts() && probe.has_text_input() && probe.has_debug_lines(),
              "the fake host is ABI 1.22 or newer");
        const ackee::Sound shot = probe.play_sound_at("sounds/shot.wav", {1.0f, 2.0f, 3.0f}, 0.5f,
                                                      ackee::Spatial::range(2.0f, 30.0f).looped());
        check(shot.handle == 7 && g_house.sound_path == "sounds/shot.wav" && g_house.sound_position.y == 2.0f &&
                  g_house.sound_volume == 0.5f && g_house.spatial.min_distance == 2.0f &&
                  g_house.spatial.max_distance == 30.0f && g_house.spatial.rolloff == ACKEE_ROLLOFF_INVERSE &&
                  g_house.spatial.bus == ACKEE_BUS_SFX && g_house.spatial.flags == ACKEE_SOUND_LOOP,
              "a positional sound and its settings");
        check(probe.attach_sound(shot, ackee::Entity{AckeeEntity{4, 1}}) && g_house.attached == 7,
              "a sound attached");
        const ackee::Font font = probe.ui_font("fonts/Noto.otf");
        check(font.id == 3 && g_house.font_path == "fonts/Noto.otf", "a font loaded");
        probe.ui_text_box(font, {10.0f, 20.0f}, 18.0f, 200.0f, "Hello there");
        check(g_house.text_font == 3 && g_house.text_width == 200.0f && g_house.text == "Hello there",
              "text in a font, wrapped");
        const ackee::Vec2 measured = probe.ui_measure_text(font, 18.0f, "abcdefghijklmnopqrstuvwxy", 100.0f);
        check(measured.x == 100.0f && measured.y == 54.0f, "text measured by the host");
        probe.ui_set_clip(ackee::Rect{0.0f, 0.0f, 100.0f, 50.0f});
        check(g_house.clips == 1 && !g_house.clip_cleared, "a clip set");
        probe.ui_set_clip(std::nullopt);
        check(g_house.clips == 2 && g_house.clip_cleared, "the clip cleared");
        check(probe.input_text() == std::string(70, 'x') + "\xc3\xa9", "typed text, read in two goes");
        probe.set_text_capture(true);
        check(g_house.capture, "the IME captured");
        check(probe.key_label(ackee::Key::W) == "Z" && probe.key_label(ackee::Key::A) == "?",
              "a key label from the host's layout");
        g_house.lines.clear();
        probe.debug_line({0, 0, 0}, {1, 2, 3}, ackee::Color::white(), true);
        check(g_house.lines.size() == 1 && g_house.lines[0][5] == 3.0f, "a debug line");
        g_house.lines.clear();
        probe.debug_box({0, 0, 0}, {1, 2, 3}, ackee::Quat::identity());
        check(g_house.lines.size() == 12, "a box is twelve edges");
        g_house.lines.clear();
        probe.debug_sphere({0, 0, 0}, 2.0f);
        check(g_house.lines.size() == 72, "a sphere is three circles");
        g_house.lines.clear();
        probe.debug_capsule({0, 0, 0}, {0, 2, 0}, 0.5f);
        check(g_house.lines.size() == 24 + 24 + 4 + 48, "a capsule: two circles, four sides, four arcs");
        g_house.lines.clear();
        probe.debug_arrow({0, 0, 0}, {0, 0, 5});
        check(g_house.lines.size() == 5 && g_house.lines[1][2] == 5.0f, "an arrow: a shaft and four strokes");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);

        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_SPATIAL_SOUND_MINOR - 1;
        old_api.sound_play_at = nullptr;
        old_api.sound_attach = nullptr;
        old_api.ui_font = nullptr;
        old_api.ui_text_box = nullptr;
        old_api.ui_measure_text = nullptr;
        old_api.ui_set_clip = nullptr;
        old_api.input_text = nullptr;
        old_api.input_text_capture = nullptr;
        old_api.input_key_label = nullptr;
        old_api.debug_line = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        g_house.lines.clear();
        probe.debug_sphere({0, 0, 0}, 1.0f);
        probe.ui_set_clip(std::nullopt);
        probe.set_text_capture(false);
        check(!probe.has_spatial_sound() && !probe.play_sound_at("a.wav", {}).is_valid() &&
                  !probe.attach_sound(ackee::Sound{7}, ackee::Entity{AckeeEntity{4, 1}}) &&
                  probe.ui_font("a.otf") == ackee::Font{} && probe.input_text().empty() &&
                  probe.key_label(ackee::Key::W) == "W" && probe.key_label(ackee::Key::Space).empty() &&
                  probe.ui_measure_text(ackee::Font{}, 10.0f, "ab").x == ackee::text_width("ab", 10.0f) &&
                  g_house.lines.empty() && g_house.clips == 2 && g_house.capture,
              "an older host has none of the 1.22 calls");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.23: the pause, the time scale and preloading, on this host and on one from before
    // them.
    {
        ClockProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        check(probe.has_time_control() && probe.has_preload(), "the fake host is ABI 1.23 or newer");
        check(probe.set_paused(true) && probe.paused() && g_clock.paused, "paused");
        check(probe.set_paused(false) && !probe.paused(), "unpaused");
        check(probe.set_time_scale(0.5f) && probe.time_scale() == 0.5f, "half speed");
        check(!probe.set_time_scale(-1.0f) && probe.time_scale() == 0.5f, "a negative scale is refused");
        check(probe.real_dt() == 0.25f, "the real frame time");
        g_clock.networked = true;
        check(!probe.set_paused(true) && !probe.set_time_scale(1.0f) && !probe.paused(),
              "a network session refuses both");
        g_clock.networked = false;
        g_clock.preloaded.clear();
        check(probe.preload({"ready.ron", "loading.ron", ""}) == 2 && g_clock.preloaded.size() == 2 &&
                  g_clock.preloaded[1] == "loading.ron",
              "preloads asked for, the empty path refused");
        check(probe.asset_state("ready.ron") == ackee::AssetState::Ready &&
                  probe.asset_state("loading.ron") == ackee::AssetState::Loading &&
                  probe.asset_state("broken.ron") == ackee::AssetState::Failed &&
                  probe.asset_state("other.ron") == ackee::AssetState::None,
              "the states");
        check(probe.preload_progress({"ready.ron", "loading.ron", "broken.ron"}) == 2.0f / 3.0f &&
                  probe.preload_progress({}) == 1.0f,
              "the progress of a list");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);

        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_TIME_CONTROL_MINOR - 1;
        old_api.time_set_paused = nullptr;
        old_api.time_set_scale = nullptr;
        old_api.time_real_delta = nullptr;
        old_api.time_paused = nullptr;
        old_api.time_scale = nullptr;
        old_api.asset_preload = nullptr;
        old_api.asset_state = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_time_control() && !probe.set_paused(true) && !probe.paused() &&
                  !probe.set_time_scale(0.5f) && probe.time_scale() == 1.0f && probe.real_dt() == 0.0f &&
                  probe.preload({"ready.ron"}) == 0 && probe.asset_state("ready.ron") == ackee::AssetState::None &&
                  probe.preload_progress({"ready.ron"}) == 0.0f,
              "an older host has none of the 1.23 calls");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.24: foot locking, toe roll and stride warping per foot, on this host and on one from
    // before them.
    {
        FeetProbe probe;
        ackee::detail::ComponentAccess::set_context(probe, &ctx);
        const ackee::Entity hero{AckeeEntity{7, 3}};
        const ackee::Entity nobody{AckeeEntity{8, 1}};
        using ackee::FootFeatures;
        check(probe.has_foot_features(), "the fake host is ABI 1.24 or newer");
        check(probe.set_foot_features(hero, {}, FootFeatures::lock() | FootFeatures::toe_roll(), true) &&
                  g_feet["left_leg"].features == (ACKEE_FOOT_LOCK | ACKEE_FOOT_TOE_ROLL) &&
                  g_feet["right_leg"].features == ACKEE_FOOT_LOCK,
              "every foot, toe roll where there are toes");
        check(probe.set_foot_features(hero, "right_leg", FootFeatures::stride_warp(), true) &&
                  !probe.set_foot_features(hero, "right_leg", FootFeatures::toe_roll(), true) &&
                  !probe.set_foot_features(hero, "tail", FootFeatures::lock(), true) &&
                  !probe.set_foot_features(hero, {}, FootFeatures{8}, true) &&
                  !probe.set_foot_features(nobody, {}, FootFeatures::lock(), true),
              "a foot, and what is refused");
        const auto left = probe.foot_state(hero, "left_leg");
        check(left && left->locked && left->pinned_at.x == 1.0f && left->pinned_at.z == -2.0f &&
                  left->toe_roll == 0.25f && left->stride_ratio == 1.4f &&
                  left->features == (FootFeatures::lock() | FootFeatures::toe_roll()) &&
                  left->features.contains(FootFeatures::lock()) && !left->features.contains(FootFeatures::all()),
              "what the left foot is doing");
        check(probe.set_foot_features(hero, "left_leg", FootFeatures::lock(), false) &&
                  !probe.foot_state(hero, "left_leg")->locked &&
                  probe.foot_state(hero, "right_leg")->features ==
                      (FootFeatures::lock() | FootFeatures::stride_warp()),
              "switched off again");
        check(!probe.foot_state(hero, "tail") && !probe.foot_state(nobody, "left_leg"), "no such foot");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);

        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_FOOT_FEATURES_MINOR - 1;
        old_api.foot_features_set = nullptr;
        old_api.foot_state = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_foot_features() && !probe.set_foot_features(hero, {}, FootFeatures::all(), true) &&
                  !probe.foot_state(hero, "left_leg"),
              "an older host has none of the 1.24 calls");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.53: a navigation link's ends, and the wall clock.
    {
        LinkAndClockProbe probe;
        AckeeContext probe_ctx{&g_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &probe_ctx);
        const ackee::Entity ladder{AckeeEntity{9, 1}};
        check(probe.has_nav_link_ends() && probe.has_clock(), "a 1.53 host has both");
        g_nav.ladder_enabled = true;
        const auto link = probe.nav_link(ladder);
        check(link.has_value() && link->start.x == 4.0f && link->start.y == 0.0f && link->end.y == 8.0f &&
                  link->end.z == -0.5f,
              "a link's two ends");
        check(link->kind == ackee::NavLinkKind::Ladder && link->bidirectional && link->enabled && link->joined &&
                  link->radius == 0.8f && link->cost == 2.0f,
              "its kind and what it says of itself");
        check(link->span().y == 8.0f && link->span().z == -0.5f && link->span().x == 0.0f, "the span, end less start");
        check(probe.nav_set_link_enabled(ladder, false) && !probe.nav_link(ladder)->enabled,
              "switched off, it says so");
        g_nav.ladder_enabled = true;
        check(!probe.nav_link(ackee::Entity{AckeeEntity{8, 1}}).has_value(), "an entity with no link has no ends");

        const auto clock = probe.clock();
        check(clock.has_value() && clock->unix_seconds == 1'709'210'096 && clock->utc_offset_seconds == 19'800 &&
                  !clock->simulated,
              "the clock as the host has it");
        const ackee::DateTime utc = clock->utc();
        check(utc.year == 2024 && utc.month == 2 && utc.day == 29 && utc.hour == 12 && utc.minute == 34 &&
                  utc.second == 56 && utc.weekday == 3,
              "a leap day in UTC, a Thursday");
        const ackee::DateTime local = clock->local();
        check(local.hour == 18 && local.minute == 4 && local.day == 29, "and five and a half hours on");
        check(utc.iso_date() == "2024-02-29" && utc.iso_time() == "12:34:56" && local.iso_time() == "18:04:56",
              "ISO dates and times");
        check(clock->seconds_since(1'709'210'096 - 180) == 180, "seconds since an earlier stamp");
        g_wall_clock.simulated = true;
        check(probe.clock()->simulated, "a clock that is not the machine's says so");
        g_wall_clock.simulated = false;
        // The Rust SDK's dates, value for value (its unit tests hold the same table).
        const auto date = [](std::int64_t seconds) {
            const ackee::DateTime d = ackee::DateTime::from_unix(seconds);
            return std::array<std::int64_t, 7>{d.year, d.month, d.day, d.hour, d.minute, d.second, d.weekday};
        };
        check(date(0) == std::array<std::int64_t, 7>{1970, 1, 1, 0, 0, 0, 3} &&
                  date(946'684'800) == std::array<std::int64_t, 7>{2000, 1, 1, 0, 0, 0, 5} &&
                  date(1'767'225'599) == std::array<std::int64_t, 7>{2025, 12, 31, 23, 59, 59, 2} &&
                  date(-1) == std::array<std::int64_t, 7>{1969, 12, 31, 23, 59, 59, 2} &&
                  date(-31'622'400) == std::array<std::int64_t, 7>{1968, 12, 31, 0, 0, 0, 1},
              "seconds are dates, before 1970 as after");
        static_assert(ackee::DateTime::from_unix(1'796'081'400 + 9 * 3'600).day == 1, "past midnight, at compile time");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);

        // A host from before 1.53 has neither call; the SDK must not reach for them.
        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_CLOCK_MINOR - 1;
        old_api.nav_link = nullptr;
        old_api.clock_now = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_nav_link_ends() && !probe.has_clock() && !probe.nav_link(ladder).has_value() &&
                  !probe.clock().has_value(),
              "an older host has no link ends and no clock");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.54: touch and the phone as a platform.
    {
        HandheldProbe probe;
        AckeeContext probe_ctx{&g_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &probe_ctx);
        check(probe.has_mobile(), "a 1.54 host has the phone calls");
        const auto fingers = probe.touches();
        check(fingers.size() == 1 && fingers[0].id == 7 && fingers[0].position == ackee::Vec2{100.0f, 200.0f} &&
                  fingers[0].start == ackee::Vec2{90.0f, 210.0f} && !fingers[0].pressure.has_value(),
              "a finger, its pressure unmeasured");
        const auto made = probe.gestures();
        check(made.size() == 2 && made[0].kind == ackee::GestureKind::Tap && made[0].position == ackee::Vec2{300.0f, 100.0f} &&
                  !made[0].is_swipe(),
              "a tap, read until the host says there are no more");
        check(made[1].is_swipe() && made[1].direction == ackee::Vec2{-1.0f, 0.0f} && made[1].value == 80.0f,
              "and a swipe left, its length");
        check(probe.safe_area() == ackee::Insets{0.0f, 47.0f, 0.0f, 34.0f}, "the safe area");
        check(probe.orientation() == ackee::Orientation::LandscapeRight, "held landscape right");
        check(probe.set_orientation(ackee::OrientationLock::Portrait) && g_phone.lock == ACKEE_ORIENTATION_LOCK_PORTRAIT,
              "locked to portrait");
        const auto acceleration = probe.sensor(ackee::Sensor::Accelerometer);
        check(acceleration.has_value() && acceleration->y == -1.0f && !probe.sensor(ackee::Sensor::Gyroscope).has_value(),
              "an accelerometer and no gyroscope");
        check(probe.haptic(ackee::Haptic::Success) && g_phone.haptic == ACKEE_HAPTIC_SUCCESS && g_phone.intensity == 1.0f,
              "a haptic, at full strength by default");
        check(probe.permission(ackee::Permission::Camera) == ackee::PermissionState::NotAsked &&
                  probe.request_permission(ackee::Permission::Camera) == ackee::PermissionState::Asking &&
                  probe.permission(ackee::Permission::Microphone) == ackee::PermissionState::Granted &&
                  probe.permission(static_cast<ackee::Permission>(42)) == ackee::PermissionState::Unavailable,
              "permissions as the host has them");
        check(probe.lifecycle() == ackee::Lifecycle::Inactive, "not in front");
        check(probe.request_products({"coins", "pass"}) && g_purchases.asked == "coins\npass\n", "products, a line each");
        check(probe.buy_product("coins") && g_purchases.asked == "coins" && !probe.buy_product(""), "a purchase asked for");
        const auto bought = probe.next_purchase_event();
        check(bought.has_value() && bought->kind == ackee::PurchaseEventKind::Purchased &&
                  bought->product_kind == ackee::ProductKind::Consumable && bought->product == std::string(100, 'p') &&
                  bought->transaction == "t-1" && bought->title.empty(),
              "and made, its texts whole");
        check(!probe.next_purchase_event().has_value(), "said once");
        check(probe.finish_purchase("t-1") && g_purchases.asked == "t-1", "finished");
        check(probe.restore_purchases() && g_purchases.asked == "restore", "what is owned asked for");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);

        // A host from before 1.54 has none of them, and the SDK answers as a desktop does.
        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_MOBILE_MINOR - 1;
        old_api.touch_count = nullptr;
        old_api.touch = nullptr;
        old_api.gesture_next = nullptr;
        old_api.safe_area = nullptr;
        old_api.orientation = nullptr;
        old_api.set_orientation = nullptr;
        old_api.sensor_read = nullptr;
        old_api.haptic_play = nullptr;
        old_api.permission_request = nullptr;
        old_api.permission_state = nullptr;
        old_api.app_lifecycle_state = nullptr;
        old_api.purchase_products = nullptr;
        old_api.purchase_buy = nullptr;
        old_api.purchase_restore = nullptr;
        old_api.purchase_finish = nullptr;
        old_api.purchase_next = nullptr;
        old_api.purchase_text = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_mobile() && probe.touches().empty() && probe.gestures().empty() &&
                  probe.safe_area() == ackee::Insets{} && probe.orientation() == ackee::Orientation::LandscapeLeft &&
                  !probe.set_orientation(ackee::OrientationLock::Free) &&
                  !probe.sensor(ackee::Sensor::Accelerometer).has_value() && !probe.haptic(ackee::Haptic::Light) &&
                  probe.request_permission(ackee::Permission::Camera) == ackee::PermissionState::Granted &&
                  probe.lifecycle() == ackee::Lifecycle::Active && !probe.request_products({"coins"}) &&
                  !probe.buy_product("coins") && !probe.restore_purchases() && !probe.finish_purchase("t-1") &&
                  !probe.next_purchase_event().has_value(),
              "an older host answers as a desktop");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.55: a scope's lens.
    {
        ScopeProbe probe;
        AckeeContext probe_ctx{&g_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &probe_ctx);
        check(probe.has_scope_view(), "a 1.55 host has the lens");
        const ackee::ScopeView six{75.0f / 6.0f, ackee::Vec2{0.5f, 0.4f}, 0.3f, 0.05f};
        check(probe.set_scope_view(six) && g_scope.shown && g_scope.view.fov_degrees == 75.0f / 6.0f &&
                  g_scope.view.center.x == 0.5f && g_scope.view.center.y == 0.4f && g_scope.view.radius == 0.3f &&
                  g_scope.view.feather == 0.05f,
              "a lens, every field where the host reads it");
        check(!probe.set_scope_view(ackee::ScopeView{0.0f, ackee::Vec2{0.5f, 0.5f}, 0.3f, 0.0f}) && g_scope.shown &&
                  g_scope.view.fov_degrees == 75.0f / 6.0f,
              "a view that is not one, refused, the lens kept");
        check(probe.set_scope_view(std::nullopt) && !g_scope.shown, "and taken away");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);

        // A host from before 1.55 has no lens, and the call never reaches it.
        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_SCOPE_VIEW_MINOR - 1;
        old_api.scope_view_set = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_scope_view() && !probe.set_scope_view(six) && !probe.set_scope_view(std::nullopt) &&
                  !g_scope.shown,
              "an older host has no lens");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.56: a game's own web server.
    {
        WebProbe probe;
        AckeeContext probe_ctx{&g_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &probe_ctx);
        check(probe.has_web(), "a 1.56 host has web requests");
        const ackee::RequestId ticket = probe.steam_web_ticket_request("tzs-stash");
        check(ticket.value == 1 && g_web.identity == "tzs-stash", "a ticket asked for under its identity");
        const ackee::WebTicket got = probe.steam_web_ticket_poll(ticket);
        check(got.state == ackee::WebState::Done && got.text == "14ab00" && g_web.released[1],
              "the ticket's hex, and the request handed back");
        const ackee::WebTicket again = probe.steam_web_ticket_poll(ticket);
        check(again.state == ackee::WebState::Failed && again.text.find("no request 1") != std::string::npos,
              "a ticket taken is unknown");
        const ackee::WebTicket failed = probe.steam_web_ticket_poll(probe.steam_web_ticket_request("other"));
        check(failed.state == ackee::WebState::Failed && failed.text == "steam unavailable: no Steam",
              "a failed ticket says why");

        const ackee::RequestId login = probe.http_request(
            "POST", "https://stash.example/v1/login", {{"Content-Type", "application/json"}}, R"({"t":1})");
        check(login.value == 2 && g_web.method == "POST" && g_web.url == "https://stash.example/v1/login" &&
                  g_web.headers == "Content-Type: application/json\n" && g_web.body == R"({"t":1})",
              "a request's method, url, header lines and body");
        check(probe.http_poll(login).state == ackee::WebState::Pending, "pending at first");
        const ackee::HttpPoll answer = probe.http_poll(login);
        check(answer.state == ackee::WebState::Done && answer.response.status == 201 &&
                  answer.response.text() == R"({"t":1})" && answer.response.headers.size() == 2 &&
                  answer.response.header("x-stash") == std::optional<std::string_view>("yes") &&
                  answer.response.header("content-type") == std::optional<std::string_view>("application/json") &&
                  g_web.released[2],
              "the answer's status, headers and body, and the request handed back");
        check(probe.net_client_steam_id(2) == std::optional<std::uint64_t>(76'561'198'000'000'042ull) &&
                  !probe.net_client_steam_id(5).has_value(),
              "a client's Steam id, none for another");
        check(!probe.web_release(ackee::RequestId{}), "request 0 is nothing to release");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);

        // A host from before 1.56 has none of it, and no call reaches it.
        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_WEB_MINOR - 1;
        old_api.steam_web_ticket_request = nullptr;
        old_api.http_request = nullptr;
        old_api.web_poll = nullptr;
        old_api.web_release = nullptr;
        old_api.net_client_steam_id = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        const ackee::RequestId none = probe.steam_web_ticket_request("tzs-stash");
        check(!probe.has_web() && none.value == 0 &&
                  probe.steam_web_ticket_poll(none).state == ackee::WebState::Failed &&
                  probe.http_request("GET", "https://x/").value == 0 && !probe.net_client_steam_id(2).has_value() &&
                  !probe.web_release(ackee::RequestId{1}),
              "an older host has no web requests");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.57: a thermal imager's picture.
    {
        ThermalProbe probe;
        AckeeContext probe_ctx{&g_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &probe_ctx);
        check(probe.has_thermal_view(), "a 1.57 host has an imager");
        check(probe.set_thermal_view(ackee::ThermalView{false, 2.0f, 0.5f, 0.25f}) && g_thermal.shown &&
                  g_thermal.view.white_hot == 0 && g_thermal.view.gain == 2.0f && g_thermal.view.noise == 0.5f &&
                  g_thermal.view.resolution == 0.25f,
              "a view, every field where the host reads it");
        check(!probe.set_thermal_view(ackee::ThermalView{true, 0.0f, 0.0f, 1.0f}) && g_thermal.shown &&
                  g_thermal.view.gain == 2.0f,
              "one that is not, refused, the last kept");
        check(probe.set_thermal_view(std::nullopt) && !g_thermal.shown, "and taken away");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);

        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_THERMAL_VIEW_MINOR - 1;
        old_api.thermal_view_set = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_thermal_view() && !probe.set_thermal_view(ackee::ThermalView{}) &&
                  !probe.set_thermal_view(std::nullopt),
              "an older host has none");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.58: triangles in the UI.
    {
        TrianglesProbe probe;
        AckeeContext probe_ctx{&g_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &probe_ctx);
        const ackee::Color red{1.0f, 0.0f, 0.0f, 1.0f};
        const ackee::Color green{0.0f, 1.0f, 0.0f, 1.0f};
        const ackee::Color blue{0.0f, 0.0f, 1.0f, 0.5f};
        check(probe.has_ui_triangles(), "a 1.58 host fills triangles");
        probe.ui_triangles({{10.0f, 20.0f}, {30.0f, 20.0f}, {10.0f, 40.0f}, {50.0f, 50.0f}},
                           {red, green, blue, red, green});
        check(g_triangles.calls == 1 && g_triangles.points.size() == 3 && g_triangles.colors.size() == 3 &&
                  g_triangles.points[1].x == 30.0f && g_triangles.points[2].y == 40.0f &&
                  g_triangles.colors[0].r == 1.0f && g_triangles.colors[1].g == 1.0f &&
                  g_triangles.colors[2].a == 0.5f,
              "whole triangles of the shorter list, each point with its colour");
        probe.ui_triangles({{10.0f, 20.0f}, {30.0f, 20.0f}}, {red, green});
        check(g_triangles.calls == 1, "less than a triangle is not sent");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);

        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_UI_TRIANGLES_MINOR - 1;
        old_api.ui_triangles = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        probe.ui_triangles({{0.0f, 0.0f}, {1.0f, 0.0f}, {0.0f, 1.0f}}, {red, red, red});
        check(!probe.has_ui_triangles() && g_triangles.calls == 1, "an older host draws none");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
        g_triangles = FakeTriangles{};
    }

    // ABI 1.57: joining, hosting and leaving.
    {
        JoinProbe probe;
        AckeeContext probe_ctx{&g_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &probe_ctx);
        check(probe.has_net_join() && probe.net_state() == ackee::NetState::Offline && !probe.net_disconnect(),
              "a 1.57 host is on its own");
        check(!probe.net_connect(""), "no address");
        check(probe.net_connect("10.0.0.2:9000") && g_join.address == "10.0.0.2:9000" && !g_join.token &&
                  probe.net_state() == ackee::NetState::Connecting,
              "it joins, with no token");
        check(probe.net_connect("play.example.org", "ackt1_x") && g_join.token == "ackt1_x", "and with one");
        check(probe.net_disconnect() && probe.net_state() == ackee::NetState::Offline, "and leaves");
        check(!probe.net_issue_token(7, 60), "nothing to sign a token for");
        check(probe.net_listen(9000, false) && g_join.port == 9000 && !g_join.open &&
                  probe.net_state() == ackee::NetState::Hosting,
              "it hosts");
        const auto token = probe.net_issue_token(7, 60);
        check(token && token->size() == 160 && token->starts_with("ackt1_7_60xx"), "a token, longer than a guess");
        check(probe.net_listen(0, true) && g_join.open && !probe.net_issue_token(7, 60), "an open server needs none");
        g_join = FakeJoin{};
        ackee::detail::ComponentAccess::set_context(probe, nullptr);

        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_NET_JOIN_MINOR - 1;
        old_api.net_connect = nullptr;
        old_api.net_disconnect = nullptr;
        old_api.net_listen = nullptr;
        old_api.net_state = nullptr;
        old_api.net_token_issue = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_net_join() && !probe.net_connect("10.0.0.2") && !probe.net_disconnect() &&
                  !probe.net_listen(0, true) && probe.net_state() == ackee::NetState::Offline &&
                  !probe.net_issue_token(7, 60),
              "an older host joins nobody");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // ABI 1.57: painted trees that fall.
    {
        TreeProbe probe;
        AckeeContext probe_ctx{&g_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &probe_ctx);
        check(probe.has_terrain_trees(), "a 1.57 host has trees that fall");
        const auto tree = probe.terrain_tree_at(ackee::Vec3{3.1f, 1.0f, 4.0f}, 0.2f);
        check(tree && tree->terrain == ackee::Entity{AckeeEntity{5, 1}} && tree->tile_x == 2 && tree->tile_z == 3 &&
                  tree->index == 41 && tree->layer == 1 && tree->position == ackee::Vec3{3.0f, 1.0f, 4.0f} &&
                  tree->scale == 1.5f && tree->direction == ackee::Vec3{0.0f, 0.0f, 0.0f},
              "a standing tree, every field where the host writes it");
        check(!probe.terrain_tree_at(ackee::Vec3{9.0f, 1.0f, 4.0f}, 0.2f), "and the ground beside it");
        check(probe.terrain_trees_felled().empty(), "nothing has fallen");
        check(probe.terrain_fell_trees(ackee::Vec3{3.0f, 1.0f, 4.0f}, 1.0f, ackee::Vec3{0.0f, 0.0f, -1.0f}, 5000.0f) ==
                      1 &&
                  g_tree.strength == 5000.0f,
              "it falls");
        const auto felled = probe.terrain_trees_felled();
        check(felled.size() == 1 && felled[0].index == 41 && felled[0].direction == ackee::Vec3{0.0f, 0.0f, -1.0f},
              "and is told of, the way it went");
        check(!probe.terrain_tree_at(ackee::Vec3{3.0f, 1.0f, 4.0f}, 0.2f), "there is no tree there now");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);

        // A host from before 1.57 has none, and the calls never reach it.
        AckeeApi old_api = g_api;
        old_api.abi_minor = ACKEE_TERRAIN_TREES_MINOR - 1;
        old_api.terrain_tree_at = nullptr;
        old_api.terrain_fell_trees = nullptr;
        old_api.terrain_tree_felled = nullptr;
        AckeeContext old_ctx{&old_api, &g_engine, AckeeEntity{7, 3}};
        ackee::detail::ComponentAccess::set_context(probe, &old_ctx);
        check(!probe.has_terrain_trees() && !probe.terrain_tree_at(ackee::Vec3{3.0f, 1.0f, 4.0f}, 1.0f) &&
                  probe.terrain_fell_trees(ackee::Vec3{3.0f, 1.0f, 4.0f}, 1.0f, ackee::Vec3{}, 1.0f) == 0 &&
                  probe.terrain_trees_felled().empty(),
              "an older host's trees stand");
        ackee::detail::ComponentAccess::set_context(probe, nullptr);
    }

    // Easing (Phase 31f): the curves are the Rust SDK's, bit for bit.
    {
        check(ackee::ease::fingerprint() == ackee::ease::fingerprint_value, "the easing fingerprint is pinned");
        check(ackee::ease::quad_in(0.5f) == 0.25f && ackee::ease::cubic_out(0.5f) == 0.875f &&
                  ackee::ease::apply(ackee::Ease::BounceOut, 1.0f) == 1.0f && ackee::ease::smoothstep(-2.0f) == 0.0f,
              "easing curves");
        check(ackee::ease::back_in(0.2f) < 0.0f && ackee::ease::lerp(10.0f, 20.0f, 0.5f) == 15.0f,
              "back overshoots, lerp");
    }

    // Gameplay maths (Phase 37c): the Rust SDK's and the graph VM's, bit for bit.
    {
        check(ackee::mathf::fingerprint() == ackee::mathf::fingerprint_value, "the maths fingerprint is pinned");
        check(ackee::mathf::wrap(370.0f, 0.0f, 360.0f) == 10.0f &&
                  ackee::mathf::map_range_clamped(20.0f, 0.0f, 10.0f, 100.0f, 200.0f) == 200.0f,
              "wrap, map range");
        ackee::mathf::Stream a{9};
        ackee::mathf::Stream b{9};
        bool same = true;
        for (int i = 0; i < 100; ++i) {
            same = same && a.int_in_range(3, -3) == b.int_in_range(-3, 3);
        }
        check(same, "a stream follows its seed");
    }

    // Text helpers (Phase 37d): the Rust SDK's and the graph VM's, byte for byte.
    {
        check(ackee::strings::fingerprint() == ackee::strings::fingerprint_value, "the strings fingerprint is pinned");
        check(ackee::strings::substring("a\xc3\xa9z", 1, 1) == "\xc3\xa9" && ackee::strings::find("a\xc3\xa9z", "z") == 2,
              "positions count characters");
        check(ackee::strings::format("{0} scored {1}", {"Ada", "12"}) == "Ada scored 12" &&
                  ackee::strings::parse_int("+7") == 7 && !ackee::strings::parse_float("inf").has_value(),
              "format and parse");
        // As Rust's `str::parse::<f32>`, whichever library parses: correctly rounded, an
        // infinity past the largest float, a subnormal or zero below the smallest.
        const auto parsed = [](std::string_view text) { return ackee::strings::parse_float(text).value_or(-1.0f); };
        check(parsed("0.1") == 0.1f && parsed("-2.5e3") == -2500.0f && parsed("3.4028235e38") == 3.4028235e38f,
              "floats parse correctly rounded");
        check(parsed("1e39") == std::numeric_limits<float>::infinity() &&
                  parsed("-1e39") == -std::numeric_limits<float>::infinity(),
              "a float too large is an infinity");
        check(parsed("1e-40") > 0.0f && parsed("1e-40") < std::numeric_limits<float>::min() && parsed("1e-60") == 0.0f,
              "a float too small is a subnormal or zero");
        check(!ackee::strings::parse_float("1.5x").has_value() && !ackee::strings::parse_float("nan").has_value(),
              "only decimal numbers parse");
    }

    ackee::log_info("{} + {} = {}", 1, 2, 3);
    check(g_engine.logs.back() == "2:1 + 2 = 3", "std::format logging");

    if (g_failures == 0) {
        std::printf("sdk_behavior: all checks passed (C++ %ld)\n", static_cast<long>(ACKEE_CPLUSPLUS));
    }
    return g_failures == 0 ? 0 : 1;
}
