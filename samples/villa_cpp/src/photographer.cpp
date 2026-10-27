// The camera: a slow dolly along the terrace, and a focus pull from the colonnade to the robot
// part way through it. Same behaviour as Photographer in samples/villa_rust/src/lib.rs.
//
// Both moves are functions of the elapsed time rather than accumulated, so a replay puts the
// camera in the same place with the same lens on every run.
#include <ackee/ackee.hpp>

#include <algorithm>
#include <numbers>

class Photographer : public ackee::Component {
    ACKEE_COMPONENT(Photographer)
public:
    // How long the whole move takes. After it the camera holds where it ended.
    ACKEE_PROPERTY(float, seconds) = 20.0f;
    // Where the lens starts and ends, in metres: the colonnade, then the robot.
    ACKEE_PROPERTY(float, from_focus) = 16.0f;
    ACKEE_PROPERTY(float, to_focus) = 5.0f;
    // When the pull starts and how long it takes, in seconds.
    ACKEE_PROPERTY(float, pull_start) = 6.0f;
    ACKEE_PROPERTY(float, pull_seconds) = 6.0f;
    // How far the camera travels along the terrace, in metres.
    ACKEE_PROPERTY(float, dolly) = 5.0f;
    // Where the camera was placed in the scene. The move is relative to it.
    ACKEE_PROPERTY(float, start_x) = 0.0f;
    ACKEE_PROPERTY(bool, started) = false;

    void on_tick(float) override {
        const float elapsed_seconds = static_cast<float>(elapsed());
        ackee::Transform camera = get_transform();
        if (!started.get()) {
            start_x = camera.translation.x;
            started = true;
        }
        const float travel = eased(elapsed_seconds / std::max(seconds.get(), 0.01f));
        camera.translation.x = start_x.get() - dolly.get() * travel;
        set_transform(camera.looking_at(ackee::Vec3{0.0f, 1.4f, -2.0f}, ackee::Vec3::up()));

        // The pull. The camera is the entity this component is on, so it focuses itself.
        const float focus = focus_at(elapsed_seconds);
        set_camera_focus(entity(), focus);
        // And a third of a stop open as the shot moves into the villa's shadow.
        set_camera_exposure_compensation(entity(), 0.33f * travel);
        set_global("focus", static_cast<double>(focus));

        // The graphics option (Phase 72f): P switches the pipeline between forward and
        // deferred (`render_pipeline`, ADR 0069), where the machine can draw deferred.
        if (key_pressed(ackee::Key::P) && graphics("render_pipeline_available_deferred") > 0.5f) {
            const bool deferred = graphics("render_pipeline") > 0.5f;
            set_graphics("render_pipeline", deferred ? 0.0f : 1.0f);
        }
    }

private:
    // Smoothstep: a pull that starts and ends at rest, which is what a focus puller's hand
    // does and what a linear ramp does not.
    static float eased(float t) {
        const float clamped = std::clamp(t, 0.0f, 1.0f);
        return clamped * clamped * (3.0f - 2.0f * clamped);
    }

    float focus_at(float elapsed_seconds) const {
        const float t = (elapsed_seconds - pull_start.get()) / std::max(pull_seconds.get(), 0.01f);
        return from_focus.get() + (to_focus.get() - from_focus.get()) * eased(t);
    }
};
ACKEE_REGISTER(Photographer);
