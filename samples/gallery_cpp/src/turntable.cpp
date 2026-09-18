// Turns a statue on its pedestal, so the camera sees every side of one as it passes.
//
// A rotating statue is also what makes the cut visibly chosen rather than baked: the clusters
// facing away are dropped and the ones coming round are expanded, frame by frame, with the
// camera standing still. Same behaviour as Turntable in samples/gallery_rust/src/lib.rs.
#include <ackee/ackee.hpp>

#include <cmath>
#include <numbers>

class Turntable : public ackee::Component {
    ACKEE_COMPONENT(Turntable)
public:
    // Turns a second.
    ACKEE_PROPERTY(float, speed) = 0.0f;
    // The angle so far, in turns. A property, so it survives a hot reload and a save.
    ACKEE_PROPERTY(float, angle) = 0.0f;

    void on_tick(float dt) override {
        float turned = angle.get() + speed.get() * dt;
        // Wrapped, so the angle stays exact however long a run is: a float that has counted to
        // ten thousand has lost the small turns.
        turned -= std::floor(turned);
        angle = turned;
        ackee::Transform statue = get_transform();
        statue.rotation =
            ackee::Quat::from_rotation_y(turned * 2.0f * std::numbers::pi_v<float>);
        set_transform(statue);
    }
};
ACKEE_REGISTER(Turntable);
