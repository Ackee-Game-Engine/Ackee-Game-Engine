// C++ probe module used by ackee_script_host tests.
#include <ackee/ackee.hpp>

#include <cstdint>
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
