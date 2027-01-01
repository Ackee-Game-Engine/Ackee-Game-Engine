// The traffic sample (ABI 1.63) in C++: lanes and the traffic on them. The same as
// samples/traffic_rust/src/lib.rs, which says what each part is for.
#include <ackee/ackee.hpp>

#include <array>
#include <cstddef>
#include <cstdint>
#include <optional>
#include <utility>
#include <vector>

namespace {

// Where the roads meet.
constexpr float middle_x = -290.0f;
constexpr float middle_z = 0.0f;
// Who a lane is for. The bits are the game's own.
constexpr std::uint32_t car_kind = 1;
constexpr std::uint32_t bus_kind = 2;
// Seconds each half of the light is green.
constexpr float light_seconds = 12.0f;
constexpr std::uint32_t cars = 10;

}  // namespace

// How the traffic is getting on.
struct Count {
    std::uint32_t drivers = 0;
    std::uint32_t lost = 0;
    // Driven by all of them together.
    float metres = 0.0f;
    // Seconds stood at the crossing.
    float waited = 0.0f;
};
ACKEE_RESOURCE(Count, drivers, lost, metres, waited);

class Town : public ackee::Component {
    ACKEE_COMPONENT(Town)
public:
    // Metres from the camera within which the physics drives the cars.
    ACKEE_PROPERTY(float, physics) = 0.0f;

    void on_fixed_tick(float dt) override {
        if (!has_traffic()) {
            return;
        }
        if (!built_) {
            // The ground streams in over the first frames.
            built_ = build();
            if (built_) {
                people();
            }
            return;
        }
        const std::size_t green = static_cast<std::size_t>(seconds_ / light_seconds) % 2;
        seconds_ += dt;
        for (std::size_t half = 0; half < light_.size(); ++half) {
            for (const ackee::LaneId way : light_[half]) {
                lane_set_open(way, half == green);
            }
        }
        // The errand: round the far ends of the roads, one after another.
        if (errand_) {
            const auto* driver = data<ackee::TrafficDriver>(*errand_);
            if (driver != nullptr && (driver->goal_lane == 0 || driver->arrived())) {
                ++errands_;
                traffic_driver_go(*errand_, ackee::LanePlace{out_[errands_ % out_.size()], 70.0f});
                set_global("errands", static_cast<double>(errands_));
            }
        }
        if (bus_) {
            if (const auto* route = data<ackee::ScheduledRoute>(*bus_)) {
                set_global("bus_stop", static_cast<double>(route->stop));
            }
        }
        if (const Count* count = resource<Count>()) {
            set_global("drivers", static_cast<double>(count->drivers));
            set_global("metres", static_cast<double>(count->metres));
            set_global("waited", static_cast<double>(count->waited));
            set_global("lost", static_cast<double>(count->lost));
        }
    }

private:
    bool build() {
        const auto ground = terrain_height_at(middle_x, middle_z);
        if (!ground) {
            return false;
        }
        const float level = *ground + 0.2f;
        // From the crossing outwards: west, east, north and south.
        constexpr std::array<std::array<std::pair<float, float>, 3>, 4> paths{{
            {{{-16.0f, 0.0f}, {-50.0f, 4.0f}, {-95.0f, 16.0f}}},
            {{{16.0f, 0.0f}, {55.0f, -6.0f}, {95.0f, -20.0f}}},
            {{{0.0f, -16.0f}, {4.0f, -55.0f}, {18.0f, -95.0f}}},
            {{{0.0f, 16.0f}, {-4.0f, 50.0f}, {-10.0f, 90.0f}}},
        }};
        const auto profile = ackee::RoadProfile::kerbed(8.0f, 1.5f, 0.15f);
        std::vector<ackee::Entity> roads;
        for (const auto& path : paths) {
            std::vector<ackee::RoadPoint> points;
            for (const auto& [dx, dz] : path) {
                points.push_back({{middle_x + dx, level, middle_z + dz}});
            }
            const auto road = road_build(points, profile);
            if (!road) {
                return false;
            }
            roads.push_back(*road);
        }
        const auto junction = road_junction_build(roads, {}, 0, 0.4f, true);
        if (!junction) {
            return false;
        }
        ackee::RoadLanes lanes;
        lanes.lane = {.kinds = car_kind | bus_kind, .width = 3.4f, .speed = 12.0f, .priority = 0};
        for (const ackee::Entity road : roads) {
            const auto laid = lanes_from_road(road, lanes);
            if (laid.size() != 2) {
                return false;
            }
            // Round at the road's far end, and back.
            lane_connect(laid[0], laid[1], 4.0f, 0);
            out_.push_back(laid[0]);
            into_.push_back(laid[1]);
        }
        set_global("ways", static_cast<double>(lanes_join(*junction, 7.0f)));
        // A light on a road closes the ways on from it: the middle one of each route over the
        // crossing.
        for (std::size_t i = 0; i < into_.size(); ++i) {
            for (std::size_t o = 0; o < out_.size(); ++o) {
                if (i == o) {
                    continue;
                }
                const auto route = route_find({into_[i], 0.0f}, {out_[o], 1.0f}, car_kind);
                if (route && route->lanes.size() > 1) {
                    light_[i / 2].push_back(route->lanes[1]);
                }
            }
        }
        return true;
    }

