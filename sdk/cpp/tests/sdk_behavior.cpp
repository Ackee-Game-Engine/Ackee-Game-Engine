// Exercises the C++ SDK against a fake engine implemented in this file: module
// description, reflection offsets, construction, callbacks, transform write-back,
// exception containment and logging. Runs in every C++ standard the CI matrix builds.
#include <ackee/ackee.hpp>

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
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
    }
    bool media_ok = false;
};
ACKEE_REGISTER(Gameplay);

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
    check(desc->component_count == 4, "Mover, Gameplay, Empty and Rigged registered; OutsideAccess skipped");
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
    check(g_media.text == "Score" && g_media.align == ACKEE_ALIGN_RIGHT, "ui text and alignment");
    check(g_media.rect.height == 40.0f && g_media.color.g == 0.5f, "ui rect and color");
    check(g_media.burst == 12 && g_media.animation == "Walk", "particles and animation");
    check(g_media.profile_depth == 0, "profile scope closed");
    gameplay->destruct(gameplay_memory.get());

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
        auto rigged_memory = allocate(*rigged);
        check(rigged->construct(rigged_memory.get()) == ACKEE_OK, "construct rigged");
        check(ext.on_fixed_tick(rigged_memory.get(), &ctx, 0.02f) == ACKEE_OK, "fixed tick");
        auto* r = static_cast<Rigged*>(rigged_memory.get());
        check(r->fixed_ticks == 1 && r->hierarchy_ok, "all ABI 1.3 wrappers returned the expected values");
        rigged->destruct(rigged_memory.get());
    }

    ackee::log_info("{} + {} = {}", 1, 2, 3);
    check(g_engine.logs.back() == "2:1 + 2 = 3", "std::format logging");

    if (g_failures == 0) {
        std::printf("sdk_behavior: all checks passed (C++ %ld)\n", static_cast<long>(ACKEE_CPLUSPLUS));
    }
    return g_failures == 0 ? 0 : 1;
}
