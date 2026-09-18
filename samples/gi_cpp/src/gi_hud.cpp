// What is on: how far the door has swung and where the sun is, so a screenshot says what it is
// showing. Same as GiHud in samples/gi_rust/src/lib.rs.
#include <ackee/ackee.hpp>

#include <format>

class GiHud : public ackee::Component {
    ACKEE_COMPONENT(GiHud)
public:
    void on_tick(float) override {
        const int door = static_cast<int>(global("door") * 100.0);
        const int sun = static_cast<int>(global("sun"));
        const ackee::Vec2 screen = ui_screen_size();
        ui_rect({20.0f, 20.0f, 380.0f, 64.0f}, ackee::Color::rgba(0.0f, 0.0f, 0.0f, 0.45f));
        ui_text({40.0f, 32.0f}, 32.0f,
                std::format("DYNAMIC GI   DOOR {}%   SUN {} DEG", door, sun),
                ackee::Color::rgb(1.0f, 0.95f, 0.85f), ackee::Align::Left);
        ui_text({screen.x - 24.0f, screen.y - 44.0f}, 22.0f, "E opens the door",
                ackee::Color::rgba(1.0f, 1.0f, 1.0f, 0.75f), ackee::Align::Right);
    }
};
ACKEE_REGISTER(GiHud);
