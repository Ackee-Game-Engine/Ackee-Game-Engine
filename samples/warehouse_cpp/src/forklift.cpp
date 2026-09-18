// Drives the forklift up and down an aisle, turning at each end. Same behaviour as Forklift in
// samples/warehouse_rust/src/lib.rs: the quaternion is written out rather than built with a
// helper, so both languages agree bit for bit on what "turned around" means.
#include <ackee/ackee.hpp>

#include <cmath>
#include <numbers>

class Forklift : public ackee::Component {
    ACKEE_COMPONENT(Forklift)
public:
    ACKEE_PROPERTY(float, speed) = 7.0f;
    ACKEE_PROPERTY(float, from) = -95.0f;
    ACKEE_PROPERTY(float, to) = 95.0f;
    // 1 toward `to`, -1 toward `from`.
    ACKEE_PROPERTY(float, heading) = -1.0f;
    ACKEE_PROPERTY(float, at) = 90.0f;

    void on_tick(float dt) override {
        at = at.get() + speed.get() * heading.get() * dt;
        if (at.get() <= from.get()) {
            at = from.get();
            heading = 1.0f;
        } else if (at.get() >= to.get()) {
            at = to.get();
            heading = -1.0f;
        }
        ackee::Transform transform = get_transform();
        transform.translation.z = at.get();
        const float angle = heading.get() > 0.0f ? 0.0f : std::numbers::pi_v<float>;
        transform.rotation = ackee::Quat{0.0f, std::sin(angle * 0.5f), 0.0f, std::cos(angle * 0.5f)};
        set_transform(transform);
        set_global("forklift", static_cast<double>(at.get()));
    }
};
ACKEE_REGISTER(Forklift);
