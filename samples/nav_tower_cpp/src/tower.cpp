// Phase 27 navigation sample in C++20: three agents chase a target through a two-storey
// building. The same components as samples/nav_tower_rust/src/lib.rs, number for number: the
// parity run compares the two, so every step below is the Rust one's arithmetic in the same
// order.
#include <ackee/ackee.hpp>

#include <optional>
#include <string>

namespace {

/// Seconds between re-paths, unless the target moved or the path went stale first.
constexpr float repath = 0.5f;
/// Metres the target may move from a path's goal before the path is found again.
constexpr float target_slack = 1.0f;
/// How close to a corner counts as reaching it.
constexpr float reached_distance = 0.05f;
/// Speed along a link (a climb, a ride, a drop), in metres a second.
constexpr float link_speed = 2.0f;
/// Seconds the target waits at a waypoint before moving on.
constexpr float target_dwell = 8.0f;

struct Step {
    ackee::Vec3 position;
    bool reached;
};

/// Moves `from` towards `to` by at most `step`, the same way in both languages.
Step step_towards(ackee::Vec3 from, ackee::Vec3 to, float step) {
    const ackee::Vec3 delta = to - from;
    const float distance = delta.length();
    if (distance <= step || distance <= reached_distance) {
        return {to, true};
    }
    return {from + delta * (step / distance), false};
}

} // namespace

/// Follows the target along the navigation of its agent type.
class Seeker : public ackee::Component {
    ACKEE_COMPONENT(Seeker)
public:
    ACKEE_PROPERTY(ackee::String, agent);
    ACKEE_PROPERTY(float, speed) = 3.0f;
    ACKEE_PROPERTY(ackee::String, report);
    ACKEE_PROPERTY(float, timer) = 0.0f;
    ACKEE_PROPERTY(std::int32_t, cursor) = 0;
    /// Where the target was when the path was found.
    ACKEE_PROPERTY(ackee::Vec3, aim);

    void on_tick(float dt) override {
        const auto kind = nav_agent(agent.get().view());
        if (!kind) {
            return;
        }
        const auto target_entity = find_entity("Target");
        if (!target_entity) {
            return;
        }
        const auto target = get_transform(*target_entity);
        if (!target) {
            return;
        }
        const ackee::Vec3 goal = target->translation;
        ackee::Transform transform = get_transform();
        const ackee::Vec3 here = transform.translation;

        timer = timer + dt;
        bool stale = true;
        if (path_) {
            stale = timer >= repath || (aim.get() - goal).length() > target_slack ||
                    nav_path_stale(*kind, *path_);
        }
        // Never re-path halfway along a link: finish the climb or the ride first.
        const bool on_link = path_ && cursor > 0 &&
                             path_->points[static_cast<std::size_t>(cursor - 1)].link.has_value();
        if (stale && !on_link) {
            path_ = nav_path(*kind, here, goal);
            aim = goal;
            cursor = 1;
            timer = 0.0f;
            count("repaths");
            if (path_ && path_->partial) {
                count("partial");
            }
        }
        if (!path_) {
            return;
        }
        const ackee::NavPath path = *path_;
        float budget = speed * dt;
        ackee::Vec3 position = here;
        while (static_cast<std::size_t>(cursor) < path.points.size() && budget > 0.0f) {
            const ackee::NavPoint& previous = path.points[static_cast<std::size_t>(cursor - 1)];
            const ackee::Vec3 next = path.points[static_cast<std::size_t>(cursor)].position;
            const float speed_scale = previous.link.has_value() ? link_speed / speed : 1.0f;
            const Step moved = step_towards(position, next, budget * speed_scale);
            budget -= (moved.position - position).length() / speed_scale;
            position = moved.position;
            if (!moved.reached) {
                break;
            }
            if (previous.link.has_value()) {
                count("links");
            }
            cursor = cursor + 1;
        }
        transform.translation = position;
        set_transform(transform);
    }

private:
    void count(const char* what) {
        const std::string name = std::string(report.get().view()) + "_" + what;
        set_global(name, global(name) + 1.0);
    }

    std::optional<ackee::NavPath> path_;
};
ACKEE_REGISTER(Seeker);

/// Glides between the waypoint entities `Waypoint1` to `Waypoint4`, waiting eight seconds at
/// each; Space
/// sends it on at once.
class Target : public ackee::Component {
    ACKEE_COMPONENT(Target)
public:
    ACKEE_PROPERTY(float, speed) = 5.0f;
    ACKEE_PROPERTY(std::int32_t, waypoint) = 1;
    ACKEE_PROPERTY(float, dwell) = 0.0f;

    void on_tick(float dt) override {
        const std::string name = "Waypoint" + std::to_string(waypoint.get());
        const auto point = find_entity(name);
        if (!point) {
            return;
        }
        const auto to = get_transform(*point);
        if (!to) {
            return;
        }
        ackee::Transform transform = get_transform();
        const Step moved = step_towards(transform.translation, to->translation, speed * dt);
        transform.translation = moved.position;
        set_transform(transform);
        if (moved.reached) {
            dwell = dwell + dt;
        }
        if (dwell >= target_dwell || action_pressed("Next")) {
            dwell = 0.0f;
            waypoint = waypoint % 4 + 1;
            set_global("target_moves", global("target_moves") + 1.0);
        }
    }
};
ACKEE_REGISTER(Target);

/// The lift car: waits at the bottom, rides up, waits at the top, rides down, eight seconds a
/// round, and keeps the `LiftLink` link on only while it stands at a floor.
class Lift : public ackee::Component {
    ACKEE_COMPONENT(Lift)
public:
    ACKEE_PROPERTY(float, clock) = 0.0f;
    ACKEE_PROPERTY(float, bottom) = 0.1f;
    ACKEE_PROPERTY(float, top) = 3.1f;
    ACKEE_PROPERTY(bool, enabled) = true;

    void on_tick(float dt) override {
        clock = clock + dt;
        if (clock >= 8.0f) {
            clock = clock - 8.0f;
        }
        const float t = clock;
        float height = 0.0f;
        bool standing = false;
        if (t < 2.0f) {
            height = bottom;
            standing = true;
        } else if (t < 4.0f) {
            height = bottom + (top - bottom) * ((t - 2.0f) / 2.0f);
        } else if (t < 6.0f) {
            height = top;
            standing = true;
        } else {
            height = top - (top - bottom) * ((t - 6.0f) / 2.0f);
        }
        ackee::Transform transform = get_transform();
        transform.translation.y = height;
        set_transform(transform);
        if (standing != enabled) {
            enabled = standing;
            if (const auto link = find_entity("LiftLink")) {
                nav_set_link_enabled(*link, standing);
            }
        }
    }
};
ACKEE_REGISTER(Lift);

/// The yard's door: O despawns it and rebuilds the navigation where it stood.
class Door : public ackee::Component {
    ACKEE_COMPONENT(Door)
public:
    ACKEE_PROPERTY(bool, open) = false;

    void on_tick(float) override {
        if (open || !action_pressed("Open")) {
            return;
        }
        open = true;
        const ackee::Vec3 at = get_transform().translation;
        const ackee::Vec3 reach{3.0f, 3.0f, 3.0f};
        nav_rebuild(at - reach, at + reach);
        despawn(entity());
        set_global("door_open", 1.0);
    }
};
ACKEE_REGISTER(Door);
