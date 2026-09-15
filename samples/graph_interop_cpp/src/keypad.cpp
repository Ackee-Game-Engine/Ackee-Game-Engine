// A code lock that graphs use: the door graph in samples/graph_interop_assets/graphs calls
// `check_code` when Enter is pressed and handles `code_accepted` and `code_rejected`; the
// keypad reads the door's `Progress` every frame. Same behaviour as Keypad in
// samples/graph_interop_rust/src/lib.rs.
#include <ackee/ackee.hpp>

#include <cstdint>

class Keypad : public ackee::Component {
    ACKEE_COMPONENT(Keypad)
public:
    // The code that unlocks it.
    ACKEE_PROPERTY(std::int32_t, code) = 4213;
    // Codes tried so far.
    ACKEE_PROPERTY(std::int32_t, attempts, ackee::read_only) = 0;
    ACKEE_PROPERTY(bool, unlocked, ackee::read_only) = false;
    // How far the door on this entity is open (0 to 1), read from its `Progress`.
    ACKEE_PROPERTY(float, door_progress, ackee::read_only) = 0.0f;

    // Tries a code: emits `code_accepted` and returns true for the right one while locked,
    // otherwise emits `code_rejected`.
    bool check_code(std::int32_t value) {
        attempts = attempts.get() + 1;
        set_global("keypad_attempts", static_cast<double>(attempts.get()));
        const bool accepted = !unlocked.get() && value == code.get();
        if (accepted) {
            unlocked = true;
            emit_event("code_accepted", attempts.get());
        } else {
            emit_event("code_rejected", attempts.get());
        }
        return accepted;
    }

    void on_tick(float) override {
        const auto result = call_function(entity(), "Door", "Progress");
        const auto progress = result ? result->as<float>() : std::nullopt;
        if (progress && *progress != door_progress.get()) {
            door_progress = *progress;
            set_global("door_progress", static_cast<double>(*progress));
        }
    }

    ACKEE_FUNCTIONS(
        ACKEE_FUNCTION(check_code, ackee::graph, ackee::params("code")))

    ACKEE_EVENTS(
        ACKEE_EVENT(code_accepted, ackee::param<std::int32_t>("attempts")),
        ACKEE_EVENT(code_rejected, ackee::param<std::int32_t>("attempts")))
};
ACKEE_REGISTER(Keypad);
