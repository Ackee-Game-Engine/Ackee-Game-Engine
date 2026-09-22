// The heads-up display: the clock, the forecast, the ground underfoot and what the day has done
// so far. Same behaviour as SeasonsHud in samples/seasons_rust/src/lib.rs.
#include "seasons.hpp"

#include <algorithm>
#include <cmath>
#include <format>

class SeasonsHud : public ackee::Component {
    ACKEE_COMPONENT(SeasonsHud)
public:
    /// The forecast the status line last said, so it is said once rather than every tick.
    ACKEE_PROPERTY(float, shown) = 0.0f;

    void on_tick(float) override {
        const auto hour = static_cast<float>(global("hour"));
        const auto forecast = std::min<std::size_t>(static_cast<std::size_t>(global("forecast")),
                                                    seasons::forecast_names.size() - 1);
        const char* names[] = {"SAND", "GRASS", "PIER", "SNOW"};
        const char* surface = names[std::min<std::size_t>(static_cast<std::size_t>(global("surface")), 3)];
        const auto steps = static_cast<int>(global("steps"));
        const auto strikes = static_cast<int>(global("strikes"));
        const auto wetness = static_cast<float>(global("wetness"));
        const auto snow = static_cast<float>(global("snow"));
        const auto wind = static_cast<float>(global("wind"));
        const bool night = global("sun") <= 0.0;

        if (static_cast<float>(forecast) != shown) {
            shown = static_cast<float>(forecast);
            set_status(seasons::forecast_names[forecast]);
        }

        const ackee::Vec2 screen = ui_screen_size();
        ui_rect({20.0f, 20.0f, 470.0f, 104.0f}, ackee::Color::rgba(0.0f, 0.0f, 0.0f, 0.45f));
        const auto minutes = static_cast<int>((hour - std::floor(hour)) * 60.0f);
        ui_text({40.0f, 32.0f}, 36.0f,
                std::format("{:02}:{:02}  {}{}", static_cast<int>(hour), minutes,
                            seasons::forecast_names[forecast], night ? "  - NIGHT" : ""),
                ackee::Color::rgb(1.0f, 0.95f, 0.82f), ackee::Align::Left);
        // Every number is turned into an integer before it is formatted. Rust's `{:.0}` rounds
        // half away from zero and C++'s `{:.0f}` rounds half to even, and the parity run compares
        // these two HUDs pixel for pixel.
        ui_text({40.0f, 76.0f}, 24.0f,
                std::format("{}  {} STEPS  {} BOLTS  WIND {} M/S  WET {}%  SNOW {}%", surface,
                            steps, strikes, static_cast<int>(wind),
                            static_cast<int>(wetness * 100.0f), static_cast<int>(snow * 100.0f)),
                ackee::Color::rgba(0.92f, 0.94f, 1.0f, 0.85f), ackee::Align::Left);
        ui_text({screen.x - 24.0f, screen.y - 44.0f}, 22.0f,
                "Nothing to press: the day runs itself",
                ackee::Color::rgba(1.0f, 1.0f, 1.0f, 0.7f), ackee::Align::Right);
    }
};
ACKEE_REGISTER(SeasonsHud);
