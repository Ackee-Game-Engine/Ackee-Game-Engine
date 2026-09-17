// Flies the camera down the middle aisle, then across the ends of the others, then back.
//
// The two halves are what the sample is measuring. Down an aisle almost nothing is visible and
// almost everything is behind something, which is the depth pyramid's case. Across the ends
// every aisle opens up one after another, which is the case a single-phase occlusion test gets
// wrong — what was hidden a frame ago is in full view now. The path is a function of the
// elapsed time and nothing else, so a replay puts the camera in the same place every run. Same
// behaviour as FlyThrough in samples/warehouse_rust/src/lib.rs.
#include <ackee/ackee.hpp>

#include <cmath>

class FlyThrough : public ackee::Component {
    ACKEE_COMPONENT(FlyThrough)
public:
    // Seconds spent flying down the aisle, and seconds crossing the ends.
    ACKEE_PROPERTY(float, aisle_seconds) = 9.0f;
    ACKEE_PROPERTY(float, cross_seconds) = 6.0f;
    ACKEE_PROPERTY(float, speed) = 13.0f;
    ACKEE_PROPERTY(float, height) = 1.8f;

    void on_tick(float) override {
        const float aisle = std::fmax(aisle_seconds.get(), 0.5f);
        const float cross = std::fmax(cross_seconds.get(), 0.5f);
        const float cycle = 2.0f * (aisle + cross);
        const float elapsed_time = static_cast<float>(elapsed());
        float t = elapsed_time - std::floor(elapsed_time / cycle) * cycle;
        const float half = aisle + cross;
        // The second half is the first run backwards, so the loop closes without a jump.
        bool back = false;
        if (t >= half) {
            t -= half;
            back = true;
        }
        ackee::Vec3 position{};
        ackee::Vec3 target{};
        if (t < aisle) {
            // Down the aisle: Z falls, looking the way it is going.
            const float z = 100.0f - speed.get() * t;
            position = ackee::Vec3{0.0f, height.get(), z};
            target = ackee::Vec3{0.0f, height.get(), z - 20.0f};
        } else {
            // Across the ends: X rises, looking down the aisles it passes.
            const float s = t - aisle;
            const float x = -44.0f + speed.get() * s;
            position = ackee::Vec3{x, height.get(), 100.0f - speed.get() * aisle};
            target = ackee::Vec3{x, height.get(), 20.0f};
        }
        if (back) {
            position = ackee::Vec3{-position.x, position.y, -position.z};
            target = ackee::Vec3{-target.x, target.y, -target.z};
        }
        ackee::Transform camera = get_transform();
        camera.translation = position;
        set_transform(camera.looking_at(target, ackee::Vec3::up()));
        set_global("camera_z", static_cast<double>(position.z));
    }
};
ACKEE_REGISTER(FlyThrough);
