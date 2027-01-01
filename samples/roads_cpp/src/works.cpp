// The roads sample (ABI 1.62) in C++: building on the island while the game runs. The same as
// samples/roads_rust/src/lib.rs, which says what each part is for.
#include <ackee/ackee.hpp>

#include <array>
#include <cmath>
#include <limits>
#include <optional>
#include <utility>
#include <vector>

namespace {

// Where the roads meet.
constexpr float middle_x = -290.0f;
constexpr float middle_z = 0.0f;
// The cells of the overlay along a side, and their size in metres.
constexpr std::uint32_t cells = 40;
constexpr float cell = 8.0f;

// Green, yellow, red.
constexpr std::array<ackee::Color, 3> scale{
    ackee::Color::rgb(0.1f, 0.6f, 0.2f),
    ackee::Color::rgb(0.95f, 0.8f, 0.1f),
    ackee::Color::rgb(0.85f, 0.1f, 0.1f),
};

struct Place {
    float x;
    float z;
    std::optional<float> height = std::nullopt;
};

// The greater, passing over what is not a number, as Rust's `f32::max` does.
float greater(float a, float b) { return std::fmax(a, b); }

}  // namespace

// How much road there is.
struct Tally {
    float metres = 0.0f;
    float raised = 0.0f;
};
ACKEE_RESOURCE(Tally, metres, raised);

class Works : public ackee::Component {
    ACKEE_COMPONENT(Works)
public:
    // How strongly the overlay shows at the start, 0 to 1.
    ACKEE_PROPERTY(float, overlay) = 0.0f;

    void on_tick(float) override {
        if (!has_world_building()) {
            return;
        }
        if (!roads_) {
            // The ground streams in over the first frames.
            roads_ = build();
            return;
        }
        if (!plots_) {
            // A tick later: a new road stands in the way of things from the next one on.
            level_plots();
            plots_ = true;
        }
        // The bridge's deck and the ground a long way under it.
        const float x = middle_x - 110.0f;
        const float z = middle_z + 25.0f;
        const auto down = raycast({x, 200.0f, z}, {0.0f, -1.0f, 0.0f}, 300.0f);
        const auto ground = terrain_height_at(x, z);
        if (down && ground) {
            set_global("deck_over_ground", static_cast<double>(200.0f - down->distance - *ground));
        }
        if (const Tally* tally = resource<Tally>()) {
            set_global("road_metres", static_cast<double>(tally->metres));
            set_global("bridge_metres", static_cast<double>(tally->raised));
        }
        if (key_pressed(ackee::Key::O)) {
            overlay = overlay > 0.0f ? 0.0f : 0.6f;
            show();
        }
        if (overlay > 0.0f) {
            const ackee::Vec2 size = ui_screen_size();
            overlay_legend({size.x - 260.0f, size.y - 60.0f, 220.0f, 16.0f}, scale, "flat", "steep");
        }
    }

private:
    // A road whose points are a little over the ground, or at a height of their own.
    std::optional<std::vector<ackee::RoadPoint>> path(std::initializer_list<Place> places) const {
        std::vector<ackee::RoadPoint> points;
        for (const Place& place : places) {
            const auto ground = terrain_height_at(place.x, place.z);
            if (!ground) {
                return std::nullopt;
            }
            points.push_back({{place.x, place.height.value_or(*ground + 0.2f), place.z}});
        }
        return points;
    }

    bool build() {
        const float x = middle_x;
        const float z = middle_z;
        const auto here = terrain_height_at(x, z);
        if (!here) {
            return false;
        }
        const float level = *here + 0.2f;
        const auto west = path({{x - 16.0f, z, level}, {x - 70.0f, z + 8.0f, level}, {x - 150.0f, z + 50.0f, level - 2.0f}});
        const auto east = path({{x + 16.0f, z, level}, {x + 60.0f, z - 6.0f}, {x + 110.0f, z - 30.0f}});
        const auto north = path({{x, z - 16.0f, level}, {x + 6.0f, z - 70.0f}, {x + 30.0f, z - 130.0f}});
        if (!west || !east || !north) {
            return false;
        }
        const auto profile = ackee::RoadProfile::kerbed(8.0f, 1.5f, 0.15f);
        std::vector<ackee::Entity> roads;
        for (const auto* points : {&*west, &*east, &*north}) {
            if (const auto road = road_build(*points, profile)) {
                roads.push_back(*road);
            }
        }
        set_global("roads", static_cast<double>(roads.size()));
        const auto junction = road_junction_build(roads, {}, 0, 0.4f, true);
        set_global("junction", junction ? 1.0 : 0.0);
        return true;
    }

    // Levels ground beside the north road, where there is room.
    void level_plots() {
        const float x = middle_x;
        const float z = middle_z;
        // Plots on both sides of the north road, and one on the road itself, which is refused.
        int plots = 0;
        constexpr std::array<std::pair<float, float>, 4> places{
            {{27.0f, -62.0f}, {-18.0f, -62.0f}, {-10.0f, -92.0f}, {6.0f, -70.0f}}};
        for (const auto& [dx, dz] : places) {
            ackee::GroundArea area;
            area.center = {x + dx, 0.0f, z + dz};
            area.size = {16.0f, 14.0f};
            area.yaw = 0.1f;
            area.max_slope = 0.65f;
            const auto ground = terrain_buildable(area);
            if (ground && ground->is_clear()) {
                terrain_level_area(area, ground->mean, 5.0f, ackee::TerrainClear::All);
                ++plots;
            }
        }
        set_global("plots", plots);
        survey();
    }

    // How steep the ground is, as an overlay: a rise over a run to a cell.
    void survey() {
        constexpr float side = static_cast<float>(cells) * cell;
        constexpr float nothing = std::numeric_limits<float>::quiet_NaN();
        const ackee::Vec3 origin{middle_x - side * 0.5f, 0.0f, middle_z - side * 0.5f};
        std::vector<float> values;
        values.reserve(cells * cells);
        for (std::uint32_t row = 0; row < cells; ++row) {
            for (std::uint32_t column = 0; column < cells; ++column) {
                const float x = origin.x + (static_cast<float>(column) + 0.5f) * cell;
                const float z = origin.z + (static_cast<float>(row) + 0.5f) * cell;
                const auto rise = [&](float dx, float dz) {
                    const auto a = terrain_height_at(x - dx, z - dz);
                    const auto b = terrain_height_at(x + dx, z + dz);
                    return a && b ? std::abs(*b - *a) / cell : nothing;
                };
                values.push_back(greater(rise(cell * 0.5f, 0.0f), rise(0.0f, cell * 0.5f)));
            }
        }
        ackee::OverlayGrid grid;
        grid.columns = cells;
        grid.rows = cells;
        grid.origin = origin;
        grid.cell = cell;
        grid.values = values;
        grid.colors = scale;
        grid.low = 0.0f;
        grid.high = 0.6f;
        overlay_set("slope", grid);
        show();
    }

    void show() { overlay_show(overlay > 0.0f ? "slope" : "", overlay); }

    bool roads_ = false;
    bool plots_ = false;
};
ACKEE_REGISTER(Works);

// Adds the roads up, from their components.
void measures(ackee::ResMut<Tally> tally, ackee::Query<ackee::Read<ackee::Road>> roads) {
    *tally = Tally{};
    for (auto [road] : roads) {
        tally->metres += road.length;
        tally->raised += road.raised;
    }
}
ACKEE_SYSTEM(measures, ackee::update);
