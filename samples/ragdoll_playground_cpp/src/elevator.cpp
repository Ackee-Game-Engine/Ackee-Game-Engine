// Drives a prismatic joint's motor up and down: `travel` meters every `period` seconds.
// Same behaviour as Elevator in samples/ragdoll_playground_rust/src/lib.rs.
#include <ackee/ackee.hpp>

#include <algorithm>
#include <cstdint>

class Elevator : public ackee::Component {
    ACKEE_COMPONENT(Elevator)
public:
    ACKEE_PROPERTY(float, travel) = 4.0f;
    ACKEE_PROPERTY(float, period) = 4.0f;
    ACKEE_PROPERTY(float, target) = -1.0f;

    void on_tick(float) override {
        const auto phase = static_cast<std::int64_t>(elapsed() / static_cast<double>(std::max(period.get(), 0.01f)));
        const float next = phase % 2 == 1 ? travel.get() : 0.0f;
        if (next != target && set_joint_motor_target(entity(), ackee::JointAxis::LinearX, next, 0.0f)) {
            target = next;
        }
    }
};
ACKEE_REGISTER(Elevator);
