// Turns the pedestal fan; the wind it stands for is the scene's. Same behaviour as FanSpin in
// samples/portrait_rust/src/lib.rs.
#include "portrait.hpp"

class FanSpin : public ackee::Component {
    ACKEE_COMPONENT(FanSpin)
public:
    ACKEE_PROPERTY(float, turns_per_second) = 1.35f;

    void on_tick(float /*dt*/) override {
        const float turns = static_cast<float>(elapsed()) * turns_per_second.get();
        ackee::Transform fan = get_transform();
        // The blades face her, so they turn about Z.
        fan.rotation = ackee::Quat::from_rotation_z(turns * portrait::tau);
        set_transform(fan);
        float whole = 0.0f;
        set_global("fan", static_cast<double>(std::modf(turns, &whole)));
    }
};
ACKEE_REGISTER(FanSpin);
