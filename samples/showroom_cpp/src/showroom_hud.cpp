// What is on: how full the puddles are and where the robot has walked to, so a screenshot says
// what it is showing. Same as ShowroomHud in samples/showroom_rust/src/lib.rs.
#include <ackee/ackee.hpp>

#include <format>

class ShowroomHud : public ackee::Component {
    ACKEE_COMPONENT(ShowroomHud)
public:
    void on_tick(float) override {
        const int puddles = static_cast<int>(global("puddles") * 100.0);
        const int robot = static_cast<int>(global("robot"));
        const ackee::Vec2 screen = ui_screen_size();
        ui_rect({20.0f, 20.0f, 420.0f, 64.0f}, ackee::Color::rgba(0.0f, 0.0f, 0.0f, 0.45f));
        ui_text({40.0f, 32.0f}, 32.0f,
                std::format("REFLECTIONS   WATER {}%   ROBOT {} M", puddles, robot),
                ackee::Color::rgb(0.85f, 0.92f, 1.0f), ackee::Align::Left);
        ui_text({screen.x - 24.0f, screen.y - 44.0f}, 22.0f, "Everything in the mirrors is traced",
                ackee::Color::rgba(1.0f, 1.0f, 1.0f, 0.75f), ackee::Align::Right);
    }
};
ACKEE_REGISTER(ShowroomHud);
