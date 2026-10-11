// The reach probe in C++20 (Phase 36): the same Prober as samples/reach_rust/src/lib.rs and
// samples/reach_graph/graphs/Prober.graph.ron. All three must write the same globals.
#include <ackee/ackee.hpp>

#include <cstdint>
#include <optional>

class Prober : public ackee::Component {
    ACKEE_COMPONENT(Prober)
public:
    void on_begin_play() override {
        const ackee::Entity spawned = spawn();
        set_parent(spawned, find_entity("Probe"), true);
        child = spawned;
    }

    void on_tick(float) override {
        ticks += 1;
        if (ticks < 10) {
            return;
        }
        const auto box = find_entity("Crate");
        if (!box) {
            return;
        }
        if (ticks == 10) {
            apply_impulse(*box, ackee::Vec3{0.0f, 0.0f, 2.0f});
            set_global("pushed", 1.0);
        }
        const auto hit = raycast_layers(ackee::Vec3{2.0f, 5.0f, 0.0f}, ackee::Vec3{0.0f, -1.0f, 0.0f}, 10.0f,
                                        entity(), ackee::LayerMask{});
        set_global("ray_distance", static_cast<double>(hit ? hit->distance : 0.0f));
        set_global("ray_normal_y", static_cast<double>(hit ? hit->normal.y : 0.0f));
        set_global("ray_hit", hit ? 1.0 : 0.0);
        const ackee::Vec3 point = hit ? hit->point : ackee::Vec3{0.0f, 0.0f, 0.0f};
        set_global("ray_x", static_cast<double>(point.x));
        set_global("ray_y", static_cast<double>(point.y));
        set_global("ray_z", static_cast<double>(point.z));
        const bool on_crate = hit && hit->entity == *box;
        set_global("ray_on_crate", on_crate ? 1.0 : 0.0);
        const auto velocity = this->velocity(*box);
        set_global("crate_vz", static_cast<double>(velocity ? velocity->z : 0.0f));
        if (ticks == 12) {
            set_global("crate_vz_moving", static_cast<double>(velocity ? velocity->z : 0.0f));
        }
        const auto at = get_transform(*box);
        set_global("crate_x", static_cast<double>(at ? at->translation.x : 0.0f));
        const auto children = static_cast<std::int32_t>(children_of(entity()).size());
        set_global("children", static_cast<double>(children));
        const bool alive = child && is_alive(*child);
        set_global("child_alive", alive ? 1.0 : 0.0);
    }

private:
    std::int32_t ticks = 0;
    std::optional<ackee::Entity> child;
};
ACKEE_REGISTER(Prober);
