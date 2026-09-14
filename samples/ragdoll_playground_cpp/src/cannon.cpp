// Fires a small fast ball along -Z every `interval` seconds and counts any that pass the
// screen at `screen_z` (none should, with continuous collision detection).
// Same behaviour as Cannon in samples/ragdoll_playground_rust/src/lib.rs.
#include <ackee/ackee.hpp>

class Cannon : public ackee::Component {
    ACKEE_COMPONENT(Cannon)
public:
    ACKEE_PROPERTY(float, speed) = 200.0f;
    ACKEE_PROPERTY(float, interval) = 0.75f;
    ACKEE_PROPERTY(float, screen_z) = -6.0f;
    ACKEE_PROPERTY(float, since_shot) = 0.0f;
    ACKEE_PROPERTY(ackee::Entity, pending);
    ACKEE_PROPERTY(ackee::Entity, watched);

    void on_tick(float dt) override {
        if (is_alive(pending)) {
            set_velocity(pending, {0.0f, 0.0f, -speed});
            watched = pending.get();
            pending = ackee::Entity{};
        }
        if (is_alive(watched)) {
            const auto transform = get_transform(watched);
            if (transform && transform->translation.z < screen_z - 0.5f) {
                set_global("tunneled", global("tunneled") + 1.0);
                watched = ackee::Entity{};
            }
        }
        since_shot += dt;
        if (since_shot >= interval) {
            since_shot -= interval;
            ackee::Transform spawn;
            spawn.translation = get_transform().translation + ackee::Vec3{0.0f, 0.0f, -0.6f};
            pending = spawn_prefab("prefabs/bullet.ron", spawn);
            set_global("bullets", global("bullets") + 1.0);
        }
    }
};
ACKEE_REGISTER(Cannon);
