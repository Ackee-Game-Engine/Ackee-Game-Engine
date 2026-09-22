// Plays the synthesised facial performance on Ada's face. Same behaviour as Performance in
// samples/portrait_rust/src/lib.rs.
#include "portrait.hpp"

class Performance : public ackee::Component {
    ACKEE_COMPONENT(Performance)
public:
    ACKEE_PROPERTY(float, seconds) = portrait::performance_seconds;
    /// When it starts on its own, in seconds from the top of the scene.
    ACKEE_PROPERTY(float, start_at) = portrait::performance_start;
    /// How far into the performance it is; negative while nothing is playing.
    ACKEE_PROPERTY(float, at) = -1.0f;
    ACKEE_PROPERTY(bool, started) = false;

    void on_tick(float dt) override {
        if (!started && static_cast<float>(elapsed()) >= start_at) {
            started = true;
            play();
        }
        if (action_pressed("Speak")) {
            play();
        }
        if (action_pressed("Hush")) {
            stop_face(entity());
            at = -1.0f;
        }
        if (at >= 0.0f) {
            at = at + dt;
            if (at > seconds) {
                at = -1.0f;
            }
        }
        set_global("face", static_cast<double>(std::max(at.get(), 0.0f)));
        set_global("speaking", at >= 0.0f ? 1.0 : 0.0);
    }

private:
    void play() {
        play_face_performance(entity(), portrait::performance_clip, false);
        at = 0.0f;
    }
};
ACKEE_REGISTER(Performance);
