// Builds the warehouse once, at begin-play: a bay of racking at every (aisle, bay), and a prop
// in every slot of every shelf of every bay. Twelve hundred and fifty racks and twenty thousand
// props, from the prefabs make_warehouse_assets wrote.
//
// The prop is chosen by a hash of the slot rather than at random, so the same warehouse is built
// every run and in both languages — and so neighbouring shelves are not all the same crate,
// which would make the cone test look better than it is. Same behaviour as Warehouse in
// samples/warehouse_rust/src/lib.rs.
#include <ackee/ackee.hpp>

#include <cstdint>
#include <cstdio>

namespace {
/// Prop variants make_warehouse_assets wrote, which is how many prefabs there are to place.
constexpr std::uint32_t PROPS = 96;
} // namespace

class Warehouse : public ackee::Component {
    ACKEE_COMPONENT(Warehouse)
public:
    ACKEE_PROPERTY(float, aisles) = 20.0f;
    ACKEE_PROPERTY(float, bays) = 50.0f;
    ACKEE_PROPERTY(float, shelves) = 4.0f;
    ACKEE_PROPERTY(float, slots) = 5.0f;
    // Metres between aisles, between bays along an aisle, and between props on a shelf.
    ACKEE_PROPERTY(float, aisle_pitch) = 7.0f;
    ACKEE_PROPERTY(float, bay_pitch) = 4.6f;
    ACKEE_PROPERTY(float, slot_pitch) = 0.85f;
    // The lowest shelf's height and the gap to the next, matching the rack model.
    ACKEE_PROPERTY(float, shelf_base) = 0.9f;
    ACKEE_PROPERTY(float, shelf_height) = 1.05f;
    // Whether the building has been put up. Spawning happens once; a component's on_tick runs
    // for as long as the entity exists.
    ACKEE_PROPERTY(bool, built) = false;

    void on_begin_play() override {
        if (built.get()) {
            return;
        }
        built = true;
        const auto aisle_count = static_cast<std::uint32_t>(aisles.get());
        const auto bay_count = static_cast<std::uint32_t>(bays.get());
        const auto shelf_count = static_cast<std::uint32_t>(shelves.get());
        const auto slot_count = static_cast<std::uint32_t>(slots.get());
        std::uint32_t placed = 0;
        for (std::uint32_t aisle = 0; aisle < aisle_count; ++aisle) {
            const float x = aisle_x(aisle);
            for (std::uint32_t bay = 0; bay < bay_count; ++bay) {
                const float z = bay_z(bay);
                spawn_prefab("prefabs/rack.ron", ackee::Transform::from_xyz(x, 0.0f, z));
                for (std::uint32_t shelf = 0; shelf < shelf_count; ++shelf) {
                    const float y = shelf_base.get() + shelf_height.get() * static_cast<float>(shelf);
                    for (std::uint32_t slot = 0; slot < slot_count; ++slot) {
                        // Along the bay, which runs the way the aisle does: the bay is 4.4 m
                        // long and five props stand along it.
                        const float offset =
                            (static_cast<float>(slot) - (slots.get() - 1.0f) * 0.5f) * slot_pitch.get();
                        char path[40];
                        std::snprintf(path, sizeof(path), "prefabs/prop%02u.ron",
                                      prop_at(aisle, bay, shelf, slot));
                        spawn_prefab(path, ackee::Transform::from_xyz(x, y, z + offset));
                        ++placed;
                    }
                }
            }
        }
        set_global("props", static_cast<double>(placed));
    }

private:
    /// The middle of aisle `a`, along X.
    [[nodiscard]] float aisle_x(std::uint32_t a) const {
        return (static_cast<float>(a) - (aisles.get() - 1.0f) * 0.5f) * aisle_pitch.get();
    }

    /// The middle of bay `b`, along Z.
    [[nodiscard]] float bay_z(std::uint32_t b) const {
        return (static_cast<float>(b) - (bays.get() - 1.0f) * 0.5f) * bay_pitch.get();
    }

    /// Which prop goes in a slot. A cheap integer hash of the four coordinates: the same answer
    /// everywhere, and neighbours that do not march through the variants in order.
    [[nodiscard]] static std::uint32_t prop_at(std::uint32_t aisle, std::uint32_t bay,
                                               std::uint32_t shelf, std::uint32_t slot) {
        const std::uint32_t mixed = (aisle * 73856093u) ^ (bay * 19349663u) ^ (shelf * 83492791u)
            ^ (slot * 2654435761u);
        return mixed % PROPS;
    }
};
ACKEE_REGISTER(Warehouse);
