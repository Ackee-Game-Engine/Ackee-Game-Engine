// The first-person shooter template (Phase 91a), in C++20: the player, who walks, jumps, looks
// and shoots. samples/starter_fps_rust is the same game in Rust and samples/starter_fps_graph as
// graphs; the three play a replay to the same numbers, so this follows the Rust operation for
// operation.
#include <ackee/ackee.hpp>

#include <algorithm>
#include <cmath>
#include <cstdint>

namespace {
// How far above the capsule's centre the eye (and the camera) is, metres.
constexpr float eye = 0.7f;
} // namespace

/// Walks, jumps, looks and shoots: a ray from the eye, and an effect on what it hits.
class Player : public ackee::Component {
    ACKEE_COMPONENT(Player)
public:
    ACKEE_PROPERTY(float, move_speed) = 5.0f;
    ACKEE_PROPERTY(float, jump_speed) = 6.0f;
    ACKEE_PROPERTY(float, gravity) = 18.0f;
    ACKEE_PROPERTY(float, turn_speed) = 2.0f;
    ACKEE_PROPERTY(float, mouse_sensitivity) = 0.0025f;
    ACKEE_PROPERTY(std::int32_t, magazine) = 12;
    ACKEE_PROPERTY(float, fire_interval) = 0.15f;
    ACKEE_PROPERTY(float, reload_seconds) = 1.2f;
    ACKEE_PROPERTY(float, range) = 60.0f;
    ACKEE_PROPERTY(float, yaw) = 0.0f;
    ACKEE_PROPERTY(float, pitch) = 0.0f;
    ACKEE_PROPERTY(float, vertical_velocity) = 0.0f;
    ACKEE_PROPERTY(bool, grounded) = false;
    ACKEE_PROPERTY(std::int32_t, ammo) = 0;
    ACKEE_PROPERTY(float, cooldown) = 0.0f;
    ACKEE_PROPERTY(float, reloading) = 0.0f;
    ACKEE_PROPERTY(ackee::Vec3, spawn_point) = ackee::Vec3{};
    ACKEE_PROPERTY(bool, initialized) = false;

    void on_tick(float dt) override {
        if (!initialized) {
            initialized = true;
            spawn_point = get_transform().translation;
            ammo = magazine.get();
            capture_mouse(true);
        }

        // Look: the keys and the stick turn at a speed, the mouse by how far it moved.
        const ackee::Vec2 mouse = mouse_delta();
        yaw = yaw - axis("Turn") * turn_speed * dt - mouse.x * mouse_sensitivity;
        pitch = std::clamp(pitch + axis("LookUp") * turn_speed * dt - mouse.y * mouse_sensitivity, -1.4f, 1.4f);
        transform()->rotation = ackee::Quat::from_rotation_y(yaw);
        if (const auto camera = find_entity("Camera")) {
            const ackee::Transform view{{0.0f, eye, 0.0f}, ackee::Quat::from_rotation_x(pitch), {1.0f, 1.0f, 1.0f}};
            set_local_transform(*camera, view);
        }

        // Walk where the view faces, at most at full speed on a diagonal.
        const float sin = std::sin(yaw.get());
        const float cos = std::cos(yaw.get());
        const float forward = axis("MoveForward");
        const float right = axis("MoveRight");
        float x = -sin * forward + cos * right;
        float z = -cos * forward - sin * right;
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
        const float stride = move_speed * dt;
        const auto moved = move_character({x * stride, vertical_velocity * dt, z * stride}, dt);
        grounded = moved.has_value() && moved->grounded;
        if (grounded && vertical_velocity < 0.0f) {
            vertical_velocity = -1.0f;
        }

        // The rifle: a reload runs out its time, R reloads early, an empty magazine reloads
        // itself, and a held trigger fires every `fire_interval`.
        cooldown = std::max(cooldown - dt, 0.0f);
        if (reloading > 0.0f) {
            reloading = reloading - dt;
            if (reloading <= 0.0f) {
                reloading = 0.0f;
                ammo = magazine.get();
            }
        } else if (action_pressed("Reload") && ammo < magazine) {
            start_reload();
        } else if (action_down("Fire") && cooldown <= 0.0f) {
            if (ammo > 0) {
                fire();
            } else {
                start_reload();
            }
        }
        set_global("ammo", static_cast<double>(ammo.get()));
        set_global("reloading", reloading > 0.0f ? 1.0 : 0.0);

        // Off the edge of the world: back to the start.
        if (get_transform().translation.y < -10.0f) {
            ackee::Transform back = get_transform();
            back.translation = spawn_point;
            set_transform(back);
            vertical_velocity = 0.0f;
        }
    }

private:
    void count(const char* global_name) { set_global(global_name, global(global_name) + 1.0); }

    void start_reload() {
        reloading = reload_seconds.get();
        play_sound("sounds/reload.wav", 0.6f);
        count("reloads");
    }

    // One shot: a ray from the eye along the view, sparks where it lands, and the shot's
    // effect on a target it hits.
    void fire() {
        ammo = ammo - 1;
        cooldown = fire_interval.get();
        count("shots");
        play_sound("sounds/shoot.wav", 0.6f);
        const ackee::Vec3 at = get_transform().translation;
        const ackee::Vec3 origin{at.x, at.y + eye, at.z};
        const float level = std::cos(pitch.get());
        const ackee::Vec3 direction{-std::sin(yaw.get()) * level, std::sin(pitch.get()),
                                    -std::cos(yaw.get()) * level};
        const auto hit = raycast_layers(origin, direction, range, entity(), ackee::LayerMask::all());
        if (!hit) {
            return;
        }
        spawn_prefab("effects/sparks.ron", ackee::Transform::from_xyz(hit->point.x, hit->point.y, hit->point.z));
        if (has_tag(hit->entity, "Target")) {
            apply_effect(hit->entity, "fps/shot.effect.ron", false);
            count("hits");
            play_sound("sounds/hit.wav", 0.7f);
        }
    }
};
ACKEE_REGISTER(Player);
