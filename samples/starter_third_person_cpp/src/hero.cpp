// The third-person action template (Phase 91a), in C++20: the hero. The same as `Hero` in
// samples/starter_third_person_rust, operation for operation.
#include <ackee/ackee.hpp>

#include <algorithm>
#include <cmath>
#include <string_view>

/// Runs where it faces, turns with the mouse, jumps, dodges and swings a sword.
class Hero : public ackee::Component {
    ACKEE_COMPONENT(Hero)
public:
    ACKEE_PROPERTY(float, move_speed) = 5.0f;
    ACKEE_PROPERTY(float, dodge_speed) = 13.0f;
    ACKEE_PROPERTY(float, dodge_seconds) = 0.25f;
    ACKEE_PROPERTY(float, dodge_stamina) = 30.0f;
    ACKEE_PROPERTY(float, jump_speed) = 6.0f;
    ACKEE_PROPERTY(float, gravity) = 18.0f;
    ACKEE_PROPERTY(float, turn_speed) = 2.5f;
    ACKEE_PROPERTY(float, mouse_sensitivity) = 0.0025f;
    ACKEE_PROPERTY(float, attack_interval) = 0.45f;
    ACKEE_PROPERTY(float, yaw) = 0.0f;
    ACKEE_PROPERTY(float, vertical_velocity) = 0.0f;
    ACKEE_PROPERTY(bool, grounded) = false;
    ACKEE_PROPERTY(float, dodging) = 0.0f;
    ACKEE_PROPERTY(float, attack_cooldown) = 0.0f;
    ACKEE_PROPERTY(ackee::Vec3, spawn_point) = ackee::Vec3{};
    ACKEE_PROPERTY(bool, initialized) = false;

    void on_tick(float dt) override {
        const ackee::Entity me = entity();
        if (!initialized) {
            initialized = true;
            spawn_point = get_transform().translation;
            capture_mouse(true);
            apply_effect(me, "third_person/stamina_regen.effect.ron", false);
        }

        // Turn: the keys and the stick at a speed, the mouse by how far it moved. The camera
        // rig follows behind.
        const ackee::Vec2 mouse = mouse_delta();
        yaw = yaw - axis("Turn") * turn_speed * dt - mouse.x * mouse_sensitivity;
        transform()->rotation = ackee::Quat::from_rotation_y(yaw);

        // Run where it faces; a dodge is a burst straight ahead, paid for in stamina.
        const float sin = std::sin(yaw.get());
        const float cos = std::cos(yaw.get());
        const float stamina = attribute(me, "stamina").value_or(0.0f);
        if (action_pressed("Dodge") && dodging <= 0.0f && stamina >= dodge_stamina) {
            apply_effect(me, "third_person/dodge_cost.effect.ron", false);
            dodging = dodge_seconds.get();
            add("dodges", 1.0);
            play_sound("sounds/swing.wav", 0.5f);
        }
        float x = 0.0f;
        float z = 0.0f;
        float speed = 0.0f;
        if (dodging > 0.0f) {
            dodging = dodging - dt;
            x = -sin;
            z = -cos;
            speed = dodge_speed.get();
        } else {
            const float forward = axis("MoveForward");
            const float right = axis("MoveRight");
            x = -sin * forward + cos * right;
            z = -cos * forward - sin * right;
            speed = move_speed.get();
        }
        const float length = std::sqrt(x * x + z * z);
        if (length > 1.0f) {
            x /= length;
            z /= length;
        }
        vertical_velocity = vertical_velocity - gravity * dt;
        if (grounded && action_pressed("Jump")) {
            vertical_velocity = jump_speed.get();
            play_sound("sounds/jump.wav", 0.5f);
        }
        const float stride = speed * dt;
        const auto moved = move_character({x * stride, vertical_velocity * dt, z * stride}, dt);
        grounded = moved.has_value() && moved->grounded;
        if (grounded && vertical_velocity < 0.0f) {
            vertical_velocity = -1.0f;
        }

        // The sword: everything tagged Enemy in a sphere in front takes the cut.
        attack_cooldown = std::max(attack_cooldown - dt, 0.0f);
        if (action_pressed("Attack") && attack_cooldown <= 0.0f) {
            attack_cooldown = attack_interval.get();
            add("swings", 1.0);
            play_sound("sounds/swing.wav", 0.7f);
            play_animation(me, "Attack", 0.08f, false);
            const ackee::Vec3 at = get_transform().translation;
            const ackee::Vec3 centre{at.x - sin * 1.1f, at.y, at.z - cos * 1.1f};
            for (const ackee::Entity other : overlap_sphere(centre, 1.1f, ackee::LayerMask::all())) {
                if (has_tag(other, "Enemy")) {
                    apply_effect(other, "third_person/slash.effect.ron", false);
                    add("hits", 1.0);
                    play_sound("sounds/hit.wav", 0.7f);
                }
            }
        } else if (attack_cooldown < attack_interval - 0.35f) {
            const bool moving = length > 0.1f;
            play_animation(me, moving ? "Run" : "Idle", 0.2f, true);
        }

        // Out of health, or off the edge of the world: back to the start, healed.
        const bool fallen = get_transform().translation.y < -10.0f;
        if (fallen || attribute(me, "health").value_or(0.0f) <= 0.0f) {
            ackee::Transform back = get_transform();
            back.translation = spawn_point;
            set_transform(back);
            vertical_velocity = 0.0f;
            set_attribute_base(me, "health", 100.0f);
            add("deaths", 1.0);
        }
    }

private:
    void add(std::string_view name, double amount) { set_global(name, global(name) + amount); }
};
ACKEE_REGISTER(Hero);
