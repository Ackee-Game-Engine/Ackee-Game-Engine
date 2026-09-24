// An exhibit turning on its plinth at a fixed rate, from the elapsed time. Same behaviour as
// Turntable in samples/import_gallery_rust/src/lib.rs.
#include <ackee/ackee.hpp>

#include <cmath>
#include <numbers>

class Turntable : public ackee::Component {
    ACKEE_COMPONENT(Turntable)
public:
    // Whole turns a second; negative turns the other way.
    ACKEE_PROPERTY(float, turns_per_second) = 0.05f;

    void on_tick(float) override {
        const float turns = static_cast<float>(elapsed()) * turns_per_second.get();
        const float angle = turns * 2.0f * std::numbers::pi_v<float>;
        ackee::Transform exhibit = get_transform();
        exhibit.rotation = ackee::Quat::from_rotation_y(angle);
        set_transform(exhibit);
        float whole = 0.0f;
        set_global("turn", static_cast<double>(std::modf(turns, &whole)));
    }
};
ACKEE_REGISTER(Turntable);
