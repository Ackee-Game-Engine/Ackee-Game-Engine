// Phase 87a state-graph sample in C++20: the sentry's machine written by hand, the same as
// samples/sentry_rust number for number. samples/sentry_graph runs it as a state graph
// (sentry_assets/ai/sentry.states.ron) on the engine's runner, whose step this follows exactly:
// enter the entry state on the first step and do nothing else; then count the step, take an
// event's transition, else a condition's or a timer's, else the utility's choice on its
// schedule, else the state's tick on its schedule.

#include <ackee/ackee.hpp>

#include <algorithm>
#include <cmath>
#include <cstdint>

namespace {

// The states, as the `state` global numbers them.
constexpr std::int32_t idle = 0;
constexpr std::int32_t patrol = 1;
constexpr std::int32_t alert = 2;
constexpr std::int32_t rest = 3;

// How far floating-point steps may fall short of an `after` and still reach it (the runner's).
constexpr double clock_slack = 1e-6;
// How much better another state must score to be moved to.
constexpr float margin = 0.25f;

// Whole steps in `seconds`, at least one: a schedule as the runner counts it.
std::int32_t steps(double seconds, float step) {
    return std::max(static_cast<std::int32_t>(std::round(seconds / static_cast<double>(step))), 1);
}

// Whether `steps` in a state have reached `seconds`.
bool reached(std::int32_t steps, float step, double seconds) {
    return static_cast<double>(steps) * static_cast<double>(step) + clock_slack >= seconds;
}

} // namespace

/// The sentry: idles, patrols, rests and is alerted, keeping its numbers in globals.
class Sentry : public ackee::Component {
    ACKEE_COMPONENT(Sentry)
public:
    ACKEE_PROPERTY(bool, started) = false;
    ACKEE_PROPERTY(std::int32_t, state) = 0;
    ACKEE_PROPERTY(std::int32_t, in_state) = 0;

    void on_fixed_tick(float step) override {
        if (!started) {
            started = true;
            enter(idle);
            return;
        }
        in_state = in_state + 1;
        // The event: a ping alerts it from any other state.
        bool changed = false;
        if (action_pressed("Ping") && state != alert) {
            enter(alert);
            changed = true;
        }
        // Conditions and timers, by falling priority.
        if (!changed) {
            std::int32_t to = -1;
            if (state == alert && global("stamina") < 25.0) {
                to = rest;
            } else if (state == idle && reached(in_state, step, 0.5)) {
                to = patrol;
            } else if (state == alert && reached(in_state, step, 1.0)) {
                to = patrol;
            }
            if (to >= 0) {
                enter(to);
                changed = true;
            }
        }
        // Utility between the scored states, every half second.
        if (!changed && (state == patrol || state == rest) && in_state % steps(0.5, step) == 0) {
            const double stamina = global("stamina");
            const float patrol_score = static_cast<float>(stamina / 100.0);
            const float rest_score = static_cast<float>((100.0 - stamina) / 100.0);
            const bool resting_wins = rest_score > patrol_score;
            const std::int32_t best = resting_wins ? rest : patrol;
            const float best_score = resting_wins ? rest_score : patrol_score;
            const float mine = state == patrol ? patrol_score : rest_score;
            if (best != state && best_score > mine + margin) {
                enter(best);
                changed = true;
            }
        }
        // The state's own tick.
        if (!changed) {
            if (state == patrol && in_state % steps(0.25, step) == 0) {
                add("stamina", -10.0);
                add("x", 0.5);
                add("patrols", 1.0);
            } else if (state == rest && in_state % steps(0.5, step) == 0) {
                add("stamina", 20.0);
            }
        }
    }

private:
    void add(const char* name, double amount) { set_global(name, global(name) + amount); }

    // Enters a state: what the graph's enter functions do.
    void enter(std::int32_t to) {
        state = to;
        in_state = 0;
        set_global("state", static_cast<double>(to));
        add("changes", 1.0);
        if (to == alert) {
            add("alerts", 1.0);
        } else if (to == rest) {
            add("rests", 1.0);
        }
    }
};
ACKEE_REGISTER(Sentry);
