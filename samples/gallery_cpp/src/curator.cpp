// Walks the camera down the hall, turns at the end, and comes back up the other side.
//
// Four straight legs at a constant speed, so where the camera is depends on the elapsed time and
// nothing else: a replay puts it in the same place every run and both languages agree on where
// that is. A walk rather than a fly, because the interesting distances here are the ones a
// person stands at — a metre from one statue and thirty from the next. Same behaviour as Curator
// in samples/gallery_rust/src/lib.rs.
#include <ackee/ackee.hpp>

#include <cmath>

class Curator : public ackee::Component {
    ACKEE_COMPONENT(Curator)
public:
    // Metres a second.
    ACKEE_PROPERTY(float, speed) = 5.0f;
    // Half the hall's length and half its width.
    ACKEE_PROPERTY(float, length) = 34.0f;
    ACKEE_PROPERTY(float, width) = 3.2f;
    // Eye height.
    ACKEE_PROPERTY(float, height) = 1.7f;
    ACKEE_PROPERTY(float, elapsed) = 0.0f;

    void on_tick(float dt) override {
        const float now = elapsed.get() + dt;
        elapsed = now;
        const float along = length.get() * 2.0f;
        const float across = width.get() * 2.0f;
        const float lap = std::fmax((along + across) * 2.0f, 1e-3f);
        float at = now * speed.get();
        at -= std::floor(at / lap) * lap;

        ackee::Vec3 position{};
        ackee::Vec3 forward{};
        // Up one side, across, back down the other, across again.
        if (at < along) {
            position = ackee::Vec3{-width.get(), height.get(), -length.get() + at};
            forward = ackee::Vec3{0.0f, 0.0f, 1.0f};
        } else if (at < along + across) {
            const float step = at - along;
            position = ackee::Vec3{-width.get() + step, height.get(), length.get()};
            forward = ackee::Vec3{1.0f, 0.0f, 0.0f};
        } else if (at < along * 2.0f + across) {
            const float step = at - along - across;
            position = ackee::Vec3{width.get(), height.get(), length.get() - step};
            forward = ackee::Vec3{0.0f, 0.0f, -1.0f};
        } else {
            const float step = at - along * 2.0f - across;
            position = ackee::Vec3{width.get() - step, height.get(), -length.get()};
            forward = ackee::Vec3{-1.0f, 0.0f, 0.0f};
        }
        // Looking a little across the hall rather than straight ahead, so a statue is always
        // passing close by on one side and the far row is in the distance on the other.
        const ackee::Vec3 target{
            position.x + forward.x * 6.0f - position.x * 0.5f,
            position.y + forward.y * 6.0f - 0.3f,
            position.z + forward.z * 6.0f,
        };
        ackee::Transform camera = get_transform();
        camera.translation = position;
        set_transform(camera.looking_at(target, ackee::Vec3::up()));
        set_global("camera_z", static_cast<double>(position.z));
    }
};
ACKEE_REGISTER(Curator);
