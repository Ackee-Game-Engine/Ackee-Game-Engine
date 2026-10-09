// Strikes the destructible it is on once, `at` seconds in, and counts what breaks; and a soft
// crate tossed once that reports its volume. Same behaviour as Wrecker and Jelly in
// samples/ragdoll_playground_rust/src/lib.rs.
#include <ackee/ackee.hpp>

#include <cmath>

class Wrecker : public ackee::Component {
    ACKEE_COMPONENT(Wrecker)
public:
    ACKEE_PROPERTY(float, at) = 2.0f;
    ACKEE_PROPERTY(ackee::Vec3, offset) = ackee::Vec3{0.4f, 0.6f, 0.5f};
    ACKEE_PROPERTY(float, radius) = 1.4f;
    ACKEE_PROPERTY(float, amount) = 500.0f;
    ACKEE_PROPERTY(float, elapsed) = 0.0f;
    ACKEE_PROPERTY(bool, struck) = false;

    void on_tick(float dt) override {
        elapsed = elapsed.get() + dt;
        const ackee::Entity me = entity();
        if (!struck.get() && elapsed.get() >= at.get()) {
            struck = true;
            const ackee::Vec3 here = get_transform().translation;
            const ackee::Vec3 o = offset.get();
            const ackee::Vec3 point{here.x + o.x, here.y + o.y, here.z + o.z};
            const std::uint32_t broke = destructible_damage(me, point, radius.get(), amount.get());
            set_global("wall_broken", static_cast<double>(broke));
        }
        if (const auto state = destructible_state(me)) {
            set_global("pieces_off", static_cast<double>(state->pieces_off));
        }
    }
};
ACKEE_REGISTER(Wrecker);

class Jelly : public ackee::Component {
    ACKEE_COMPONENT(Jelly)
public:
    ACKEE_PROPERTY(float, at) = 3.0f;
    ACKEE_PROPERTY(float, toss) = 40.0f;
    ACKEE_PROPERTY(float, elapsed) = 0.0f;
    ACKEE_PROPERTY(bool, tossed) = false;

    void on_tick(float dt) override {
        elapsed = elapsed.get() + dt;
        const ackee::Entity me = entity();
        if (!tossed.get() && elapsed.get() >= at.get()) {
            tossed = true;
            soft_body_impulse(me, get_transform().translation, 1.0f, ackee::Vec3{0.0f, toss.get(), 0.0f});
        }
        if (const auto volume = soft_body_volume(me)) {
            set_global("jelly_volume", static_cast<double>(std::round(*volume * 1000.0f)));
        }
    }
};
ACKEE_REGISTER(Jelly);
