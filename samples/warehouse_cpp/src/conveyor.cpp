// A crate riding a belt along the aisle, back to the start when it reaches the end. Same
// behaviour as Conveyor in samples/warehouse_rust/src/lib.rs.
#include <ackee/ackee.hpp>

class Conveyor : public ackee::Component {
    ACKEE_COMPONENT(Conveyor)
public:
    ACKEE_PROPERTY(float, speed) = 4.5f;
    ACKEE_PROPERTY(float, from) = -100.0f;
    ACKEE_PROPERTY(float, to) = 100.0f;
    ACKEE_PROPERTY(float, at) = 0.0f;

    void on_tick(float dt) override {
        at = at.get() + speed.get() * dt;
        if (at.get() > to.get()) {
            at = from.get() + (at.get() - to.get());
        }
        ackee::Transform transform = get_transform();
        transform.translation.z = at.get();
        set_transform(transform);
    }
};
ACKEE_REGISTER(Conveyor);
