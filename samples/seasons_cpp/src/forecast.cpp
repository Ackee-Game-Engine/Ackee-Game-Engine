// The scripted weather: five presets at five times.
// Same behaviour as Forecast in samples/seasons_rust/src/lib.rs.
//
// ABI 1.15: set_weather_preset, weather, set_weather.
#include "seasons.hpp"

class Forecast : public ackee::Component {
    ACKEE_COMPONENT(Forecast)
public:
    /// Seconds since the scene opened.
    ACKEE_PROPERTY(float, elapsed) = 0.0f;
    /// How many of `seasons::forecast`'s steps have been applied.
    ACKEE_PROPERTY(std::uint32_t, step) = 0;
    /// Whether a strike rate is waiting for its preset to arrive, and when it is due.
    ACKEE_PROPERTY(bool, rate_due) = false;
    ACKEE_PROPERTY(float, rate_at) = 0.0f;
    ACKEE_PROPERTY(float, rate) = 0.0f;

    void on_tick(float dt) override {
        while (step < seasons::forecast.size() && elapsed >= seasons::forecast[step].at) {
            const seasons::Step& next = seasons::forecast[step];
            set_weather_preset(next.preset, next.over);
            if (next.rate > 0.0f) {
                rate = next.rate;
                rate_at = elapsed + next.over;
                rate_due = true;
            }
            set_global("forecast", static_cast<double>(step.get()));
            set_status(seasons::forecast_names[step]);
            step = step + 1u;
        }

        // The storm's raised strike rate, once the preset it belongs to has arrived. Setting the
        // weather sends every field towards what it is handed, so this is done at the end of the
        // transition rather than during it: the fields that are still walking would be snapped to
        // wherever they had got to.
        if (rate_due && elapsed >= rate_at) {
            rate_due = false;
            if (auto state = weather()) {
                state->lightning_rate = rate.get();
                set_weather(*state, 0.0f);
            }
        }
        elapsed += dt;
    }
};
ACKEE_REGISTER(Forecast);
