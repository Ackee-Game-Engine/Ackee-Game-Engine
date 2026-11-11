// The third-person action template (Phase 91a), in C++20: the round and the heads-up display.
// The same as `Courtyard` in samples/starter_third_person_rust, operation for operation.
#include <ackee/ackee.hpp>

#include <cstdint>
#include <format>

/// The round, and the heads-up display.
class Courtyard : public ackee::Component {
    ACKEE_COMPONENT(Courtyard)
public:
    ACKEE_PROPERTY(std::int32_t, gems_total) = 6;
    ACKEE_PROPERTY(std::int32_t, foes_total) = 3;
    ACKEE_PROPERTY(bool, cleared) = false;

    void on_tick(float) override {
        const auto gems = static_cast<std::int32_t>(global("gems"));
        const auto kills = static_cast<std::int32_t>(global("kills"));
        if (!cleared && gems >= gems_total.get() && kills >= foes_total.get()) {
            cleared = true;
            set_global("cleared", 1.0);
            play_sound("sounds/horn.wav", 0.8f);
        }

        // The heads-up display: the hero's health and stamina, what is left to do.
        float health = 0.0f;
        float stamina = 0.0f;
        if (const auto hero = find_entity("Hero")) {
            health = attribute(*hero, "health").value_or(0.0f);
            stamina = attribute(*hero, "stamina").value_or(0.0f);
        }
        const ackee::Vec2 screen = ui_screen_size();
        ui_rect({20.0f, 20.0f, 320.0f, 76.0f}, ackee::Color::rgba(0.0f, 0.0f, 0.0f, 0.45f));
        ui_rect({36.0f, 34.0f, 288.0f, 18.0f}, ackee::Color::rgba(0.25f, 0.05f, 0.05f, 0.9f));
        ui_rect({36.0f, 34.0f, 288.0f * health / 100.0f, 18.0f}, ackee::Color::rgb(0.85f, 0.15f, 0.12f));
        ui_rect({36.0f, 62.0f, 288.0f, 12.0f}, ackee::Color::rgba(0.15f, 0.15f, 0.05f, 0.9f));
        ui_rect({36.0f, 62.0f, 288.0f * stamina / 100.0f, 12.0f}, ackee::Color::rgb(0.85f, 0.75f, 0.2f));
        ui_text({screen.x - 36.0f, 24.0f}, 34.0f, std::format("GEMS {} / {}", gems, gems_total.get()),
                ackee::Color::rgb(0.4f, 1.0f, 0.6f), ackee::Align::Right);
        ui_text({screen.x - 36.0f, 64.0f}, 28.0f, std::format("FOES {} / {}", kills, foes_total.get()),
                ackee::Color::white(), ackee::Align::Right);
        if (cleared) {
            const float cx = screen.x * 0.5f;
            ui_rect({cx - 300.0f, 150.0f, 600.0f, 110.0f}, ackee::Color::rgba(0.0f, 0.0f, 0.0f, 0.6f));
            ui_text({cx, 164.0f}, 64.0f, "COURTYARD CLEAR", ackee::Color::white(), ackee::Align::Center);
        }
        ui_text({24.0f, screen.y - 44.0f}, 22.0f,
                "WASD run   mouse or arrows turn   click or J swing   Shift dodge   Space jump",
                ackee::Color::rgba(1.0f, 1.0f, 1.0f, 0.75f), ackee::Align::Left);
    }
};
ACKEE_REGISTER(Courtyard);
