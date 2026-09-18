// Walks the robot from one end of the hall to the other and back, turning at each end. Its
// reflection is posed by the skinning pass, so the mirrors show it mid-stride. Same behaviour
// as Patrol in samples/showroom_rust/src/lib.rs.
#include <ackee/ackee.hpp>

#include <algorithm>
#include <numbers>

class Patrol : public ackee::Component {
    ACKEE_COMPONENT(Patrol)
public:
    // Where the walk starts and ends along Z, in meters.
    ACKEE_PROPERTY(float, from) = -9.0f;
    ACKEE_PROPERTY(float, to) = 9.0f;
    // Meters a second.
    ACKEE_PROPERTY(float, speed) = 2.2f;
    // Which way it is heading: 1 toward `to`, -1 toward `from`.
    ACKEE_PROPERTY(float, heading) = 1.0f;
    // Where it is along Z. Kept here rather than read back from the transform so the walk is
    // the same however the entity is placed.
    ACKEE_PROPERTY(float, at) = 0.0f;
    // Whether `at` has been set from the scene's placement yet.
    ACKEE_PROPERTY(bool, started) = false;

    void on_tick(float dt) override {
        ackee::Transform walk = get_transform();
        if (!started.get()) {
            at = walk.translation.z;
            started = true;
        }
        const float step = speed.get() * dt;
        const float low = std::min(from.get(), to.get());
        const float high = std::max(from.get(), to.get());
        const float moved = at.get() + heading.get() * step;
        if (moved >= high) {
            at = high;
            heading = -1.0f;
        } else if (moved <= low) {
            at = low;
            heading = 1.0f;
        } else {
            at = moved;
        }
        // Facing the way it walks: +Z is toward the camera, -Z away from it.
        const float yaw = heading.get() > 0.0f ? 0.0f : 180.0f;
        walk.translation = ackee::Vec3{walk.translation.x, 0.0f, at.get()};
        walk.rotation = ackee::Quat::from_rotation_y(yaw * (std::numbers::pi_v<float> / 180.0f));
        set_transform(walk);
        set_global("robot", static_cast<double>(at.get()));
    }
};
ACKEE_REGISTER(Patrol);
