// A player: moves, turns and shoots with its owner's input.
// Same behaviour as Player in samples/net_arena_rust/src/lib.rs.
#include "arena.hpp"

#include <algorithm>
#include <vector>

class Player : public ackee::Component {
    ACKEE_COMPONENT(Player)
public:
    ACKEE_PROPERTY(float, move_speed) = 5.0f;
    // Degrees per second at full turn.
    ACKEE_PROPERTY(float, turn_speed) = 120.0f;
    ACKEE_PROPERTY(float, gravity) = 20.0f;
    ACKEE_PROPERTY(std::int32_t, damage) = 25;
    // Degrees left of -Z the player faces, in [-180, 180), replicated to about a fiftieth of a
    // degree.
    ACKEE_PROPERTY(float, yaw_degrees, ackee::replicated, ackee::quantize(-180.0, 180.0, 14)) = 0.0f;
    ACKEE_PROPERTY(float, vertical_speed, ackee::replicated) = 0.0f;
    ACKEE_PROPERTY(std::int32_t, health, ackee::replicated) = 100;
    ACKEE_PROPERTY(std::int32_t, score, ackee::replicated) = 0;
    ACKEE_PROPERTY(bool, dead, ackee::replicated, ackee::notify("on_dead")) = false;
    // Whether it walked this tick, for the animation other machines show.
    ACKEE_PROPERTY(bool, moving, ackee::replicated) = false;
    // Server: seconds until a dead player respawns, and where.
    ACKEE_PROPERTY(float, respawn_in) = 0.0f;
    ACKEE_PROPERTY(ackee::Vec3, home) = ackee::Vec3{};
    ACKEE_PROPERTY(float, home_yaw) = 0.0f;
    // Owning machine: seconds until the next shot.
    ACKEE_PROPERTY(float, cooldown) = 0.0f;
    // Server: shots judged, and how many hit a player.
    ACKEE_PROPERTY(std::int32_t, shots) = 0;
    ACKEE_PROPERTY(std::int32_t, hits) = 0;

    // Server RPC: a shot from `origin` along `direction`, judged where the shooter saw the
    // world. Hits hurt players and push crates.
    void fire(ackee::Vec3 origin, ackee::Vec3 direction) {
        const ackee::Entity me = entity();
        const auto transform = get_transform(me);
        if (!transform) {
            return;
        }
        // A shot from somewhere else, or from beyond the grave, is ignored.
        if (dead || (origin - transform->translation).length() > 2.0f || direction.length() < 0.5f) {
            return;
        }
        const ackee::Vec3 aim = direction.normalized();
        shots += 1;
        set_global("shots", global("shots") + 1.0);
        // The shot's sound, from the muzzle: a container's voice, occluded by the arena's walls
        // and ducking the ambience (Phase 40; the project's `[audio]`).
        play_container_at("sounds/shot.sound.ron", origin, 1.0f);
        const ackee::LayerMask mask = layer_mask({"arena", "crate", "player"});
        const auto hit = raycast_layers(origin, aim, 60.0f, me, mask);
        if (!hit) {
            return;
        }
        if (get_field(hit->entity, "Player", "health")) {
            const auto killed = call_function(hit->entity, "Player", "take_damage", damage.get(), aim);
            hits += 1;
            set_global("hits", global("hits") + 1.0);
            if (killed && killed->as<bool>().value_or(false)) {
                score += 1;
                set_global("kills", global("kills") + 1.0);
            }
        } else {
            apply_impulse_at_point(hit->entity, aim * 25.0f, hit->point);
        }
    }

    // Server: takes a hit. Returns whether it killed.
    bool take_damage(std::int32_t amount, ackee::Vec3 direction) {
        if (dead) {
            return false;
        }
        health = health.get() - amount;
        if (health > 0) {
            return false;
        }
        health = 0;
        dead = true;
        respawn_in = 3.0f;
        rpc(&Player::die, direction);
        return true;
    }

    // Multicast RPC: the body goes limp and is thrown along `direction`, on every machine.
    void die(ackee::Vec3 direction) {
        const ackee::Entity me = entity();
        const auto body = first_child(me);
        if (!body) {
            return;
        }
        ragdoll_set_mode(*body, ackee::RagdollMode::Dynamic, 0.1f);
        const auto bone = ragdoll_bone_index(*body, "spine");
        const auto transform = get_transform(me);
        if (bone && transform) {
            ragdoll_apply_impulse(*body, *bone, direction * 30.0f, transform->translation);
        }
    }

    // RepNotify of `dead` (and called by the server itself): back on its feet on respawn.
    void on_dead() {
        if (dead) {
            return;
        }
        if (const auto body = first_child(entity())) {
            ragdoll_set_mode(*body, ackee::RagdollMode::Kinematic, 0.0f);
        }
    }