    // Cars, one on an errand, and a bus that calls in the north and the south.
    void people() {
        for (std::uint32_t i = 0; i < cars; ++i) {
            const ackee::LanePlace place{out_[i % out_.size()], 12.0f + 14.0f * static_cast<float>(i / 4)};
            const ackee::Entity car = spawn_prefab("prefabs/traffic_car.ron", ackee::Transform{});
            ackee::DriverProfile profile;
            profile.kinds = car_kind;
            profile.length = 4.0f;
            profile.height = 0.75f;
            profile.seed = i + 1;
            traffic_driver_add(car, place, profile);
            if (i == 0) {
                errand_ = car;
            }
        }
        const ackee::Entity bus = spawn_prefab("prefabs/traffic_bus.ron", ackee::Transform{});
        ackee::DriverProfile profile;
        profile.kinds = bus_kind;
        profile.length = 10.0f;
        profile.height = 1.4f;
        profile.pace = 0.8f;
        profile.acceleration = 1.0f;
        const std::array<ackee::TrafficStop, 2> stops{{{{out_[2], 60.0f}, 2.0f}, {{out_[3], 50.0f}, 2.0f}}};
        traffic_driver_add(bus, {into_[2], 20.0f}, profile);
        if (const auto table = timetable_add(stops, 10.0f)) {
            traffic_driver_keep(bus, *table, 1);
        }
        bus_ = bus;
        traffic_set_physics(physics);
    }

    bool built_ = false;
    // The lanes into the crossing and out of it, west, east, north and south.
    std::vector<ackee::LaneId> into_;
    std::vector<ackee::LaneId> out_;
    // The ways over the crossing from the west and the east, and from the north and the south.
    std::array<std::vector<ackee::LaneId>, 2> light_;
    std::optional<ackee::Entity> errand_;
    std::size_t errands_ = 0;
    std::optional<ackee::Entity> bus_;
    float seconds_ = 0.0f;
};
ACKEE_REGISTER(Town);

void counts(ackee::SystemCtx& ctx, ackee::ResMut<Count> count,
            ackee::Query<ackee::Read<ackee::TrafficDriver>> drivers) {
    count->drivers = 0;
    count->lost = 0;
    const float dt = ctx.delta_seconds();
    for (auto [driver] : drivers) {
        count->drivers += 1;
        count->lost += driver.lost() ? 1u : 0u;
        count->metres += driver.speed * dt;
        count->waited += driver.waiting() ? dt : 0.0f;
    }
}
ACKEE_SYSTEM(counts, ackee::fixed_update);
