// The third-person action template (Phase 91a), in C++20: a gem. The same as `Gem` in
// samples/starter_third_person_rust, operation for operation.
#include <ackee/ackee.hpp>

#include <cmath>
#include <string_view>

/// Spins and bobs; the hero collects it by walking into it.
class Gem : public ackee::Component {
    ACKEE_COMPONENT(Gem)
public:
    ACKEE_PROPERTY(float, spin) = 2.0f;
    ACKEE_PROPERTY(float, age) = 0.0f;
    ACKEE_PROPERTY(float, base_height) = 0.0f;
    ACKEE_PROPERTY(bool, initialized) = false;

    void on_tick(float dt) override {
        if (!initialized) {
            initialized = true;
            base_height = get_transform().translation.y;
        }
        age = age + dt;
        {
            auto t = transform();
            t->rotation = ackee::Quat::from_rotation_y(age * spin);
            t->translation.y = base_height + 0.15f * std::sin(age * 3.0f);
        }
        bool touched = false;
        for (const ackee::Entity other : overlaps()) {
            if (entity_name(other) == "Hero") {
                touched = true;
            }
        }
        if (touched) {
            add("gems", 1.0);
            play_sound("sounds/pickup.wav", 0.8f);
            const ackee::Vec3 at = get_transform().translation;
            spawn_prefab("effects/sparkle.ron", ackee::Transform::from_xyz(at.x, at.y, at.z));
            despawn(entity());
        }
    }

private:
    void add(std::string_view name, double amount) { set_global(name, global(name) + amount); }
};
ACKEE_REGISTER(Gem);
