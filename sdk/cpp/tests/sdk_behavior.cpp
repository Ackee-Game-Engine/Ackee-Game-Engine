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
    }
};
ACKEE_REGISTER(Gameplay);

class Empty : public ackee::Component {
    ACKEE_COMPONENT(Empty)
};
ACKEE_REGISTER(Empty);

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
    check(desc->component_count == 3, "Mover, Empty and Gameplay registered; OutsideAccess skipped");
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
    gameplay->destruct(gameplay_memory.get());

    ackee::log_info("{} + {} = {}", 1, 2, 3);
    check(g_engine.logs.back() == "2:1 + 2 = 3", "std::format logging");

    if (g_failures == 0) {
        std::printf("sdk_behavior: all checks passed (C++ %ld)\n", static_cast<long>(ACKEE_CPLUSPLUS));
    }
    return g_failures == 0 ? 0 : 1;
}
