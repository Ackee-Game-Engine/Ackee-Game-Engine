// Sweeps the hall's spot light from one end to the other and back.
//
// Its job in the sample is the shadows: a moving light means the cascades pick a cut of their
// own every frame, at their own coarser error, and a statue's shadow has to keep up with the
// statue. Same behaviour as Spotlight in samples/gallery_rust/src/lib.rs.
#include <ackee/ackee.hpp>

#include <cmath>

class Spotlight : public ackee::Component {
    ACKEE_COMPONENT(Spotlight)
public:
    // Metres a second along the hall.
    ACKEE_PROPERTY(float, speed) = 7.0f;
    // Half the length it sweeps.
    ACKEE_PROPERTY(float, reach) = 30.0f;
    ACKEE_PROPERTY(float, elapsed) = 0.0f;

    void on_tick(float dt) override {
        const float now = elapsed.get() + dt;
        elapsed = now;
        // A triangle wave: down the hall and back, at a constant speed, with no trigonometry to
        // disagree about between two languages.
        const float length = std::fmax(reach.get() * 4.0f, 1e-3f);
        float along = now * speed.get();
        along -= std::floor(along / length) * length;
        const float z = along < length * 0.5f ? along - reach.get()
                                              : length * 0.5f - along + reach.get();
        ackee::Transform light = get_transform();
        light.translation = ackee::Vec3{0.0f, 7.0f, z};
        set_transform(light.looking_at(ackee::Vec3{0.0f, 1.2f, z}, ackee::Vec3::up()));
    }
};
ACKEE_REGISTER(Spotlight);
