// Flies the camera down one aisle, across the end, back up another, and across again.
//
// The four legs are what the sample is measuring. Down an aisle almost nothing is visible and
// almost everything is behind a wall of racking, which is the depth pyramid's case. Across an
// end every aisle opens up one after another, which is the case a single-phase occlusion test
// gets wrong: what was hidden a frame ago is in full view now.
//
// The path is a loop of four straight legs walked at a constant speed, so where the camera is
// depends on the elapsed time and nothing else — a replay puts it in the same place every run.
// Same behaviour as FlyThrough in samples/warehouse_rust/src/lib.rs.
#include <ackee/ackee.hpp>

#include <cmath>

class FlyThrough : public ackee::Component {
    ACKEE_COMPONENT(FlyThrough)
public:
    // Metres a second, along every leg.
    ACKEE_PROPERTY(float, speed) = 13.0f;
    // Eye height.
    ACKEE_PROPERTY(float, height) = 1.8f;
    // How far down the building the aisle legs run, from +reach to -reach. The racking ends a
    // little inside this, so both turns happen in the cross-aisle.
    ACKEE_PROPERTY(float, reach) = 118.0f;
    // How far across the building the cross legs run. A multiple of the aisle pitch, so the
    // second aisle leg is down an aisle rather than through a rack.
    ACKEE_PROPERTY(float, across) = 42.0f;

    void on_tick(float) override {
        const float reach_m = std::fmax(reach.get(), 1.0f);
        const float across_m = std::fmax(across.get(), 1.0f);
        const float down = 2.0f * reach_m;
        const float loop_length = 2.0f * (down + across_m);
        const float speed_m = std::fmax(speed.get(), 0.1f);
        float d = static_cast<float>(elapsed()) * speed_m;
        d -= std::floor(d / loop_length) * loop_length;
        const float h = height.get();
        ackee::Vec3 position{};
        ackee::Vec3 target{};
        // Leg one: down the first aisle. Leg two: across the far end, looking back down the
        // aisles it passes. Leg three: up the second aisle. Leg four: across the near end.
        if (d < down) {
            const float z = reach_m - d;
            position = ackee::Vec3{0.0f, h, z};
            target = ackee::Vec3{0.0f, h, z - 20.0f};
        } else if (d < down + across_m) {
            const float x = -(d - down);
            position = ackee::Vec3{x, h, -reach_m};
            target = ackee::Vec3{x, h, -reach_m + 20.0f};
        } else if (d < 2.0f * down + across_m) {
            const float z = -reach_m + (d - down - across_m);
            position = ackee::Vec3{-across_m, h, z};
            target = ackee::Vec3{-across_m, h, z + 20.0f};
        } else {
            const float x = -across_m + (d - 2.0f * down - across_m);
            position = ackee::Vec3{x, h, reach_m};
            target = ackee::Vec3{x, h, reach_m - 20.0f};
        }
        ackee::Transform camera = get_transform();
        camera.translation = position;
        set_transform(camera.looking_at(target, ackee::Vec3::up()));
        set_global("camera_z", static_cast<double>(position.z));
    }
};
ACKEE_REGISTER(FlyThrough);
