// Score, lives, the title and the game over screen, from `ui/hud.ui.ron` (Phase 82): this sets
// the values the layout binds by name and draws it.
// Same behaviour as Hud in samples/blaster_rust/src/lib.rs.
#include <ackee/ackee.hpp>

#include "hud_layout.hpp"

#include <algorithm>
#include <optional>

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
        const int score = static_cast<int>(global("score"));
        const int lives = static_cast<int>(global("lives"));
        const bool game_over = global("game_over") > 0.5;

        const auto scope = profile("hud");
        if (!ui_) {
            ui_ = ackee::layout::Ui::parse(hud_layout);
            if (!ui_) {
                ackee::log_error("the HUD's layout does not read");
                return;
            }
        }
        ui_->set("score", score);
        ui_->set("lives", lives);
        ui_->set("title", time < 3.0f);
        ui_->set("title_alpha", std::min(3.0f - time, 1.0f));
        ui_->set("game_over", game_over);
        ui_->show(*this);
        if (game_over && action_pressed("Restart")) {
            load_game("start");
        }
    }

private:
    std::optional<ackee::layout::Ui> ui_;
};
ACKEE_REGISTER(Hud);
