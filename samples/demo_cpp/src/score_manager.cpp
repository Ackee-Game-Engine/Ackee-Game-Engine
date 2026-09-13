// Shows the score, detects the win, and handles quick save / quick load.
// Same behaviour as ScoreManager in samples/demo_rust/src/lib.rs.
#include <ackee/ackee.hpp>

#include <format>

class ScoreManager : public ackee::Component {
    ACKEE_COMPONENT(ScoreManager)
public:
    ACKEE_PROPERTY(float, total) = 6.0f;
    ACKEE_PROPERTY(float, shown_score) = -1.0f;
    ACKEE_PROPERTY(bool, won) = false;

    void on_tick([[maybe_unused]] float dt) override {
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
        if (action_pressed("Save")) {
            save_game("quicksave");
        }
        if (action_pressed("Load")) {
            load_game("quicksave");
        }
    }
};
ACKEE_REGISTER(ScoreManager);
