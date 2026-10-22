// The hero: runs and jumps as a 2D character, plays its clips, takes coins.
// Same behaviour as Hero in samples/platformer_rust/src/lib.rs.
#include <ackee/ackee.hpp>

#include <algorithm>
#include <cmath>

namespace {
constexpr float kRunSpeed = 6.0f;
constexpr float kJumpSpeed = 12.0f;
constexpr float kGravity = 22.0f;
constexpr float kFallLimit = -12.0f;
constexpr ackee::Vec3 kStart{3.0f, -3.4f, 0.0f};
constexpr std::uint32_t kCoinFirst = 48;
constexpr std::uint32_t kCoinLast = 50;
constexpr float kMapTop = 10.0f;
constexpr const char* kClips[] = {"idle", "walk", "jump"};
} // namespace

class Hero : public ackee::Component {
    ACKEE_COMPONENT(Hero)
public:
    ACKEE_PROPERTY(float, fall_speed) = 0.0f;
    ACKEE_PROPERTY(bool, grounded) = false;
    ACKEE_PROPERTY(bool, jump_held) = false;
    ACKEE_PROPERTY(std::int32_t, clip) = 0;
    ACKEE_PROPERTY(float, facing) = 0.0f;

    void on_fixed_tick(float step) override {
        const ackee::Entity me = entity();
        const float run = axis("MoveRight") * kRunSpeed;
        const bool jump = action_down("Jump");
        if (jump && !jump_held && grounded) {
            fall_speed = kJumpSpeed;
        }
        jump_held = jump;
        fall_speed -= kGravity * step;
        const ackee::Move2d moved = move_character_2d(me, {run * step, fall_speed * step});
        grounded = moved.grounded;
        if (grounded && fall_speed < 0.0f) {
            fall_speed = 0.0f;
        }

        const std::int32_t next = !grounded ? 2 : (std::abs(run) > 0.1f ? 1 : 0);
        if (next != clip) {
            clip = next;
            play_skeleton_2d(me, kClips[next]);
        }

        ackee::Transform transform = get_transform();
        if (std::abs(run) > 0.1f) {
            facing = run > 0.0f ? 1.0f : -1.0f;
        }
        if (facing != 0.0f) {
            transform.scale.x = facing;
        }
        if (transform.translation.y < kFallLimit) {
            transform.translation = kStart;
            fall_speed = 0.0f;
        }
        set_transform(transform);

        // A coin in the cell the hero's middle is in.
        if (const auto level = find_entity("Level")) {
            const ackee::Vec3 at = transform.translation;
            const auto x = static_cast<std::int32_t>(std::floor(at.x));
            const auto y = static_cast<std::int32_t>(std::floor(kMapTop - at.y));
            const auto t = tile(*level, "pickups", x, y);
            if (t && *t >= kCoinFirst && *t <= kCoinLast) {
                set_tile(*level, "pickups", x, y, std::nullopt);
                set_global("coins", global("coins") + 1.0);
            }
        }

        // The camera follows, inside the level.
        if (const auto camera = find_entity("Camera")) {
            const float x = std::clamp(transform.translation.x, 8.0f, 56.0f);
            set_transform(*camera, ackee::Transform::from_xyz(x, -2.0f, 10.0f));
        }
    }
};
ACKEE_REGISTER(Hero);
