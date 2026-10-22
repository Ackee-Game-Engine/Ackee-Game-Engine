// Shows the score, detects the win, and handles quick save / quick load.
// Same behaviour as ScoreManager in samples/demo_rust/src/lib.rs.
#include <ackee/ackee.hpp>

#include <format>
#include <string>
#include <string_view>

class ScoreManager : public ackee::Component {
    ACKEE_COMPONENT(ScoreManager)
public:
    ACKEE_PROPERTY(float, total) = 6.0f;
    ACKEE_PROPERTY(float, shown_score) = -1.0f;
    ACKEE_PROPERTY(bool, won) = false;
    // A second robot is in, for a second local player (Phase 60).
    ACKEE_PROPERTY(bool, second_player) = false;

    void on_begin_play() override {
        // The opening: the sun dims and comes back (Phase 42).
        play_sequence("cutscenes/opening.sequence.ron");
        // Couch play (Phase 60): pads join with South or Start. The first robot keeps reading
        // every device; a second player gets a robot of their own.
        set_players_joining(true);
    }

    void on_tick([[maybe_unused]] float dt) override {
        if (!second_player && player_count() >= 2) {
            second_player = true;
            ackee::Transform at;
            at.translation = ackee::Vec3{2.0f, 1.0f, 8.0f};
            spawn_prefab("prefabs/robot_two.ron", at);
            ackee::log_info("A second player joined");
        }
        const float score = static_cast<float>(global("score"));
        if (score >= total && !won) {
            won = true;
            set_global("won", 1.0);
            play_sound("sounds/win.wav", 1.0f);
            ackee::log_info("All {} pickups collected!", total.get());
        }
        if (score != shown_score) {
            shown_score = score;
            set_status(won ? std::format("You collected all {}!  (F9: load quicksave)", total.get())
                           : std::format("Score: {} / {}   (F5 save, F9 load)", score, total.get()));
        }

        // Heads-up display.
        const ackee::Vec2 screen = ui_screen_size();
        ui_rect({20.0f, 20.0f, 370.0f, 64.0f}, ackee::Color::rgba(0.0f, 0.0f, 0.0f, 0.45f));
        const std::string counter =
            std::format("PICKUPS {} / {}", static_cast<int>(score), static_cast<int>(total.get()));
        ui_text({40.0f, 32.0f}, 40.0f, counter, ackee::Color::rgb(1.0f, 0.85f, 0.3f), ackee::Align::Left);
        if (won) {
            ui_text({screen.x * 0.5f, 120.0f}, 80.0f, "YOU WIN!", ackee::Color::white(), ackee::Align::Center);
        }
        ui_text({screen.x - 24.0f, screen.y - 44.0f}, 22.0f, controls_hint(),
                ackee::Color::rgba(1.0f, 1.0f, 1.0f, 0.75f), ackee::Align::Right);

        if (action_pressed("Save")) {
            save_game("quicksave");
        }
        if (action_pressed("Load")) {
            load_game("quicksave");
        }
    }

private:
    // The controls, for whatever the player last touched: the keyboard, or a pad with its own
    // family's button names.
    [[nodiscard]] std::string_view controls_hint() const {
        if (last_input_device() == ackee::InputDevice::KeyboardMouse) {
            return "WASD move   Space jump   Q/E camera   F5/F9 save/load";
        }
        switch (pad_family().value_or(ackee::PadFamily::Generic)) {
        case ackee::PadFamily::PlayStation:
            return "Left stick move   Cross jump   Right stick camera   Options/Share save/load";
        case ackee::PadFamily::Nintendo:
            return "Left stick move   B jump   Right stick camera   +/- save/load";
        default:
            return "Left stick move   A jump   Right stick camera   Menu/View save/load";
        }
    }
};
ACKEE_REGISTER(ScoreManager);
