// The top-down template (Phase 91a), in C++20: the waves and the heads-up display. The same as
// `Arena` in samples/starter_top_down_rust, operation for operation.
#include <ackee/ackee.hpp>

#include <array>
#include <cstdint>
#include <format>
#include <string_view>

namespace {
// Where the drones come in: the four gates, in the order the waves use them.
constexpr std::array<ackee::Vec3, 4> gates{{
    {0.0f, 0.9f, -13.5f},
    {13.5f, 0.9f, 0.0f},
    {0.0f, 0.9f, 13.5f},
    {-13.5f, 0.9f, 0.0f},
}};
} // namespace

/// The waves, and the heads-up display.
class Arena : public ackee::Component {
    ACKEE_COMPONENT(Arena)
public:
    ACKEE_PROPERTY(float, spawn_interval) = 0.8f;
    ACKEE_PROPERTY(float, rest_seconds) = 2.5f;
    ACKEE_PROPERTY(std::int32_t, wave) = 0;
    ACKEE_PROPERTY(std::int32_t, to_spawn) = 0;
    ACKEE_PROPERTY(float, spawn_timer) = 0.0f;
    ACKEE_PROPERTY(float, rest) = 1.0f;
    ACKEE_PROPERTY(std::int32_t, gate) = 0;
    ACKEE_PROPERTY(bool, over) = false;

    void on_tick(float dt) override {
        float health = 0.0f;
        if (const auto ranger = find_entity("Ranger")) {
            health = attribute(*ranger, "health").value_or(0.0f);
        }
        if (!over) {
            if (health <= 0.0f) {
                over = true;
                set_global("game_over", 1.0);
                play_sound("sounds/horn.wav", 0.8f);
            } else if (to_spawn > 0) {
                // A wave coming in: a drone at the next gate every `spawn_interval`.
                spawn_timer = spawn_timer - dt;
                if (spawn_timer <= 0.0f) {
                    spawn_timer = spawn_interval.get();
                    to_spawn = to_spawn - 1;
                    gate = (gate + 1) % 4;
                    const ackee::Vec3 at = gates[static_cast<std::size_t>(gate.get())];
                    spawn_prefab("top_down/drone.ron", ackee::Transform::from_xyz(at.x, at.y, at.z));
                    add("alive", 1.0);
                }
            } else if (global("alive") <= 0.0) {
                // The arena is empty: a breather, then a bigger wave.
                rest = rest - dt;
                if (rest <= 0.0f) {
                    rest = rest_seconds.get();
                    wave = wave + 1;
                    to_spawn = 2 + wave * 2;
                    spawn_timer = 0.0f;
                    set_global("wave", static_cast<double>(wave.get()));
                    play_sound("sounds/horn.wav", 0.5f);
                }
            }
        } else if (action_pressed("Restart")) {
            reload_scene();
        }

        // The heads-up display.
        const ackee::Vec2 screen = ui_screen_size();
        ui_rect({20.0f, 20.0f, 320.0f, 56.0f}, ackee::Color::rgba(0.0f, 0.0f, 0.0f, 0.45f));
        ui_rect({36.0f, 38.0f, 288.0f, 20.0f}, ackee::Color::rgba(0.25f, 0.05f, 0.05f, 0.9f));
        ui_rect({36.0f, 38.0f, 288.0f * health / 100.0f, 20.0f}, ackee::Color::rgb(0.85f, 0.15f, 0.12f));
        ui_text({screen.x * 0.5f, 24.0f}, 40.0f, std::format("WAVE {}", wave.get()), ackee::Color::white(),
                ackee::Align::Center);
        const auto score = static_cast<std::int32_t>(global("score"));
        ui_text({screen.x - 36.0f, 24.0f}, 34.0f, std::format("SCORE {}", score), ackee::Color::rgb(1.0f, 0.85f, 0.3f),
                ackee::Align::Right);
        if (over) {
            const float cx = screen.x * 0.5f;
            ui_rect({cx - 260.0f, 200.0f, 520.0f, 150.0f}, ackee::Color::rgba(0.0f, 0.0f, 0.0f, 0.6f));
            ui_text({cx, 214.0f}, 64.0f, "OVERRUN", ackee::Color::white(), ackee::Align::Center);
            ui_text({cx, 296.0f}, 28.0f, "press R to try again", ackee::Color::rgba(1.0f, 1.0f, 1.0f, 0.8f),
                    ackee::Align::Center);
        }
        ui_text({24.0f, screen.y - 44.0f}, 22.0f, "WASD move   arrows aim and fire   click or Space fire ahead",
                ackee::Color::rgba(1.0f, 1.0f, 1.0f, 0.75f), ackee::Align::Left);
    }

private:
    void add(std::string_view name, double amount) { set_global(name, global(name) + amount); }
};
ACKEE_REGISTER(Arena);
