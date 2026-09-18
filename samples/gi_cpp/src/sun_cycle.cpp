// Swings the sun back and forth, so the daylight through the doorway moves and the indirect
// light moves with it. Same behaviour as SunCycle in samples/gi_rust/src/lib.rs: the angle
// comes from the elapsed time rather than accumulating, so a replay puts the sun in the same
// place every run.
#include <ackee/ackee.hpp>

#include <cmath>
#include <numbers>

class SunCycle : public ackee::Component {
    ACKEE_COMPONENT(SunCycle)
public:
    ACKEE_PROPERTY(float, degrees_per_second) = 6.0f;
    ACKEE_PROPERTY(float, start_degrees) = -34.0f;
    ACKEE_PROPERTY(float, swing_degrees) = 26.0f;
    // Which way the sun faces at the middle of its swing: the doorway looks north, so the
    // daylight that comes through it travels +Z.
    ACKEE_PROPERTY(float, heading_degrees) = 188.0f;

    void on_tick(float) override {
        constexpr float kToRadians = std::numbers::pi_v<float> / 180.0f;
        const float phase = static_cast<float>(elapsed()) * degrees_per_second.get() * kToRadians;
        const float pitch = start_degrees.get() + std::sin(phase) * swing_degrees.get();
        const float yaw = heading_degrees.get() + std::cos(phase) * 18.0f;
        ackee::Transform sun = get_transform();
        sun.rotation = ackee::Quat::from_rotation_y(yaw * kToRadians)
                       * ackee::Quat::from_rotation_x(pitch * kToRadians);
        set_transform(sun);
        set_global("sun", static_cast<double>(pitch));
    }
};
ACKEE_REGISTER(SunCycle);
