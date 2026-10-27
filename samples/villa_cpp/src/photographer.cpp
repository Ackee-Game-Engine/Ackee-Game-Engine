// The camera: a focus pull from the table in the foreground to the portico, then a move up the
// steps, between the middle columns and through the door into the passage. Same behaviour as
// Photographer in samples/villa_rust/src/lib.rs, step for step.
//
// Both moves are functions of the elapsed time rather than accumulated, so a replay puts the
// camera in the same place with the same lens on every run. The move is a quadratic curve from
// where the camera was placed, through `via` to `to`, eased at both ends.
#include <ackee/ackee.hpp>

#include <algorithm>

class Photographer : public ackee::Component {
    ACKEE_COMPONENT(Photographer)
public:
    // How long the move takes, and when it starts. After it the camera holds where it ended.
    ACKEE_PROPERTY(float, seconds) = 10.0f;
    ACKEE_PROPERTY(float, dolly_start) = 8.0f;
    // The point the move bends through, and where it ends, in metres.
    ACKEE_PROPERTY(float, via_x) = 0.6f;
    ACKEE_PROPERTY(float, via_y) = 2.6f;
    ACKEE_PROPERTY(float, via_z) = 7.0f;
    ACKEE_PROPERTY(float, to_x) = 0.3f;
    ACKEE_PROPERTY(float, to_y) = 1.65f;
    ACKEE_PROPERTY(float, to_z) = -5.5f;
    // What the camera looks at when the move starts, and when it ends.
    ACKEE_PROPERTY(float, look_x) = 0.0f;
    ACKEE_PROPERTY(float, look_y) = 2.4f;
    ACKEE_PROPERTY(float, look_z) = 0.0f;
    ACKEE_PROPERTY(float, look_to_x) = 0.0f;
    ACKEE_PROPERTY(float, look_to_y) = 2.2f;
    ACKEE_PROPERTY(float, look_to_z) = -16.0f;
    // Where the lens starts and ends, in metres: the table, then the portico.
    ACKEE_PROPERTY(float, from_focus) = 4.0f;
    ACKEE_PROPERTY(float, to_focus) = 17.0f;
    // When the pull starts and how long it takes, in seconds.
    ACKEE_PROPERTY(float, pull_start) = 5.0f;
    ACKEE_PROPERTY(float, pull_seconds) = 6.0f;
    // Where the camera was placed in the scene, which is where the move starts.
    ACKEE_PROPERTY(float, start_x) = 0.0f;
    ACKEE_PROPERTY(float, start_y) = 0.0f;
    ACKEE_PROPERTY(float, start_z) = 0.0f;
    ACKEE_PROPERTY(bool, started) = false;

    void on_tick(float) override {
        const float elapsed_seconds = static_cast<float>(elapsed());
        ackee::Transform camera = get_transform();
        if (!started.get()) {
            start_x = camera.translation.x;
            start_y = camera.translation.y;
            start_z = camera.translation.z;
            started = true;
        }
        // The move, as a quadratic curve through `via`, eased so the first and last frames of
        // it are not moving.
        const float s = eased((elapsed_seconds - dolly_start.get()) / std::max(seconds.get(), 0.01f));
        const float u = 1.0f - s;
        const float w0 = u * u;
        const float w1 = 2.0f * u * s;
        const float w2 = s * s;
        camera.translation = ackee::Vec3{
            start_x.get() * w0 + via_x.get() * w1 + to_x.get() * w2,
            start_y.get() * w0 + via_y.get() * w1 + to_y.get() * w2,
            start_z.get() * w0 + via_z.get() * w1 + to_z.get() * w2,
        };
        const ackee::Vec3 look{
            look_x.get() + (look_to_x.get() - look_x.get()) * s,
            look_y.get() + (look_to_y.get() - look_y.get()) * s,
            look_z.get() + (look_to_z.get() - look_z.get()) * s,
        };
        set_transform(camera.looking_at(look, ackee::Vec3::up()));

        // The pull. The camera is the entity this component is on, so it focuses itself.
        const float focus = focus_at(elapsed_seconds);
        set_camera_focus(entity(), focus);
        // And a third of a stop open as the shot moves into the villa's shadow.
        set_camera_exposure_compensation(entity(), 0.33f * s);
        set_global("focus", static_cast<double>(focus));
        set_global("dolly", static_cast<double>(s));

        // The graphics option (Phase 72f): P switches the pipeline between forward and
        // deferred (`render_pipeline`, ADR 0069), where the machine can draw deferred.
        if (key_pressed(ackee::Key::P) && graphics("render_pipeline_available_deferred") > 0.5f) {
            const bool deferred = graphics("render_pipeline") > 0.5f;
            set_graphics("render_pipeline", deferred ? 0.0f : 1.0f);
        }
    }

private:
    // Smoothstep: a move that starts and ends at rest, which is what a focus puller's hand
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
