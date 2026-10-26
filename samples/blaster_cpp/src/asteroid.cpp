// A falling rock. Its speed and drift come from where it spawned, so all randomness stays
// in the Spawner, and so does which of the sprite sheet's three rocks it is (a look only: the
// collider is the same). Same behaviour as Asteroid in samples/blaster_rust/src/lib.rs.
#include <ackee/ackee.hpp>

#include <cmath>

namespace {
// Matches Rust's f32::fract: the value minus its integer part.
float fract(float value) { return value - std::trunc(value); }
} // namespace

class Asteroid : public ackee::Component {
    ACKEE_COMPONENT(Asteroid)
public:
    ACKEE_PROPERTY(ackee::Vec3, velocity) = ackee::Vec3{};
    ACKEE_PROPERTY(bool, initialized) = false;

    void on_tick(float dt) override {
        ackee::Transform t = get_transform();
        if (!initialized) {
            const float x = std::abs(t.translation.x);
            const float fall = 2.5f + 3.0f * fract(x * 0.37f);
            const float drift = (fract(x * 1.7f) - 0.5f) * 3.0f;
            velocity = ackee::Vec3{drift, -fall, 0.0f};
            static constexpr const char* rocks[] = {"Spin", "SpinB", "SpinC"};
            play_sprite(entity(), rocks[static_cast<int>(fract(x * 2.3f) * 3.0f) % 3]);
            initialized = true;
        }
        t.translation += velocity.get() * dt;
        set_transform(t);
        if (t.translation.y < -11.0f) {
            despawn(entity());
        }
    }
};
ACKEE_REGISTER(Asteroid);
