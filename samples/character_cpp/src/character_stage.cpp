// Switches the character between its three clips and walks it around the studio. Same
// behaviour as CharacterStage in samples/character_rust/src/lib.rs.
#include "studio.hpp"

#include <algorithm>
#include <format>
#include <string>

class CharacterStage : public ackee::Component {
    ACKEE_COMPONENT(CharacterStage)
public:
    /// Metres from the middle of the studio to the path the character walks.
    ACKEE_PROPERTY(float, walk_radius) = 1.15f;
    ACKEE_PROPERTY(float, walk_speed) = studio::walk_speed;
    /// The pose being held, as an index into `studio::poses`.
    ACKEE_PROPERTY(std::uint32_t, pose) = 0;
    /// How far round the walking circle the character is, in degrees.
    ACKEE_PROPERTY(float, around) = 0.0f;
    /// Which way the character faces, in degrees; 0 is towards the front of the studio.
    ACKEE_PROPERTY(float, facing) = 0.0f;
    /// Where the character stands, as an offset from the middle of the studio.
    ACKEE_PROPERTY(ackee::Vec3, offset) = ackee::Vec3{};

    void on_begin_play() override {
        play_animation(entity(), studio::poses[pose % 3], 0.0f, true);
        set_status(status());
    }

    void on_tick(float dt) override {
        for (std::uint32_t index = 0; index < 3; ++index) {
            if (action_pressed(studio::poses[index]) && pose != index) {
                pose = index;
                play_animation(entity(), studio::poses[index], 0.25f, true);
                set_status(status());
            }
        }

        if (pose == studio::walk_pose) {
            // Far enough round the circle to cover walk_speed metres this frame, facing along
            // the way it is going: a quarter turn on from the radius it stands on.
            const float radius = std::max(walk_radius.get(), 0.05f);
            around = studio::wrap_turn(around + (walk_speed / radius) * studio::radians_to_degrees * dt);
            const float angle = around * studio::degrees_to_radians;
            offset = ackee::Vec3{std::sin(angle) * radius, 0.0f, std::cos(angle) * radius};
            facing = studio::wrap_turn(around + 270.0f);
        } else {
            // Walk back to the middle of the studio and turn to face the front again.
            const ackee::Vec3 here = offset.get();
            const float travelled = here.length();
            const float step = walk_speed * dt;
            offset = travelled <= step ? ackee::Vec3{} : here * ((travelled - step) / travelled);
            const float delta = studio::shortest_turn(facing);
            const float turn = std::min(studio::turn_speed * dt, std::abs(delta));
            facing = studio::wrap_turn(facing + turn * (delta < 0.0f ? -1.0f : 1.0f));
            if (offset.get() == ackee::Vec3{}) {
                around = 0.0f;
            }
        }
        ackee::Transform stage;
        stage.translation = offset.get();
        stage.rotation = ackee::Quat::from_rotation_y(facing * studio::degrees_to_radians);
        set_transform(stage);
    }

private:
    [[nodiscard]] std::string status() const {
        return std::format("{}  ·  1 idle  2 greet  3 walk  ·  A/D turn  W/S dolly  F portrait",
                           studio::poses[pose % 3]);
    }
};
ACKEE_REGISTER(CharacterStage);
