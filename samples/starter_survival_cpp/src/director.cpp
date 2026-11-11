// The co-op survival template (Phase 91a), in C++20: the day, the night and the heads-up
// display. The same as `Director` in samples/starter_survival_rust, operation for operation.
#include <ackee/ackee.hpp>

#include <array>
#include <cmath>
#include <cstdint>
#include <format>

namespace {
// Where the shades come out of the wood: six places on a ring round the fire, in turn.
constexpr std::array<ackee::Vec3, 6> spots{{
    {15.0f, 0.95f, 0.0f},
    {7.5f, 0.95f, -13.0f},
    {-7.5f, 0.95f, -13.0f},
    {-15.0f, 0.95f, 0.0f},
    {-7.5f, 0.95f, 13.0f},
    {7.5f, 0.95f, 13.0f},
}};
} // namespace

/// The day and the night, the shades, the second player, and the heads-up display.
class Director : public ackee::Component {
    ACKEE_COMPONENT(Director)
public:
    ACKEE_PROPERTY(float, day_seconds) = 10.0f;
    ACKEE_PROPERTY(float, night_seconds) = 20.0f;
    ACKEE_PROPERTY(std::int32_t, nights_to_win) = 3;
    ACKEE_PROPERTY(float, spawn_interval) = 1.5f;
    ACKEE_PROPERTY(float, clock) = 0.0f;
    ACKEE_PROPERTY(std::int32_t, night) = 0;
    ACKEE_PROPERTY(bool, is_night) = false;
    ACKEE_PROPERTY(std::int32_t, to_spawn) = 0;
    ACKEE_PROPERTY(float, spawn_timer) = 0.0f;
    ACKEE_PROPERTY(std::int32_t, spot) = 0;
    ACKEE_PROPERTY(bool, joined) = false;
    ACKEE_PROPERTY(bool, started) = false;

    void on_tick(float dt) override {
        if (!started) {
            started = true;
            set_players_joining(true);
        }
        // A second pad that joins brings the second survivor in, beside the fire.
        if (!joined && player_count() >= 2) {
            joined = true;
            spawn_prefab("survival/survivor_two.ron", ackee::Transform::from_xyz(2.0f, 0.95f, 3.0f));
        }
        const bool over = global("fire_out") > 0.5 || global("won") > 0.5;
        if (!over) {
            clock = clock + dt;
            if (!is_night && clock >= day_seconds) {
                // Dusk: the shades come.
                is_night = true;
                clock = 0.0f;
                night = night + 1;
                to_spawn = 2 + night * 2;
                spawn_timer = 0.0f;
                set_global("night", static_cast<double>(night.get()));
                set_global("is_night", 1.0);
                play_sound("sounds/horn.wav", 0.6f);
            } else if (is_night && clock >= night_seconds) {
                // Dawn.
                is_night = false;
                clock = 0.0f;
                set_global("is_night", 0.0);
                if (night >= nights_to_win) {
                    set_global("won", 1.0);
                    play_sound("sounds/horn.wav", 0.9f);
                }
            }
            if (is_night && to_spawn > 0) {
                spawn_timer = spawn_timer - dt;
                if (spawn_timer <= 0.0f) {
                    spawn_timer = spawn_interval.get();
                    to_spawn = to_spawn - 1;
                    spot = (spot + 1) % 6;
                    const ackee::Vec3 at = spots[static_cast<std::size_t>(spot.get())];
                    spawn_prefab("survival/shade.ron", ackee::Transform::from_xyz(at.x, at.y, at.z));
                }
            }
        }

        // The heads-up display. At night the screen is darker, but for the fire's glow.
        const ackee::Vec2 screen = ui_screen_size();
        if (is_night) {
            ui_rect({0.0f, 0.0f, screen.x, screen.y}, ackee::Color::rgba(0.02f, 0.03f, 0.1f, 0.35f));
        }
        const auto fuel = static_cast<float>(global("fuel"));
        ui_rect({20.0f, 20.0f, 320.0f, 84.0f}, ackee::Color::rgba(0.0f, 0.0f, 0.0f, 0.45f));
        ui_text({36.0f, 26.0f}, 24.0f, "FIRE", ackee::Color::rgb(1.0f, 0.7f, 0.3f), ackee::Align::Left);
        ui_rect({110.0f, 32.0f, 214.0f, 16.0f}, ackee::Color::rgba(0.25f, 0.1f, 0.02f, 0.9f));
        ui_rect({110.0f, 32.0f, 214.0f * fuel / 100.0f, 16.0f}, ackee::Color::rgb(1.0f, 0.55f, 0.15f));
        const std::string wood = std::format("WOOD {}   {}", static_cast<std::int32_t>(global("wood_0")),
                                             static_cast<std::int32_t>(global("wood_1")));
        ui_text({36.0f, 62.0f}, 28.0f, wood, ackee::Color::white(), ackee::Align::Left);
        const float left = is_night ? night_seconds - clock : day_seconds - clock;
        const std::string when =
            std::format("{} {}   {}", is_night ? "NIGHT" : "DAY", is_night ? night.get() : night.get() + 1,
                        static_cast<std::int32_t>(std::ceil(left)));
        ui_text({screen.x - 36.0f, 24.0f}, 34.0f, when, ackee::Color::white(), ackee::Align::Right);
        const float cx = screen.x * 0.5f;
        if (global("won") > 0.5) {
            ui_rect({cx - 280.0f, 200.0f, 560.0f, 110.0f}, ackee::Color::rgba(0.0f, 0.0f, 0.0f, 0.6f));
            ui_text({cx, 214.0f}, 64.0f, "DAWN. YOU LIVED.", ackee::Color::white(), ackee::Align::Center);
        } else if (global("fire_out") > 0.5) {
            ui_rect({cx - 280.0f, 200.0f, 560.0f, 110.0f}, ackee::Color::rgba(0.0f, 0.0f, 0.0f, 0.6f));
            ui_text({cx, 214.0f}, 64.0f, "THE FIRE IS OUT", ackee::Color::white(), ackee::Align::Center);
        }
        ui_text({24.0f, screen.y - 44.0f}, 22.0f,
                "WASD walk   E chop wood or feed the fire   Space strike   a second pad joins with Start",
                ackee::Color::rgba(1.0f, 1.0f, 1.0f, 0.75f), ackee::Align::Left);
    }
};
ACKEE_REGISTER(Director);
