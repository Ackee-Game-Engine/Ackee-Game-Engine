// The vehicle dynamics sample (ABI 1.66) in C++: tyres, drivers and dents. The same as
// samples/vehicle_dynamics_rust/src/lib.rs, which says what each part is for.
#include <ackee/ackee.hpp>

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <vector>

namespace {

// The middle of the route, x and z.
constexpr ackee::Vec2 route[] = {
    {60.0f, -22.0f},
    {60.0f, -11.0f},
    {60.0f, 0.0f},
    {60.0f, 11.0f},
    {60.0f, 22.0f},
    {58.6f, 28.9f},
    {54.7f, 34.7f},
    {48.9f, 38.6f},
    {42.0f, 40.0f},
    {30.0f, 40.0f},
    {18.0f, 40.0f},
    {6.0f, 40.0f},
    {-6.0f, 40.0f},
    {-18.0f, 40.0f},
    {-30.0f, 40.0f},
    {-42.0f, 40.0f},
    {-48.9f, 38.6f},
    {-54.7f, 34.7f},
    {-58.6f, 28.9f},
    {-60.0f, 22.0f},
    {-60.0f, 11.0f},
    {-60.0f, 0.0f},
    {-60.0f, -11.0f},
    {-60.0f, -22.0f},
    {-58.6f, -28.9f},
    {-54.7f, -34.7f},
    {-48.9f, -38.6f},
    {-42.0f, -40.0f},
    {-31.0f, -40.0f},
    {-10.0f, -38.0f},
    {0.0f, -32.0f},
    {10.0f, -32.0f},
    {20.0f, -38.0f},
    {30.0f, -40.0f},
    {42.0f, -40.0f},
    {48.9f, -38.6f},
    {54.7f, -34.7f},
    {58.6f, -28.9f},
};
constexpr std::size_t drivers = 3;
// Metres between the posts, and between the line's dots on the map.
constexpr float posts = 8.0f;
constexpr float dots = 3.0f;
// The map: its size on the screen, what it shows of the world, and pixels to a metre.
constexpr ackee::Vec2 map_size{300.0f, 220.0f};
constexpr ackee::Vec2 shown{150.0f, 110.0f};
constexpr float scale = 2.0f;

// Where the map shows a place, in whole pixels.
ackee::Vec2 on_map(ackee::Vec2 corner, ackee::Vec3 at) {
    const float x = at.x + shown.x / 2.0f;
    const float z = at.z + shown.y / 2.0f;
    return {corner.x + std::floor(x * scale), corner.y + std::floor(z * scale)};
}

}  // namespace

// What the systems count.
struct Tally {
    std::uint32_t hits = 0;
    std::uint32_t parts = 0;
    std::uint32_t broken = 0;
    float worst = 0.0f;
};
ACKEE_RESOURCE(Tally, hits, parts, broken, worst);

class Circuit : public ackee::Component {
    ACKEE_COMPONENT(Circuit)
public:
    void on_begin_play() override {
        const ackee::Entity me = entity();
        std::vector<ackee::RoutePoint> points;
        for (const ackee::Vec2& at : route) {
            points.push_back({.position = {at.x, 0.0f, at.y}, .left = 5.0f, .right = 5.0f});
        }
        const ackee::LinePace pace{
            .grip = 0.85f, .accelerate = 4.0f, .brake = 7.0f, .top = 40.0f, .margin = 1.5f};
        if (!driving_line_set(me, points, true, pace)) {
            log(ackee::LogLevel::Error, "the route makes no line");
            return;
        }
        float along = 0.0f;
        while (const auto place = driving_line_at(me, along)) {
            if (place->distance < along) {
                break;
            }
            length_ = along;
            for (const float side : {-place->left, place->right}) {
                const float dx = -place->heading.z * side;
                const float dz = place->heading.x * side;
                const ackee::Vec3 at{place->position.x + dx, 0.4f, place->position.z + dz};
                spawn_prefab("prefabs/post.ron",
                             ackee::Transform{.translation = at, .scale = {0.3f, 0.8f, 0.3f}});
            }
            along += posts;
        }
        for (std::size_t i = 0; i < drivers; ++i) {
            const float back = 9.0f * static_cast<float>(i);
            add_car({60.0f, 0.9f, 16.0f - back}, true);
        }
        add_car({1.5f, 0.9f, 30.0f}, false);
        buoy_ = spawn_prefab("prefabs/buoy.ron", ackee::Transform{.translation = {4.0f, 0.7f, -15.0f},
                                                                  .scale = {1.4f, 1.4f, 1.4f}});
    }

