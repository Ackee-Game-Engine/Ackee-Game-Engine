// The Spinner component in C++. Compare with samples/spinner_rust/src/lib.rs.
//
// Edit the values below, run `ackee build samples/spinner_cpp`, and a running
// `ackee run` session picks up the change without restarting.
#include <ackee/ackee.hpp>

#include <cmath>
#include <numbers>

/// Spins its entity around the Y axis and bobs it up and down.
class Spinner : public ackee::Component {
    ACKEE_COMPONENT(Spinner)
public:
    ACKEE_PROPERTY(float, degrees_per_second) = 90.0f;
    ACKEE_PROPERTY(float, bob_height) = 0.25f;
    ACKEE_PROPERTY(float, bob_speed) = 2.0f;

    void on_begin_play() override {
        ackee::log_info("C++ Spinner started on entity {} ({} deg/s)", entity().index(), degrees_per_second.get());
    }

    void on_tick(float dt) override {
        const float height = bob_height * std::sin(static_cast<float>(elapsed()) * bob_speed);
        auto t = transform();
        t.rotate_y(degrees_per_second * std::numbers::pi_v<float> / 180.0f * dt);
        t->translation.y = height;
    }
};
ACKEE_REGISTER(Spinner);
