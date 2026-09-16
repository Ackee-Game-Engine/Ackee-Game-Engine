// The heads-up display: the ground underfoot, the steps taken and the boulders sent off.
// Same behaviour as IslandHud in samples/terrain_rust/src/lib.rs.
#include "island.hpp"

#include <algorithm>
#include <format>

class IslandHud : public ackee::Component {
    ACKEE_COMPONENT(IslandHud)
public:
    ACKEE_PROPERTY(float, shown_steps) = 0.0f;

    void on_tick(float) override {
        const int steps = static_cast<int>(global("steps"));
        const int rolls = static_cast<int>(global("rolls"));
        const char* names[] = {"SAND", "GRASS", "DIRT", "ROCK"};
        const char* surface = names[std::min<std::size_t>(static_cast<std::size_t>(global("surface")), 3)];
        int ground = 0;
        if (const auto walker = find_entity("Walker")) {
            if (const auto at = get_transform(*walker)) {
                ground = static_cast<int>(
                    terrain_height_at(at->translation.x, at->translation.z).value_or(0.0f));
            }
        }

        if (static_cast<float>(steps) != shown_steps) {
            shown_steps = static_cast<float>(steps);
            set_status(std::format("{} steps on the island", steps));
        }

        const ackee::Vec2 screen = ui_screen_size();
        ui_rect({20.0f, 20.0f, 420.0f, 64.0f}, ackee::Color::rgba(0.0f, 0.0f, 0.0f, 0.4f));
        ui_text({40.0f, 32.0f}, 34.0f,
                std::format("{}  {} M  {} STEPS  {} ROLLS", surface, ground, steps, rolls),
                ackee::Color::rgb(1.0f, 0.95f, 0.8f), ackee::Align::Left);
        ui_text({screen.x - 24.0f, screen.y - 44.0f}, 22.0f, "WASD walk   Space jump   Q/E camera",
                ackee::Color::rgba(1.0f, 1.0f, 1.0f, 0.75f), ackee::Align::Right);
    }
};
ACKEE_REGISTER(IslandHud);
