// The co-op survival template (Phase 91a), in C++20: a tree. The same as `Tree` in
// samples/starter_survival_rust, operation for operation.
#include <ackee/ackee.hpp>

/// A tree to chop: it falls when its wood (an attribute) is gone.
class Tree : public ackee::Component {
    ACKEE_COMPONENT(Tree)
public:
    ACKEE_PROPERTY(bool, felled) = false;

    void on_tick(float) override {
        const ackee::Entity me = entity();
        if (!felled && attribute(me, "wood").value_or(0.0f) <= 0.0f) {
            felled = true;
            play_sound("sounds/break.wav", 0.8f);
            const ackee::Vec3 at = get_transform().translation;
            spawn_prefab("effects/dust.ron", ackee::Transform::from_xyz(at.x, at.y + 1.0f, at.z));
            despawn(me);
        }
    }
};
ACKEE_REGISTER(Tree);
