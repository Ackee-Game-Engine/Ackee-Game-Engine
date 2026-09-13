// A minimal module built with ackee_add_module() (compile/link check in each standard).
#include <ackee/ackee.hpp>

#include <string>

namespace example {

class Rotator : public ackee::Component {
    ACKEE_COMPONENT(Rotator)
public:
    ACKEE_PROPERTY(float, radians_per_second) = 1.0f;
    ACKEE_PROPERTY(ackee::Vec3, axis) = ackee::Vec3::up();

    void on_tick(float dt) override {
        transform().rotate_y(radians_per_second * dt);
        label_ += ".";
    }

private:
    std::string label_;
};

} // namespace example

ACKEE_REGISTER(example::Rotator);
