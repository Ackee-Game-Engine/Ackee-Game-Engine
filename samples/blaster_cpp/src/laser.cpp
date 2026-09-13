// A laser bolt: flies up and destroys the first asteroid it touches.
// Same behaviour as Laser in samples/blaster_rust/src/lib.rs.
#include <ackee/ackee.hpp>

class Laser : public ackee::Component {
    ACKEE_COMPONENT(Laser)
public:
    ACKEE_PROPERTY(float, speed) = 18.0f;

    void on_tick(float dt) override {
        const ackee::Entity me = entity();
        ackee::Transform t = get_transform();
        t.translation.y += speed * dt;
        set_transform(t);
        if (t.translation.y > 10.0f) {
            despawn(me);
            return;
        }
        for (const ackee::Entity other : overlaps()) {
            if (entity_name(other) != "Asteroid") {
                continue;
            }
            const ackee::Vec3 at = get_transform(other).value_or(t).translation;
            despawn(other);
            despawn(me);
            spawn_prefab("prefabs/explosion.ron", ackee::Transform::from_xyz(at.x, at.y, 0.0f));
            play_sound("sounds/explode.wav", 0.6f);
            set_global("score", global("score") + 10.0);
            break;
        }
    }
};
ACKEE_REGISTER(Laser);
