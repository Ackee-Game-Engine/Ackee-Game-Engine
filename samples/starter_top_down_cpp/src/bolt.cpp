// The top-down template (Phase 91a), in C++20: a blaster bolt. The same as `Bolt` in
// samples/starter_top_down_rust, operation for operation.
#include <ackee/ackee.hpp>

#include <string_view>

/// Flies the way the ranger aimed, hurts the first enemy it touches, and stops at anything
/// solid or when its life runs out.
class Bolt : public ackee::Component {
    ACKEE_COMPONENT(Bolt)
public:
    ACKEE_PROPERTY(float, speed) = 18.0f;
    ACKEE_PROPERTY(float, life) = 1.2f;
    ACKEE_PROPERTY(float, dir_x) = 0.0f;
    ACKEE_PROPERTY(float, dir_z) = 0.0f;
    ACKEE_PROPERTY(bool, started) = false;

    void on_tick(float dt) override {
        if (!started) {
            // Which way to fly: where the ranger aims (it publishes its aim every frame).
            started = true;
            dir_x = static_cast<float>(global("aim_x"));
            dir_z = static_cast<float>(global("aim_z"));
        }
        life = life - dt;
        const ackee::Vec3 at = get_transform().translation;
        const float step = speed * dt;
        transform()->translation = ackee::Vec3{at.x + dir_x * step, at.y, at.z + dir_z * step};
        bool hit = false;
        for (const ackee::Entity other : overlaps()) {
            if (has_tag(other, "Enemy") && !hit) {
                apply_effect(other, "top_down/bolt.effect.ron", false);
                add("hits", 1.0);
                hit = true;
            } else if (has_tag(other, "Solid")) {
                hit = true;
            }
        }
        const ackee::Entity me = entity();
        if (hit) {
            const ackee::Vec3 here = get_transform().translation;
            spawn_prefab("effects/sparks.ron", ackee::Transform::from_xyz(here.x, here.y, here.z));
            despawn(me);
        } else if (life <= 0.0f) {
            despawn(me);
        }
    }

private:
    void add(std::string_view name, double amount) { set_global(name, global(name) + amount); }
};
ACKEE_REGISTER(Bolt);
