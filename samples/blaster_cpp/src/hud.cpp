// Score, lives, the title and the game over screen.
// Same behaviour as Hud in samples/blaster_rust/src/lib.rs.
#include <ackee/ackee.hpp>

#include <algorithm>
#include <format>

class Hud : public ackee::Component {
    ACKEE_COMPONENT(Hud)
public:
    ACKEE_PROPERTY(float, time) = 0.0f;
    ACKEE_PROPERTY(bool, started) = false;

    void on_tick(float dt) override {
        if (!started) {
            started = true;
            save_game("start");
            play_sound("sounds/start.wav", 0.5f);
        }
        time += dt;
        const ackee::Vec2 screen = ui_screen_size();
        const int score = static_cast<int>(global("score"));
        const int lives = static_cast<int>(global("lives"));

        const auto scope = profile("hud");
        ui_text({28.0f, 20.0f}, 36.0f, std::format("SCORE {:05}", score), ackee::Color::white(), ackee::Align::Left);
        for (int i = 0; i < lives; ++i) {
            const float x = screen.x - 28.0f - 44.0f * static_cast<float>(i + 1);
            ui_image({x, 22.0f, 36.0f, 36.0f}, "textures/ship_icon.png", ackee::Color::white());
        }
        if (time < 3.0f) {
            const float alpha = std::min(3.0f - time, 1.0f);
            const float center = screen.x * 0.5f;
            ui_text({center, 250.0f}, 80.0f, "ACKEE BLASTER", ackee::Color::rgba(1.0f, 0.85f, 0.3f, alpha),
                    ackee::Align::Center);
            ui_text({center, 350.0f}, 26.0f, "Arrows or WASD to fly, Space to fire",
                    ackee::Color::rgba(0.8f, 0.85f, 1.0f, alpha), ackee::Align::Center);
        }
        if (global("game_over") > 0.5) {
            ui_rect({0.0f, 0.0f, screen.x, screen.y}, ackee::Color::rgba(0.0f, 0.0f, 0.0f, 0.55f));
            const float center = screen.x * 0.5f;
            ui_text({center, 250.0f}, 96.0f, "GAME OVER", ackee::Color::rgb(1.0f, 0.35f, 0.3f), ackee::Align::Center);
            ui_text({center, 380.0f}, 30.0f, std::format("Final score {}", score), ackee::Color::white(),
                    ackee::Align::Center);
            ui_text({center, 430.0f}, 26.0f, "Press R to play again", ackee::Color::rgb(0.8f, 0.85f, 1.0f),
                    ackee::Align::Center);
            if (action_pressed("Restart")) {
                load_game("start");
            }
        }
    }
};
ACKEE_REGISTER(Hud);
