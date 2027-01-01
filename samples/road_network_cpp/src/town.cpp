// The road network sample (ABI 1.65) in C++: the roads of a town from one file. The same as
// samples/road_network_rust/src/lib.rs, which says what each part is for.
#include <ackee/ackee.hpp>

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <optional>
#include <vector>

namespace {

// How near the camera a road is built.
constexpr float reach = 130.0f;
// Seconds the camera takes to cross the town.
constexpr float crossing_seconds = 9.0f;
// The map: its size on the screen, what it shows of the world, and pixels to a metre.
constexpr ackee::Vec2 map_size{360.0f, 232.0f};
constexpr ackee::Vec2 shown{450.0f, 290.0f};
constexpr float scale = 0.8f;

// A road as the map has it.
struct Drawn {
    std::uint32_t id = 0;
    bool wide = false;
    bool on_route = false;
    std::vector<ackee::Vec3> line;
};

// Where the map shows a place, in whole pixels.
ackee::Vec2 on_map(ackee::Vec2 corner, ackee::Vec3 at) {
    const float x = at.x + shown.x / 2.0f;
    const float z = at.z + shown.y / 2.0f;
    return {corner.x + std::floor(x * scale), corner.y + std::floor(z * scale)};
}

}  // namespace

class Town : public ackee::Component {
    ACKEE_COMPONENT(Town)
public:
    void on_begin_play() override {
        if (!build()) {
            log(ackee::LogLevel::Error, "the town has no roads");
        }
        std::size_t points = 0;
        std::uint32_t named = 0;
        for (const Drawn& road : map_) {
            points += road.line.size();
            named = std::max(named, road.id);
        }
        set_global("map_points", static_cast<double>(points));
        set_global("last_road", static_cast<double>(named));
    }

    void on_fixed_tick(float dt) override {
        if (!network_ || !camera_) {
            return;
        }
        seconds_ += dt;
        if (auto place = get_transform(*camera_)) {
            const float along = std::min(seconds_ / crossing_seconds, 1.0f);
            const float x = along * 300.0f;
            place->translation.x = x - 150.0f;
            set_transform(*camera_, *place);
        }
        if (const auto* town = data<ackee::RoadNetwork>(*network_)) {
            set_global("roads", static_cast<double>(town->roads));
            set_global("lanes", static_cast<double>(town->lanes));
            set_global("metres", static_cast<double>(town->length));
            set_global("built", static_cast<double>(town->built));
        }
    }

    void on_tick(float) override {
        if (network_) {
            draw(*network_);
        }
    }

private:
    bool build() {
        const auto network = road_network_load("town.roads.ron", reach);
        if (!network) {
            return false;
        }
        const auto roads = road_network_roads(*network);
        if (roads.empty()) {
            return false;
        }
        const auto first = road_network_lanes(*network, roads.front().id);
        const auto last = road_network_lanes(*network, roads.back().id);
        if (first.empty() || last.empty()) {
            return false;
        }
        const auto route = route_find({first.front(), 5.0f}, {last.front(), 40.0f}, 1);
        if (!route) {
            return false;
        }
        set_global("route_seconds", static_cast<double>(route->seconds));
        for (std::size_t i = 0; i < roads.size(); ++i) {
            const auto lanes = road_network_lanes(*network, roads[i].id);
            for (std::size_t n = 0; n < lanes.size(); ++n) {
                const ackee::Entity car = spawn_prefab("prefabs/car.ron", ackee::Transform{});
                ackee::DriverProfile profile;
                profile.length = 4.0f;
                profile.height = 0.55f;
                profile.seed = static_cast<std::uint32_t>(i * 8 + n) + 1;
                traffic_driver_add(car, {lanes[n], 12.0f + 9.0f * static_cast<float>(n)}, profile);
                cars_.push_back(car);
            }
            const bool on_route = std::any_of(lanes.begin(), lanes.end(), [&](ackee::LaneId lane) {
                return std::find(route->lanes.begin(), route->lanes.end(), lane) != route->lanes.end();
            });
            map_.push_back(Drawn{roads[i].id, roads[i].map == 2, on_route,
                                 road_network_line(*network, roads[i].id)});
        }
        const auto nodes = road_network_nodes(*network);
        const auto crossings = std::count_if(nodes.begin(), nodes.end(),
                                             [](const ackee::NetworkNode& node) { return node.roads > 2; });
        set_global("crossings", static_cast<double>(crossings));
        camera_ = find_entity("Camera");
        network_ = network;
        return true;
    }

    void draw(ackee::Entity network) {
        const ackee::Vec2 screen = ui_screen_size();
        const ackee::Vec2 corner{screen.x - map_size.x - 20.0f, screen.y - map_size.y - 20.0f};
        ui_rect({corner.x - 6.0f, corner.y - 6.0f, map_size.x + 12.0f, map_size.y + 12.0f},
                {0.03f, 0.05f, 0.08f, 0.85f});
        const auto roads = road_network_roads(network);
        for (std::size_t i = 0; i < std::min(map_.size(), roads.size()); ++i) {
            const Drawn& road = map_[i];
            const ackee::Color color = road.on_route   ? ackee::Color{0.2f, 0.75f, 1.0f, 1.0f}
                                       : roads[i].road ? ackee::Color{0.9f, 0.9f, 0.85f, 1.0f}
                                                       : ackee::Color{0.35f, 0.38f, 0.42f, 1.0f};
            const float size = road.wide ? 5.0f : 3.0f;
            for (const ackee::Vec3& place : road.line) {
                const ackee::Vec2 at = on_map(corner, place);
                ui_rect({at.x - 1.0f, at.y - 1.0f, size, size}, color);
            }
        }
        for (const ackee::Entity car : cars_) {
            if (const auto place = get_transform(car)) {
                const ackee::Vec2 at = on_map(corner, place->translation);
                ui_rect({at.x - 1.0f, at.y - 1.0f, 4.0f, 4.0f}, {1.0f, 0.35f, 0.2f, 1.0f});
            }
        }
    }

    std::optional<ackee::Entity> network_;
    std::optional<ackee::Entity> camera_;
    std::vector<ackee::Entity> cars_;
    std::vector<Drawn> map_;
    float seconds_ = 0.0f;
};
ACKEE_REGISTER(Town);
