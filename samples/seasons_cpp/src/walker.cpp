// Isla, walking the loop, with a footstep in the voice of whatever is underfoot.
// Same behaviour as Walker in samples/seasons_rust/src/lib.rs.
//
// ABI 1.15 and older: terrain_layer_at, animation_event_fired, play_sound, weather; ABI 1.22's
// sound_play_at puts the footstep at her feet (Phase 40b's occlusion acts on it).
#include "seasons.hpp"

#include <cmath>
#include <string>
#include <utility>

class Walker : public ackee::Component {
    ACKEE_COMPONENT(Walker)
public:
    ACKEE_PROPERTY(float, speed) = 1.9f;
    /// Which leg of `seasons::walk` she is on, and how far along it she has come.
    ACKEE_PROPERTY(std::uint32_t, leg) = 0;
    ACKEE_PROPERTY(float, along) = 0.0f;
    /// Footsteps heard since the scene opened.
    ACKEE_PROPERTY(std::uint32_t, steps) = 0;

    void on_tick(float dt) override {
        along += speed * dt;
        // Round the loop, one leg at a time. A `while` rather than an `if`, so a long frame
        // cannot leave her half a leg behind.
        std::size_t index = leg;
        float length = seasons::leg_length(index);
        while (along >= length) {
            along -= length;
            index = (index + 1) % seasons::walk.size();
            length = seasons::leg_length(index);
        }
        leg = static_cast<std::uint32_t>(index);

        const auto& from = seasons::walk[index];
        const auto& to = seasons::walk[(index + 1) % seasons::walk.size()];
        const float t = along / length;
        const float x = from[0] + (to[0] - from[0]) * t;
        const float z = from[1] + (to[1] - from[1]) * t;

        ackee::Transform placed = get_transform();
        placed.translation = ackee::Vec3{x, ground(x, z), z};
        // Facing, out of an arctangent rather than a quaternion turning a vector: the two SDKs do
        // not agree on that arithmetic to the bit, and this goes into the cloth solver.
        const float dx = to[0] - from[0];
        const float dz = to[1] - from[1];
        if (dx * dx + dz * dz > 1e-6f) {
            placed.rotation = ackee::Quat::from_rotation_y(std::atan2(-dx, -dz));
        }
        set_transform(placed);

        set_animation_parameter(entity(), "speed", speed.get());
        set_animation_parameter(entity(), "moving", true);

        // Every notify the graph fired in its last evaluation, offered once.
        if (animation_event_fired(entity(), "Footstep")) {
            steps = steps + 1u;
            const auto [sound, index_of] = underfoot(x, z);
            // At her feet, heard from the camera: behind the hut, its walls muffle the step.
            if (has_spatial_sound()) {
                const auto spatial = ackee::Spatial::range(seasons::footstep_near, seasons::footstep_far);
                play_sound_at(sound, placed.translation, 0.7f, spatial);
            } else {
                play_sound(sound, 0.7f);
            }
            set_global("surface", static_cast<double>(index_of));
            set_global("steps", static_cast<double>(steps.get()));
        }
    }

private:
    /// How high she stands at a point: the pier's deck out on the planks, the heightfield
    /// everywhere else, and a short ramp between the two at the landward end so that stepping
    /// onto the pier is a step rather than a jump.
    [[nodiscard]] float ground(float x, float z) const {
        const float terrain = terrain_height_at(x, z).value_or(seasons::pier_deck);
        if (!seasons::on_pier(x, z)) {
            return terrain;
        }
        float up = (z - seasons::pier_from) / seasons::pier_ramp;
        up = up < 0.0f ? 0.0f : (up > 1.0f ? 1.0f : up);
        return terrain + (seasons::pier_deck - terrain) * (up * up * (3.0f - 2.0f * up));
    }

    /// What her foot is on, as a sound and as the index the HUD names it by.
    ///
    /// Snow first, because snow lies on top of everything else; then the pier, which is a surface
    /// the terrain knows nothing about; then whatever the splat map says.
    [[nodiscard]] std::pair<std::string, std::uint32_t> underfoot(float x, float z) const {
        const auto state = weather();
        const float snow = state ? state->snow_cover : 0.0f;
        if (snow > seasons::snow_underfoot) {
            return {"sounds/step_snow.wav", 3u};
        }
        if (seasons::on_pier(x, z)) {
            return {"sounds/step_wood.wav", 2u};
        }
        if (const auto layer = terrain_layer_at(x, z); layer && layer->name == "sand") {
            return {"sounds/step_sand.wav", 0u};
        }
        // Grass and rock both brush; there is no rock anywhere on this walk, and a third
        // recording for ground she never crosses would be a third recording nobody hears.
        return {"sounds/step_grass.wav", 1u};
    }
};
ACKEE_REGISTER(Walker);
