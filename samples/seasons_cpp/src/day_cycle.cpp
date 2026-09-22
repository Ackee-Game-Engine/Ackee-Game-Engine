// The clock, the beds and everything the rest of the scene reads out of the weather.
// Same behaviour as DayCycle in samples/seasons_rust/src/lib.rs.
//
// ABI 1.15: time_of_day, sun_direction, weather, play_loop, set_loop_volume.
#include "seasons.hpp"

#include <algorithm>
#include <cmath>

class DayCycle : public ackee::Component {
    ACKEE_COMPONENT(DayCycle)
public:
    /// Metres a second of wind that counts as a full-volume bed.
    ACKEE_PROPERTY(float, full_wind) = 18.0f;
    /// How long a bed takes to reach a level it is sent to.
    ACKEE_PROPERTY(float, fade_seconds) = 1.2f;
    /// The two loops, as their handles. Zero before they are started.
    ACKEE_PROPERTY(std::uint32_t, wind_loop) = 0;
    ACKEE_PROPERTY(std::uint32_t, rain_loop) = 0;
    /// The volume each was last told to go to, in sixteenths. Quantized on purpose: a loop's
    /// volume change is a line in the game report, and a bed that followed the wind to the last
    /// bit would write one every tick and drown the report it is meant to be visible in.
    ACKEE_PROPERTY(std::uint32_t, wind_step) = 0;
    ACKEE_PROPERTY(std::uint32_t, rain_step) = 0;

    void on_tick(float) override {
        if (wind_loop == 0u) {
            // Started silent and faded up by the levels below, so that a run that opens clear
            // opens quiet rather than opening on a gale and correcting.
            wind_loop = play_loop("sounds/wind_bed.wav", 0.0f).handle;
            rain_loop = play_loop("sounds/rain_bed.wav", 0.0f).handle;
        }

        const auto state = weather();
        if (!state) {
            return;
        }
        // The beds. Wind is the steady speed against `full_wind`; rain is the intensity, and only
        // when what is falling is rain -- snow is very nearly silent, and what you hear in a
        // blizzard is the wind.
        const float wind = std::clamp(state->wind_speed / std::max(full_wind.get(), 0.1f), 0.0f, 1.0f);
        const float rain = state->precipitation == ackee::Precipitation::Rain
            ? std::clamp(state->precipitation_intensity, 0.0f, 1.0f)
            : 0.0f;
        wind_step = bed(wind_loop.get(), wind_step.get(), wind);
        rain_step = bed(rain_loop.get(), rain_step.get(), rain);

        // What the HUD and the tests read.
        set_global("hour", static_cast<double>(time_of_day()));
        set_global("wetness", static_cast<double>(state->wetness));
        set_global("snow", static_cast<double>(state->snow_cover));
        set_global("wind", static_cast<double>(state->wind_speed));
        // The sun's height above the horizon, which is how the HUD tells day from night without a
        // second call and how the test knows the day turned over.
        set_global("sun", static_cast<double>(sun_direction().y));
    }

private:
    /// Sends one bed towards `level`, in sixteenths, and returns the sixteenth it is now at.
    std::uint32_t bed(std::uint32_t handle, std::uint32_t was, float level) {
        const auto step =
            static_cast<std::uint32_t>(std::clamp(std::round(level * 16.0f), 0.0f, 16.0f));
        if (step != was) {
            set_loop_volume(ackee::Sound{handle}, static_cast<float>(step) / 16.0f);
        }
        return step;
    }
};
ACKEE_REGISTER(DayCycle);
