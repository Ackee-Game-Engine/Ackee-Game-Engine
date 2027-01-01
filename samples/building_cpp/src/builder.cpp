// The building sample (ABI 1.64) in C++: building tools for players, and sharing what they make.
// The same as samples/building_rust/src/lib.rs, which says what each part is for.
#include <ackee/ackee.hpp>

#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <format>
#include <numbers>
#include <optional>
#include <span>
#include <string_view>
#include <utility>
#include <vector>

namespace {

// Metres between the places the course is kept as.
constexpr float spacing = 0.5f;
constexpr std::size_t gates = 4;
constexpr std::string_view rules_file = "course.rules.ron";
// Where the course is built again.
constexpr ackee::Vec3 again{36.0f, 0.0f, 0.0f};

// The ray of a click on the ground there.
std::pair<ackee::Vec3, ackee::Vec3> click(float x, float z) {
    return {ackee::Vec3{x, 20.0f, z}, ackee::Vec3{0.0f, -1.0f, 0.0f}};
}

ackee::Transform at_place(ackee::Vec3 place) {
    ackee::Transform transform;
    transform.translation = place;
    return transform;
}

}  // namespace

// How many gates were passed, and rounds made.
struct Passes {
    std::uint32_t passes = 0;
    std::uint32_t rounds = 0;
};
ACKEE_RESOURCE(Passes, passes, rounds);

class Builder : public ackee::Component {
    ACKEE_COMPONENT(Builder)
public:
    void on_fixed_tick(float) override {
        if (!has_building()) {
            return;
        }
        // What is put down has its collider after the next step.
        switch (ticks_) {
            case 1:
                runner_ = find_entity("Runner");
                draw();
                break;
            case 2: blocks(); break;
            case 4: taken(); break;
            case 5: end_ = {-8.0f, 0.0f, 5.0f}; break;
            case 14: stones(); break;
            case 20: share(); break;
            default: break;
        }
        // One a tick: what was put down has its snap points from the next on.
        if (ticks_ >= 6 && ticks_ < 14) {
            constexpr std::array<std::uint32_t, 8> kinds{0, 1, 1, 1, 2, 1, 1, 1};
            fence(kinds[ticks_ - 6]);
        }
        if (runner_ && !course_.empty()) {
            // Half a metre each tick: 30 metres a second.
            const ackee::Vec3 at = course_[ticks_ % course_.size()];
            set_transform(*runner_, at_place(at + ackee::Vec3{0.0f, 0.5f, 0.0f}));
            if (const auto progress = gate_progress(*runner_)) {
                set_global("rounds", static_cast<double>(progress->rounds));
                set_global("best", static_cast<double>(progress->best_round.value_or(0.0f)));
            }
        }
        if (const Passes* passes = resource<Passes>()) {
            set_global("passes", static_cast<double>(passes->passes));
            set_global("rounds_heard", static_cast<double>(passes->rounds));
        }
        ++ticks_;
    }

private:
    void draw() {
        constexpr std::array<ackee::Vec3, 5> corners{{{-12.0f, 0.0f, -10.0f},
                                                     {10.0f, 0.0f, -11.0f},
                                                     {13.0f, 0.0f, 8.0f},
                                                     {0.0f, 0.0f, 12.0f},
                                                     {-14.0f, 0.0f, 7.0f}}};
        course_ = curve_sample(corners, spacing, true);
        const std::size_t all = course_.size();
        for (std::size_t order = 0; order < gates; ++order) {
            const std::size_t at = order * all / gates + 8;
            const ackee::Vec3 here = course_[at % all];
            const ackee::Vec3 next = course_[(at + 1) % all];
            const auto [from, way] = click(here.x, here.z);
            // Across the course, to the nearest five degrees.
            ackee::PlaceRules rules;
            rules.yaw = std::atan2(here.x - next.x, here.z - next.z);
            rules.yaw_step = std::numbers::pi_v<float> / 36.0f;
            const auto place = place_cast(from, way, rules);
            if (!place) {
                continue;
            }
            const ackee::Entity gate = spawn_prefab("prefabs/gate.ron", place->transform);
            ackee::GateProfile profile;
            profile.half_extents = {3.0f, 2.0f, 0.25f};
            profile.order = static_cast<std::uint32_t>(order);
            profile.one_way = true;
            gate_set(gate, profile);
            parts_.push_back(gate);
        }
    }

