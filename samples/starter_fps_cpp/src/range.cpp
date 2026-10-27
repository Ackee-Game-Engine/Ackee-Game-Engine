// The first-person shooter template (Phase 91a), in C++20: the round's clock and the heads-up
// display. The same as `Range` in samples/starter_fps_rust, operation for operation.
#include <ackee/ackee.hpp>

#include <cmath>
#include <cstdint>
#include <format>

/// The round: a clock that runs down, and the heads-up display.
class Range : public ackee::Component {
    ACKEE_COMPONENT(Range)
public:
    ACKEE_PROPERTY(float, round_seconds) = 90.0f;
    ACKEE_PROPERTY(float, time_left) = 0.0f;
    ACKEE_PROPERTY(bool, started) = false;
    ACKEE_PROPERTY(bool, over) = false;

    void on_tick(float dt) override {
        if (!started) {
            started = true;
            time_left = round_seconds.get();
        }
        if (!over) {
            time_left = time_left - dt;
            if (time_left <= 0.0f) {
                time_left = 0.0f;
                over = true;
                set_global("round_over", 1.0);
                play_sound("sounds/horn.wav", 0.8f);
            }
        }
        set_global("time_left", static_cast<double>(time_left.get()));

        // The heads-up display, in UI units (the screen is 720 tall).
        const ackee::Vec2 screen = ui_screen_size();
        const float cx = screen.x * 0.5f;
        const float cy = screen.y * 0.5f;
        const ackee::Color white = ackee::Color::rgba(1.0f, 1.0f, 1.0f, 0.9f);
        ui_rect({cx - 10.0f, cy - 1.0f, 20.0f, 2.0f}, white);
        ui_rect({cx - 1.0f, cy - 10.0f, 2.0f, 20.0f}, white);

        const auto score = static_cast<std::int32_t>(global("score"));
        ui_rect({20.0f, 20.0f, 240.0f, 56.0f}, ackee::Color::rgba(0.0f, 0.0f, 0.0f, 0.45f));
        ui_text({36.0f, 30.0f}, 34.0f, std::format("SCORE {}", score), ackee::Color::rgb(1.0f, 0.85f, 0.3f),
                ackee::Align::Left);
        const auto seconds = static_cast<std::int32_t>(std::ceil(time_left.get()));
        ui_text({cx, 24.0f}, 40.0f, std::format("{}", seconds), ackee::Color::white(), ackee::Align::Center);

        const auto ammo = static_cast<std::int32_t>(global("ammo"));
        ui_text({screen.x - 36.0f, screen.y - 80.0f}, 40.0f, std::format("AMMO {}", ammo), ackee::Color::white(),
                ackee::Align::Right);
        if (global("reloading") > 0.5) {
            ui_text({cx, cy + 40.0f}, 28.0f, "RELOADING", ackee::Color::rgb(1.0f, 0.85f, 0.3f), ackee::Align::Center);
        }
        if (over) {
            ui_rect({cx - 260.0f, cy - 110.0f, 520.0f, 120.0f}, ackee::Color::rgba(0.0f, 0.0f, 0.0f, 0.6f));
            ui_text({cx, cy - 96.0f}, 64.0f, "ROUND OVER", ackee::Color::white(), ackee::Align::Center);
        }
        ui_text({24.0f, screen.y - 44.0f}, 22.0f,
                "WASD move   mouse or arrows look   click or Ctrl fire   R reload   Space jump",
                ackee::Color::rgba(1.0f, 1.0f, 1.0f, 0.75f), ackee::Align::Left);
    }
};
ACKEE_REGISTER(Range);
