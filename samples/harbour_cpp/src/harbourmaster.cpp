// Calls the storm in and keeps the log: the sea at the mouth, its peak, and where the dinghy
// has been pushed to. Same behaviour as Harbourmaster in samples/harbour_rust/src/lib.rs.
#include "harbour.hpp"

class Harbourmaster : public ackee::Component {
    ACKEE_COMPONENT(Harbourmaster)
public:
    ACKEE_PROPERTY(std::uint32_t, ticks) = 0;

    void on_tick(float /*dt*/) override {
        ticks = ticks.get() + 1;
        if (ticks.get() == harbour::storm_tick && set_weather_preset("storm", harbour::storm_seconds)) {
            set_global("storm", 1.0);
        }
        if (const auto sea = water_height_at(harbour::mouth)) {
            set_global("sea", static_cast<double>(*sea));
            if (static_cast<double>(*sea) > global("peak")) {
                set_global("peak", static_cast<double>(*sea));
            }
        }
        if (const auto dinghy = find_entity("Dinghy")) {
            if (const auto at = get_transform(*dinghy)) {
                set_global("dinghy_z", static_cast<double>(at->translation.z));
            }
        }
    }
};
ACKEE_REGISTER(Harbourmaster);
