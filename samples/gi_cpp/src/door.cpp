// The door in the back wall: E (or space) swings it open and shut, and the light that comes in
// through it -- and the colour that bounces off the walls once it does -- follows by itself.
// Same behaviour as Door in samples/gi_rust/src/lib.rs.
#include <ackee/ackee.hpp>

#include <cmath>
#include <numbers>

namespace {
// How far open the door swings, in degrees. Negative: it opens outward, away from the room,
// so the panel doesn't stand in front of what the light is doing.
constexpr float kDoorOpen = -105.0f;
}  // namespace

class Door : public ackee::Component {
    ACKEE_COMPONENT(Door)
public:
    ACKEE_PROPERTY(float, width) = 2.4f;
    ACKEE_PROPERTY(float, height) = 3.6f;
    ACKEE_PROPERTY(float, speed) = 110.0f;
    ACKEE_PROPERTY(float, angle) = 0.0f;
    ACKEE_PROPERTY(bool, opening) = false;

    void on_tick(float dt) override {
        if (action_pressed("Door")) {
            opening = !opening.get();
            set_status(opening.get()
                           ? "The door opens: daylight, and the walls start to bleed"
                           : "The door shuts: the lamp is all that is left");
        }
        const float target = opening.get() ? kDoorOpen : 0.0f;
        const float step = speed.get() * dt;
        float turned = angle.get();
        if (std::fabs(turned - target) <= step) {
            turned = target;
        } else if (turned < target) {
            turned += step;
        } else {
            turned -= step;
        }
        angle = turned;
        ackee::Transform hinge = get_transform();
        hinge.rotation = ackee::Quat::from_rotation_y(turned * (std::numbers::pi_v<float> / 180.0f));
        set_transform(hinge);
        set_global("door", static_cast<double>(turned / kDoorOpen));
    }
};
ACKEE_REGISTER(Door);