    void on_fixed_tick(float) override {
        if (cars_.empty()) {
            return;
        }
        const ackee::Entity car = cars_.back();
        if (!ready_) {
            ready_ = make_ready(car);
            return;
        }
        if (++ticks_ == 300) {
            // The last driver has had enough, and rolls on.
            driver_agent_remove(cars_[drivers - 1]);
        }
        if (const auto at = get_transform(cars_[0])) {
            if (const auto near = driving_line_nearest(entity(), at->translation)) {
                set_global("along", near->first);
                set_global("aside", near->second);
            }
        }
        const auto* mesh = data<ackee::DeformableMesh>(car);
        const bool hit = mesh != nullptr && mesh->dents > 0;
        vehicle_set_controls(car, {.throttle = hit ? 0.0f : 1.0f, .brake = hit ? 1.0f : 0.0f});
        if (const auto tyre = vehicle_tyre(car, 2)) {
            set_global("tread", tyre->tread);
            set_global("wear", tyre->wear);
        }
        if (const auto* damage = data<ackee::VehicleDamage>(car)) {
            set_global("aero_harm", damage->aero);
        }
        if (mesh != nullptr) {
            set_global("dents", mesh->dents);
            set_global("parts_off", mesh->parts_off);
        }
        if (const auto* drive = data<ackee::Drivetrain>(car)) {
            set_global("rpm", drive->rpm);
        }
        if (const auto* line = data<ackee::DrivingLine>(entity())) {
            set_global("line_seconds", line->seconds);
        }
        constexpr std::array names{"first", "second", "third"};
        for (std::size_t i = 0; i < names.size(); ++i) {
            if (const auto* driver = data<ackee::DriverAgent>(cars_[i])) {
                set_global(names[i], driver->distance);
            }
        }
        if (const auto* tally = resource<Tally>()) {
            set_global("hits", tally->hits);
            set_global("parts", tally->parts);
            set_global("broken", tally->broken);
            set_global("worst", tally->worst);
        }
    }

    void on_tick(float) override {
        for (std::size_t i = 0; i < wheels_.size(); ++i) {
            const auto wheel = vehicle_wheel(cars_[i / 4], static_cast<std::uint32_t>(i % 4));
            if (wheel) {
                set_transform(wheels_[i], ackee::Transform{.translation = wheel->position,
                                                           .rotation = wheel->rotation,
                                                           .scale = {0.3f, 0.7f, 0.7f}});
            }
        }

        const ackee::Vec2 screen = ui_screen_size();
        const ackee::Vec2 corner{screen.x - map_size.x - 20.0f, screen.y - map_size.y - 20.0f};
        const ackee::Color back{0.03f, 0.05f, 0.08f, 0.85f};
        ui_rect({corner.x, corner.y, map_size.x, map_size.y}, back);
        for (float along = 0.0f; along <= length_; along += dots) {
            const auto place = driving_line_at(entity(), along);
            if (!place) {
                break;
            }
            const ackee::Color color = place->gains < -1.0f  ? ackee::Color{1.0f, 0.25f, 0.2f}
                                       : place->gains > 1.0f ? ackee::Color{0.3f, 0.9f, 0.35f}
                                                             : ackee::Color{0.9f, 0.85f, 0.3f};
            const ackee::Vec2 at = on_map(corner, place->position);
            ui_rect({at.x - 1.0f, at.y - 1.0f, 3.0f, 3.0f}, color);
        }
        for (const ackee::Entity car : cars_) {
            if (const auto place = get_transform(car)) {
                const ackee::Vec2 at = on_map(corner, place->translation);
                ui_rect({at.x - 3.0f, at.y - 3.0f, 7.0f, 7.0f}, ackee::Color{1.0f, 1.0f, 1.0f});
            }
        }

        if (cars_.empty()) {
            return;
        }
        const ackee::Entity car = cars_.back();
        const float foot = screen.y - 30.0f;
        ui_rect({20.0f, foot - 170.0f, 190.0f, 190.0f}, back);
        for (std::uint32_t wheel = 0; wheel < 4; ++wheel) {
            if (const auto tyre = vehicle_tyre(car, wheel)) {
                const float high = std::clamp(std::floor(tyre->tread * 1.5f), 0.0f, 150.0f);
                const float along = 30.0f * static_cast<float>(wheel);
                ui_rect({32.0f + along, foot - high, 22.0f, high}, ackee::Color{0.95f, 0.55f, 0.15f});
            }
        }
        const float pull = std::floor(std::abs(vehicle_steering_force(car)) * 10.0f);
        const float high = std::clamp(pull, 2.0f, 150.0f);
        ui_rect({168.0f, foot - high, 22.0f, high}, ackee::Color{0.3f, 0.7f, 1.0f});
    }

private:
    // Lets the buoy dent, pushes it in, takes its cap off, mends it and pushes it in again.
    bool dent_by_hand() {
        const auto cap = find_entity("Cap");
        if (!cap) {
            return false;
        }
        const ackee::Vec3 at{4.7f, 0.9f, -15.0f};
        const ackee::Vec3 push{-0.45f, 0.0f, 0.0f};
        return deformable_set(buoy_, {.deepest = 0.5f}) &&
               deformable_add_part(buoy_, *cap,
                                   {.half_extents = {0.2f, 0.14f, 0.2f}, .mass = 2.0f}) &&
               deform_dent(buoy_, at, push, 0.8f) && deform_part_off(*cap) &&
               deform_repair(buoy_) && deform_dent(buoy_, at, push, 0.8f);
    }

