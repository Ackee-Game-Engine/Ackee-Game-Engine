// Exercises the C++ SDK against a fake engine implemented in this file: module
// description, reflection offsets, construction, callbacks, transform write-back,
// exception containment and logging. Runs in every C++ standard the CI matrix builds.
#include <ackee/ackee.hpp>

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
    check(desc->component_count == 2, "Mover and Empty registered; OutsideAccess skipped");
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

    ackee::log_info("{} + {} = {}", 1, 2, 3);
    check(g_engine.logs.back() == "2:1 + 2 = 3", "std::format logging");

    if (g_failures == 0) {
        std::printf("sdk_behavior: all checks passed (C++ %ld)\n", static_cast<long>(ACKEE_CPLUSPLUS));
    }
    return g_failures == 0 ? 0 : 1;
}
