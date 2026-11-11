// The visitor, walking in from the portico to the hall and back out again, turning at each end. Same
// behaviour as Stroll in samples/villa_rust/src/lib.rs, step for step: the walk advances first
// and is clamped afterwards, which is what puts the two languages on the same frame.
#include <ackee/ackee.hpp>

#include <algorithm>
#include <numbers>

class Stroll : public ackee::Component {
    ACKEE_COMPONENT(Stroll)
public:
    // Where the walk starts and ends along Z, in metres.
    ACKEE_PROPERTY(float, from) = 5.5f;
    ACKEE_PROPERTY(float, to) = -5.5f;
    // Metres a second.
    ACKEE_PROPERTY(float, speed) = 1.1f;
    // Which way it is heading: 1 towards `to`, -1 towards `from`.
    ACKEE_PROPERTY(float, heading) = -1.0f;
    // Where it is along Z. Kept here rather than read back from the transform.
    ACKEE_PROPERTY(float, at) = 5.5f;
    // Radians added to the heading: a model whose forward is +Z, as a glTF character's is,
    // says pi here.
    ACKEE_PROPERTY(float, turn) = 0.0f;
    ACKEE_PROPERTY(bool, started) = false;

    void on_tick(float dt) override {
        ackee::Transform walker = get_transform();
        if (!started.get()) {
            at = walker.translation.z;
            started = true;
        }
        at = at.get() + heading.get() * speed.get() * dt;
        const float low = std::min(from.get(), to.get());
        const float high = std::max(from.get(), to.get());
        if (at.get() <= low) {
            at = low;
            heading = 1.0f;
        } else if (at.get() >= high) {
            at = high;
            heading = -1.0f;
        }
        // Heading towards -Z is no turn and the other way is half of one, plus the model's own.
        const float facing = heading.get() < 0.0f ? 0.0f : std::numbers::pi_v<float>;
        walker.translation.z = at.get();
        walker.rotation = ackee::Quat::from_rotation_y(facing + turn.get());
        set_transform(walker);
    }
};
ACKEE_REGISTER(Stroll);
