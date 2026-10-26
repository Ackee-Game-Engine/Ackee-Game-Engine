// The armillary sphere on the terrace, turning at a fixed rate about its polar axis. (It was the
// ceiling fan of the villa's first version and keeps the name.) Same behaviour as FanSpin in
// samples/villa_rust/src/lib.rs.
#include <ackee/ackee.hpp>

#include <cmath>
#include <numbers>

class FanSpin : public ackee::Component {
    ACKEE_COMPONENT(FanSpin)
public:
    ACKEE_PROPERTY(float, turns_per_second) = 0.45f;

    void on_tick(float) override {
        const float turns = static_cast<float>(elapsed()) * turns_per_second.get();
        const float angle = turns * 2.0f * std::numbers::pi_v<float>;
        ackee::Transform fan = get_transform();
        fan.rotation = ackee::Quat::from_rotation_y(angle);
        set_transform(fan);
        float whole = 0.0f;
        set_global("fan", static_cast<double>(std::modf(turns, &whole)));
    }
};
ACKEE_REGISTER(FanSpin);