    // Once the cars are vehicles, which they are a step after they were spawned.
    bool make_ready(ackee::Entity car) {
        for (std::size_t i = 0; i < drivers; ++i) {
            const float less = 0.15f * static_cast<float>(i);
            if (!driver_agent_set(cars_[i], entity(),
                                  {.skill = 0.95f - less,
                                   .seed = static_cast<std::uint32_t>(i) + 1})) {
                return false;
            }
        }
        return dent_by_hand() && vehicle_set_tyre(car, std::nullopt, "soft.tyre.ron") &&
               vehicle_tyre_set_condition(
                   car, 2, {.pressure = 215.0f, .tread = 45.0f, .body = 40.0f, .wear = 0.1f}) &&
               vehicle_set_substeps(car, 12) && vehicle_set_aero_surface(car, 0, 9.0f);
    }

    void add_car(ackee::Vec3 at, bool turned) {
        const ackee::Entity car = spawn_prefab(
            "prefabs/car.ron", ackee::Transform{.translation = at,
                                                .rotation = turned ? ackee::Quat{0.0f, 1.0f, 0.0f, 0.0f}
                                                                   : ackee::Quat{}});
        for (int i = 0; i < 4; ++i) {
            wheels_.push_back(spawn_prefab("prefabs/wheel.ron", ackee::Transform{}));
        }
        cars_.push_back(car);
    }

    // The drivers' cars, and the one that hits the wall.
    std::vector<ackee::Entity> cars_;
    std::vector<ackee::Entity> wheels_;
    float length_ = 0.0f;
    ackee::Entity buoy_{};
    bool ready_ = false;
    std::uint32_t ticks_ = 0;
};
ACKEE_REGISTER(Circuit);

void hurt(ackee::Events events, ackee::ResMut<Tally> tally) {
    for (const auto& event : events) {
        if (const auto hit = event.data<ackee::VehicleDamaged>()) {
            ++tally->hits;
            tally->worst = std::max(tally->worst, hit->harm);
        }
    }
}
ACKEE_SYSTEM(hurt, ackee::fixed_update, ackee::after("vehicle state"),
             ackee::on_event("vehicle.Damaged"));

void lost(ackee::Events events, ackee::ResMut<Tally> tally) {
    for (const auto& event : events) {
        if (const auto part = event.data<ackee::DeformPartOff>()) {
            ++tally->parts;
            tally->broken += part->broken;
        }
    }
}
ACKEE_SYSTEM(lost, ackee::fixed_update, ackee::after("deform"), ackee::on_event("deform.PartOff"));
