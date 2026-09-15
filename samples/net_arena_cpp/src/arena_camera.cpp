// Follows the local player from behind and above; looks over the arena otherwise.
// Same behaviour as ArenaCamera in samples/net_arena_rust/src/lib.rs.
#include "arena.hpp"

class ArenaCamera : public ackee::Component {
    ACKEE_COMPONENT(ArenaCamera)
public:
    ACKEE_PROPERTY(float, distance) = 7.0f;
    ACKEE_PROPERTY(float, height) = 4.0f;

    void on_tick(float) override {
        if (global("has_view") < 0.5) {
            return;
        }
        const ackee::Vec3 target{static_cast<float>(global("view_x")), static_cast<float>(global("view_y")),
                                 static_cast<float>(global("view_z"))};
        const ackee::Vec3 ahead = arena::forward(static_cast<float>(global("view_yaw")));
        const ackee::Vec3 eye = target - ahead * distance + ackee::Vec3::up() * height;
        const ackee::Vec3 look = target + ahead * 4.0f;
        set_transform(ackee::Transform::from_translation(eye).looking_at(look, ackee::Vec3::up()));
    }
};
ACKEE_REGISTER(ArenaCamera);