    void blocks() {
        ackee::PlaceRules rules;
        rules.grid = {1.0f, 0.0f, 1.0f};
        rules.half_extents = {0.5f, 0.5f, 0.5f};
        rules.yaw = 0.2f;
        rules.yaw_step = std::numbers::pi_v<float> / 2.0f;
        for (int i = 0; i < 5; ++i) {
            const auto [from, way] = click(-3.9f + static_cast<float>(i) * 1.1f, -2.2f);
            const auto place = place_cast(from, way, rules);
            if (place && place->allowed()) {
                parts_.push_back(spawn_prefab("prefabs/block.ron", place->transform));
            }
        }
    }

    // The next piece of fence: the first where it is clicked, each other at the end of the one
    // before, three straight on (kind 1), one round a corner (kind 2), and three more.
    void fence(std::uint32_t kind) {
        const auto [from, way] = click(end_.x + 0.2f, end_.z - 0.1f);
        ackee::PlaceRules rules;
        rules.snap_radius = kind == 0 ? 0.0f : 0.5f;
        rules.snap_kinds = kind;
        const auto place = place_cast(from, way, rules);
        if (!place) {
            return;
        }
        const ackee::Transform& at = place->transform;
        end_ = at.translation + at.rotation.rotate({0.0f, 0.0f, -2.0f});
        joined_ += place->snapped ? 1u : 0u;
        parts_.push_back(spawn_prefab("prefabs/fence.ron", at));
        set_global("joined", static_cast<double>(joined_));
    }

    void stones() {
        const ackee::Vec3 middle{5.0f, 0.0f, 3.0f};
        for (const auto& hit : surface_brush(middle, {0.0f, 1.0f, 0.0f}, 2.5f, 0.9f, 7)) {
            parts_.push_back(spawn_prefab("prefabs/stone.ron", at_place(hit.point)));
        }
        set_global("parts", static_cast<double>(parts_.size()));
    }

    // A block where there is one already, which the placing says.
    void taken() {
        ackee::PlaceRules rules;
        rules.half_extents = {0.5f, 0.5f, 0.5f};
        // Beside a block, not on it, and half into it.
        const auto [from, way] = click(-4.7f, -2.0f);
        const auto place = place_cast(from, way, rules);
        set_global("blocked", place && place->blocked ? 1.0 : 0.0);
    }

    void share() {
        const ackee::ContentInfo info{"First course", "course", "1", "Builder",
                                      "Four gates, a wall and a fence."};
        // A wall alone is no course.
        content_save("wall", info, std::span{parts_}.subspan(gates, 5));
        const ackee::ContentCheck check = content_validate("wall", rules_file);
        if (check.error) {
            log(ackee::LogLevel::Info, *check.error);
        } else {
            for (const std::string& problem : check.problems) {
                log(ackee::LogLevel::Info, std::format("the wall: {}", problem));
            }
            set_global("problems", static_cast<double>(check.problems.size()));
        }
        set_global("refused", content_use("wall", rules_file) ? 0.0 : 1.0);
        content_save("first-course", info, parts_, "par: 21.5");
        const auto prefab = content_use("first-course", rules_file);
        if (!prefab) {
            return;
        }
        spawn_prefab(*prefab, at_place(again));
        const ackee::ContentInfo said = content_info("first-course").value_or(ackee::ContentInfo{});
        log(ackee::LogLevel::Info,
            std::format("{}: {}, by {}", said.title, content_data("first-course"), said.author));
        set_global("shared", static_cast<double>(content_list().size()));
    }

    std::size_t ticks_ = 0;
    std::vector<ackee::Vec3> course_;
    std::vector<ackee::Entity> parts_;
    std::optional<ackee::Entity> runner_;
    // Where the fence ends, and how many pieces were joined to another.
    ackee::Vec3 end_{};
    std::uint32_t joined_ = 0;
};
ACKEE_REGISTER(Builder);

void passes(ackee::Events events, ackee::ResMut<Passes> all) {
    for (const auto& event : events) {
        if (const auto pass = event.data<ackee::GatePass>()) {
            ++all->passes;
            all->rounds += pass->round() ? 1u : 0u;
        }
    }
}
ACKEE_SYSTEM(passes, ackee::fixed_update, ackee::after("gates"), ackee::on_event("gate.Pass"));
