// Phase 46 vehicle sample in C++20: a buggy on the island. The same components as
// samples/buggy_rust, number for number; the driving itself is the engine's vehicle.

#include <ackee/ackee.hpp>

#include <algorithm>
#include <cstdint>
#include <string>

namespace {

// Seconds off the ground that make the next touch a landing.
constexpr float airborne_seconds = 0.25f;
// How each sound is heard: from a couple of metres to most of a valley.
constexpr float near_distance = 2.0f;
constexpr float far_distance = 80.0f;

ackee::Spatial spatial(bool looping) {
    ackee::Spatial result = ackee::Spatial::range(near_distance, far_distance);
    result.looping = looping;
    return result;
}

} // namespace

/// Drives the buggy and gives it its wheels and sounds.
class Buggy : public ackee::Component {
    ACKEE_COMPONENT(Buggy)
public:
    ACKEE_PROPERTY(float, air) = 0.0f;
    ACKEE_PROPERTY(bool, started) = false;
    // The gear last tick, for the backfire at a change.
    ACKEE_PROPERTY(std::int32_t, gear) = 0;

    void on_fixed_tick(float) override {
        ackee::VehicleInput input;
        input.throttle = axis("Throttle");
        input.brake = 0.0f;
        input.steer = axis("Steer");
        input.handbrake = action_down("Handbrake");
        set_vehicle_input(entity(), input);
    }

    void on_tick(float dt) override {
        const ackee::Entity me = entity();
        const auto state = vehicle_state(me);
        if (!state) {
            return;
        }
        const ackee::Vec3 at = get_transform().translation;
        if (!started) {
            started = true;
            engine_ = play_synth_at("engine.synth.ron", at, 0.8f).value_or(ackee::SynthHandle{});
            gear = state->gear;
            rolling_ = play_sound_at("sounds/tyres_roll.flac", at, 0.0f, spatial(true));
            skid_ = play_sound_at("sounds/tyres_skid.flac", at, 0.0f, spatial(true));
            attach_sound(rolling_, me);
            attach_sound(skid_, me);
        }

        // The wheels, where the physics put them.
        std::uint32_t sliding = 0;
        for (std::uint32_t index = 0; index < state->wheel_count; ++index) {
            const auto wheel = vehicle_wheel(me, index);
            if (!wheel) {
                continue;
            }
            if (wheel->sliding && wheel->contact) {
                ++sliding;
            }
            if (const auto body = find_entity("Wheel" + std::to_string(index))) {
                const ackee::Vec3 scale = get_transform(*body).value_or(ackee::Transform{}).scale;
                ackee::Transform placed;
                placed.translation = wheel->position;
                placed.rotation = wheel->rotation;
                placed.scale = scale;
                set_transform(*body, placed);
            }
        }

        // The engine, synthesized from the revs and the throttle where the buggy is, with a
        // backfire when the gear changes; the tyres with the speed while on the ground, and a
        // skid while any slides.
        set_synth_position(engine_, at);
        set_synth_parameter(engine_, "rpm", state->rpm);
        set_synth_parameter(engine_, "throttle", std::abs(axis("Throttle")));
        if (state->gear != gear) {
            gear = state->gear;
            fire_synth_trigger(engine_, "backfire");
            set_global("backfires", global("backfires") + 1.0);
        }
        const bool grounded = state->wheels_on_ground > 0;
        const float roll = grounded ? std::min(std::abs(state->speed) / 25.0f, 1.0f) * 0.6f : 0.0f;
        set_loop_volume(rolling_, roll);
        const float skid = static_cast<float>(sliding) / static_cast<float>(std::max(state->wheel_count, 1u));
        set_loop_volume(skid_, skid * 0.8f);

        // A landing: back on its wheels after long enough in the air.
        if (state->wheels_on_ground == 0) {
            air = air + dt;
            set_global("airborne", global("airborne") + 1.0);
        } else {
            if (air >= airborne_seconds) {
                const float thump = std::min(air * 0.8f, 1.0f);
                play_sound_at("sounds/land.flac", at, thump, spatial(false));
                set_global("landings", global("landings") + 1.0);
            }
            air = 0.0f;
        }
        if (sliding > 0) {
            set_global("skidding", global("skidding") + 1.0);
        }
        const double top = static_cast<double>(std::abs(state->speed));
        if (top > global("top_speed")) {
            set_global("top_speed", top);
        }
        set_global("gear", static_cast<double>(state->gear));
    }

private:
    ackee::SynthHandle engine_{};
    ackee::Sound rolling_{};
    ackee::Sound skid_{};
};
ACKEE_REGISTER(Buggy);

/// Follows the buggy from behind and above.
class ChaseCamera : public ackee::Component {
    ACKEE_COMPONENT(ChaseCamera)
public:
    void on_tick(float) override {
        const auto buggy = find_entity("Buggy");
        if (!buggy) {
            return;
        }
        const auto target = get_transform(*buggy);
        if (!target) {
            return;
        }
        const ackee::Vec3 behind = target->rotation.rotate(ackee::Vec3{0.0f, 0.0f, 9.0f});
        ackee::Transform camera = get_transform();
        camera.translation = target->translation + ackee::Vec3{behind.x, 3.5f, behind.z};
        set_transform(camera.looking_at(target->translation + ackee::Vec3{0.0f, 1.0f, 0.0f}, ackee::Vec3::up()));
    }
};
ACKEE_REGISTER(ChaseCamera);
