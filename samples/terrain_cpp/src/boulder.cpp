// A boulder that rolls down the hill and climbs back to where it started once it has come to
// rest or reached the sea. Same behaviour as Boulder in samples/terrain_rust/src/lib.rs.
#include "island.hpp"

class Boulder : public ackee::Component {
    ACKEE_COMPONENT(Boulder)
public:
    ACKEE_PROPERTY(ackee::Vec3, start);
    ACKEE_PROPERTY(float, resting) = 0.0f;
    ACKEE_PROPERTY(bool, initialized) = false;

    void on_tick(float dt) override {
        if (!initialized) {
            start = get_transform().translation;
            initialized = true;
        }
        const auto speed = velocity(entity());
        const float moving = speed ? speed->length() : 0.0f;
        resting = moving < 0.5f ? resting + dt : 0.0f;

        const ackee::Vec3 position = get_transform().translation;
        if (resting >= island::boulder_rest || position.y < island::sea_level + 0.5f) {
            ackee::Transform back;
            back.translation = start.get();
            set_transform(back);
            set_velocity(entity(), ackee::Vec3{0.0f, 0.0f, 0.0f});
            resting = 0.0f;
            set_global("rolls", global("rolls") + 1.0);
        }
    }
};
ACKEE_REGISTER(Boulder);
