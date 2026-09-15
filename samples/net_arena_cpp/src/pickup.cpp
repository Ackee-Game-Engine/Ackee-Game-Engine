// A gem that gives a point and some health, and comes back after a while.
// Same behaviour as Pickup in samples/net_arena_rust/src/lib.rs.
#include "arena.hpp"

#include <vector>

class Pickup : public ackee::Component {
    ACKEE_COMPONENT(Pickup)
public:
    ACKEE_PROPERTY(bool, available, ackee::replicated, ackee::notify("on_available")) = true;
    ACKEE_PROPERTY(float, respawn_seconds) = 8.0f;
    // Server: seconds until it comes back.
    ACKEE_PROPERTY(float, timer) = 0.0f;
    // Degrees the gem has spun.
    ACKEE_PROPERTY(float, spin) = 0.0f;
    // Times this machine saw it change.
    ACKEE_PROPERTY(std::int32_t, changes) = 0;

    // Server: takes the gem if it is there.
    bool take() {
        if (!available) {
            return false;
        }
        available = false;
        timer = respawn_seconds.get();
        set_global("pickups", global("pickups") + 1.0);
        on_available();
        return true;
    }

    // RepNotify of `available` (and called by the server itself).
    void on_available() {
        changes += 1;
        if (!available) {
            play_sound("sounds/pickup.wav", 0.7f);
        }
    }

    void on_fixed_tick(float step) override {
        if (available || !net_has_authority(entity())) {
            return;
        }
        timer = timer.get() - step;
        if (timer <= 0.0f) {
            available = true;
            on_available();
        }
    }

    void on_tick(float dt) override {
        const std::vector<ackee::Entity> children = children_of(entity());
        if (children.empty()) {
            return;
        }
        spin = std::fmod(spin.get() + 90.0f * dt, 360.0f);
        const float size = available ? 0.5f : 0.0f;
        ackee::Transform gem;
        gem.rotation = arena::yaw_rotation(spin);
        gem.scale = ackee::Vec3{size, size, size};
        set_local_transform(children.front(), gem);
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(take), ACKEE_FUNCTION(on_available))
};
ACKEE_REGISTER(Pickup);
