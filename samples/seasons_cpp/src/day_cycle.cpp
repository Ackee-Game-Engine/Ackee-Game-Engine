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
    /// The three loops, as their handles. Zero before they are started.
    ACKEE_PROPERTY(std::uint32_t, wind_loop) = 0;
    ACKEE_PROPERTY(std::uint32_t, rain_loop) = 0;
    ACKEE_PROPERTY(std::uint32_t, snow_loop) = 0;
    /// The volume each was last told to go to, in sixteenths. Quantized on purpose: a loop's
    /// volume change is a line in the game report, and a bed that followed the wind to the last
    /// bit would write one every tick and drown the report it is meant to be visible in.
    ACKEE_PROPERTY(std::uint32_t, wind_step) = 0;
    ACKEE_PROPERTY(std::uint32_t, rain_step) = 0;
    ACKEE_PROPERTY(std::uint32_t, snow_step) = 0;

    void on_tick(float) override {
        if (wind_loop == 0u) {
            // Started silent and faded up by the levels below, so that a run that opens clear
            // opens quiet rather than opening on a gale and correcting.
            // Each bed is a looping sound container on the ambience bus (ABI 1.27), which the
            // thunder ducks; an older engine plays the files as plain loops.
            const auto bed = [this](std::string_view name) {
                if (has_heard()) {
                    return play_container(std::string("sounds/") + std::string(name) + ".sound.ron", 0.0f).handle;
                }
                return play_loop(std::string("sounds/") + std::string(name) + ".wav", 0.0f).handle;
            };
            wind_loop = bed("wind_bed");
            rain_loop = bed("rain_bed");
            snow_loop = bed("snow_bed");
        }

        const auto state = weather();
        if (!state) {
            return;
        }
        // The beds. Wind is the steady speed against `full_wind`; the other two are the intensity
        // of what is falling, one each, so only one of them is ever up. Snow is very nearly silent
        // and its bed is recorded that way -- most of a blizzard is the wind, and the hiss under
        // it is what says it is snow and not a gale on a dry night.
        const float wind = std::clamp(state->wind_speed / std::max(full_wind.get(), 0.1f), 0.0f, 1.0f);
        const float falling = std::clamp(state->precipitation_intensity, 0.0f, 1.0f);
        const float rain = state->precipitation == ackee::Precipitation::Rain ? falling : 0.0f;
        const float snow = state->precipitation == ackee::Precipitation::Snow ? falling : 0.0f;
        wind_step = bed(wind_loop.get(), wind_step.get(), wind);
        rain_step = bed(rain_loop.get(), rain_step.get(), rain);
        snow_step = bed(snow_loop.get(), snow_step.get(), snow);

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
