// Builds the gallery once, at begin-play: a pedestal and a statue at every plinth of two rows
// down a hall, from the prefabs make_gallery_assets wrote.
//
// Which statue goes where is a hash of the plinth rather than a walk through the variants, so
// neighbours differ and the same gallery is built every run and in both languages. Same
// behaviour as Gallery in samples/gallery_rust/src/lib.rs.
#include <ackee/ackee.hpp>

#include <cstdint>
#include <cstdio>

namespace {
/// Statue models make_gallery_assets wrote, and pedestal models.
constexpr std::uint32_t STATUES = 5;
constexpr std::uint32_t PEDESTALS = 3;
} // namespace

class Gallery : public ackee::Component {
    ACKEE_COMPONENT(Gallery)
public:
    // Plinths down each side of the hall.
    ACKEE_PROPERTY(float, plinths) = 8.0f;
    // Metres between plinths along the hall, and across it between the two rows.
    ACKEE_PROPERTY(float, pitch) = 9.0f;
    ACKEE_PROPERTY(float, span) = 11.0f;
    // Whether the gallery has been put up. Spawning happens once; a component's on_tick runs
    // for as long as the entity exists.
    ACKEE_PROPERTY(bool, built) = false;

    void on_begin_play() override {
        if (built.get()) {
            return;
        }
        built = true;
        const auto plinth_count = static_cast<std::uint32_t>(plinths.get());
        std::uint32_t placed = 0;
        for (std::uint32_t index = 0; index < plinth_count; ++index) {
            for (std::uint32_t side = 0; side < 2; ++side) {
                const float z =
                    (static_cast<float>(index) - (plinths.get() - 1.0f) * 0.5f) * pitch.get();
                const float x = (side == 0 ? -span.get() : span.get()) * 0.5f;
                char path[40];
                std::snprintf(path, sizeof(path), "prefabs/pedestal%u.ron",
                              model_at(index, side, PEDESTALS));
                spawn_prefab(path, ackee::Transform::from_xyz(x, 0.0f, z));
                // The statue stands on top of its pedestal. A pedestal is 0.7 m of stacked
                // blocks and the displaced sphere reaches about 0.53 m below its own origin at
                // its deepest, so 1.25 m puts the deepest fold on the top step. Lower and the
                // statue sits in its plinth.
                std::snprintf(path, sizeof(path), "prefabs/statue%u.ron",
                              model_at(index, side, STATUES));
                spawn_prefab(path, ackee::Transform::from_xyz(x, 1.25f, z));
                ++placed;
            }
        }
        set_global("statues", static_cast<double>(placed));
    }

private:
    /// Which model stands at a plinth. A cheap integer hash, so neighbours differ and the
    /// answer is the same everywhere.
    [[nodiscard]] static std::uint32_t model_at(std::uint32_t index, std::uint32_t side,
                                                std::uint32_t count) {
        const std::uint32_t mixed = (index * 73856093u) ^ (side * 19349663u);
        return mixed % count;
    }
};
ACKEE_REGISTER(Gallery);