    void on_begin_play() override {
        const ackee::Entity me = entity();
        if (!net_has_authority(me)) {
            return;
        }
        // Face the middle from where the game mode put us, and come back here on respawn.
        ackee::Transform transform = get_transform();
        home = transform.translation;
        home_yaw = std::atan2(transform.translation.x, transform.translation.z) * arena::DEGREES_PER_RADIAN;
        yaw_degrees = home_yaw.get();
        transform.rotation = arena::yaw_rotation(yaw_degrees);
        set_transform(transform);
    }

    void on_fixed_tick(float step) override {
        const ackee::Entity me = entity();
        const bool authority = net_has_authority(me);
        const bool local = net_is_locally_controlled(me);
        // Other players on a client are shown where the server had them.
        if (!authority && !local) {
            return;
        }
        if (dead) {
            if (authority) {
                respawn_in = respawn_in.get() - step;
                if (respawn_in <= 0.0f) {
                    respawn();
                }
            }
            return;
        }

        yaw_degrees = arena::wrap_degrees(yaw_degrees.get() - axis("Turn") * turn_speed * step);
        const ackee::Vec3 ahead = arena::forward(yaw_degrees);
        const ackee::Vec3 right{-ahead.z, 0.0f, ahead.x};
        ackee::Vec3 direction = ahead * axis("MoveY") + right * axis("MoveX");
        if (direction.length() > 1.0f) {
            direction = direction.normalized();
        }
        // Walk, then fall, as two moves: a single move angled into the floor sometimes loses
        // its horizontal part against the ground.
        if (!(direction == ackee::Vec3{})) {
            move_character(direction * (move_speed * step), step);
        }
        vertical_speed = vertical_speed.get() - gravity * step;
        if (const auto movement = move_character(ackee::Vec3::up() * (vertical_speed * step), step);
            movement && movement->grounded && vertical_speed < 0.0f) {
            vertical_speed = -1.0f;
        }
        moving = direction.length() > 0.1f;
        ackee::Transform transform = get_transform();
        transform.rotation = arena::yaw_rotation(yaw_degrees);
        set_transform(transform);

        // The owner shoots; the server judges the shot.
        cooldown = std::max(cooldown.get() - step, 0.0f);
        if (local && cooldown <= 0.0f && action_pressed("Fire")) {
            cooldown = 0.25f;
            const ackee::Vec3 eye = get_transform().translation + ackee::Vec3::up() * 0.6f;
            rpc(&Player::fire, eye, ahead);
        }

        // The server hands out pickups.
        if (authority) {
            const ackee::Vec3 position = get_transform().translation;
            for (const std::string_view name : arena::PICKUPS) {
                const auto pickup = find_entity(name);
                if (!pickup) {
                    continue;
                }
                const auto at = get_transform(*pickup);
                if (!at) {
                    continue;
                }
                const ackee::Vec3 flat{at->translation.x - position.x, 0.0f, at->translation.z - position.z};
                if (flat.length() < 1.2f) {
                    const auto taken = call_function(*pickup, "Pickup", "take");
                    if (taken && taken->as<bool>().value_or(false)) {
                        score += 1;
                        health = std::min(health.get() + 25, 100);
                    }
                }
            }
        }
    }

    void on_tick(float) override {
        const ackee::Entity me = entity();
        if (!dead) {
            if (const auto body = first_child(me)) {
                play_animation(*body, moving ? "Walk" : "Idle", 0.2f, true);
            }
        }
        if (net_is_locally_controlled(me)) {
            const ackee::Vec3 position = get_transform().translation;
            set_global("has_view", 1.0);
            set_global("view_x", static_cast<double>(position.x));
            set_global("view_y", static_cast<double>(position.y));
            set_global("view_z", static_cast<double>(position.z));
            set_global("view_yaw", static_cast<double>(yaw_degrees.get()));
            set_global("my_health", static_cast<double>(health.get()));
            set_global("my_score", static_cast<double>(score.get()));
        }
    }

    void on_client_disconnected(std::uint32_t client) override {
        const ackee::Entity me = entity();
        if (net_has_authority(me) && net_owner(me) == client) {
            despawn(me);
        }
    }

    ACKEE_FUNCTIONS(
        ACKEE_RPC(fire, ackee::server, ackee::reliable, ackee::params("origin", "direction")),
        ACKEE_FUNCTION(take_damage, ackee::params("amount", "direction")),
        ACKEE_RPC(die, ackee::multicast, ackee::reliable, ackee::params("direction")),
        ACKEE_FUNCTION(on_dead))

private:
    // The robot body under the player.
    [[nodiscard]] std::optional<ackee::Entity> first_child(ackee::Entity e) const {
        const std::vector<ackee::Entity> children = children_of(e);
        if (children.empty()) {
            return std::nullopt;
        }
        return children.front();
    }

    void respawn() {
        health = 100;
        dead = false;
        vertical_speed = 0.0f;
        yaw_degrees = home_yaw.get();
        ackee::Transform transform;
        transform.translation = home;
        transform.rotation = arena::yaw_rotation(yaw_degrees);
        set_transform(entity(), transform);
        on_dead();
    }
};
ACKEE_REGISTER(Player);
