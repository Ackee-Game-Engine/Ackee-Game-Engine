// The assembly sample (ABI 1.67) in C++: things built from parts, and a livery. The same as
// samples/assembly_rust/src/lib.rs, which says what each part is for.
#include <ackee/ackee.hpp>

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <string>
#include <vector>

namespace {

constexpr const char* limits = "parts/street.limits.ron";
// The graph: its size on the screen, how many bars it has, and newton-metres to a pixel.
constexpr ackee::Vec2 graph{300.0f, 200.0f};
constexpr std::uint32_t bars = 50;
constexpr float scale = 2.0f;
// Steps the cart stands before it drives off.
constexpr std::uint32_t stands = 330;

}  // namespace

// What the systems count.
struct Tally {
    std::uint32_t failed = 0;
    std::uint32_t place = 0;
    std::uint32_t stiffened = 0;
};
ACKEE_RESOURCE(Tally, failed, place, stiffened);

class Workshop : public ackee::Component {
    ACKEE_COMPONENT(Workshop)
public:
    void on_begin_play() override {
        for (int i = 0; i < 4; ++i) {
            wheels_.push_back(spawn_prefab("prefabs/wheel.ron", ackee::Transform{}));
        }
    }

    void on_fixed_tick(float) override {
        const auto found = find_entity("Cart");
        if (!found) {
            return;
        }
        const ackee::Entity cart = *found;
        if (!ready_) {
            ready_ = true;
            if (const char* wrong = work(cart)) {
                log(ackee::LogLevel::Error, std::string("the workshop: ") + wrong);
            }
            return;
        }
        const bool off = ++ticks_ > stands;
        if (ticks_ == 60) {
            if (const auto spare = find_entity("Spare")) {
                livery_remove(*spare);
            }
        }
        vehicle_set_controls(cart, {.throttle = off ? 1.0f : 0.0f, .brake = off ? 0.0f : 1.0f});
        if (const auto* engine = data<ackee::EngineModel>(cart)) {
            set_global("rpm", engine->rpm);
            set_global("heat", engine->heat);
            set_global("torque", engine->torque);
            set_global("boost", engine->boost);
        }
        if (const auto* all = data<ackee::Assembly>(cart)) {
            set_global("mass", all->mass);
            set_global("wear", all->wear);
        }
        if (const auto* setup = data<ackee::VehicleSetup>(cart)) {
            set_global("spring", setup->front_spring);
            set_global("wing", setup->wing1);
        }
        if (const auto* tally = resource<Tally>()) {
            set_global("failed", tally->failed);
            set_global("place", tally->place);
        }
    }

    void on_tick(float) override {
        const auto found = find_entity("Cart");
        if (!found) {
            return;
        }
        for (std::size_t i = 0; i < wheels_.size(); ++i) {
            if (const auto wheel = vehicle_wheel(*found, static_cast<std::uint32_t>(i))) {
                set_transform(wheels_[i], ackee::Transform{.translation = wheel->position,
                                                           .rotation = wheel->rotation,
                                                           .scale = {0.3f, 0.7f, 0.7f}});
            }
        }

        const float left = 30.0f;
        const float foot = ui_screen_size().y - 30.0f;
        ui_rect({20.0f, foot - graph.y, graph.x + 50.0f, graph.y + 10.0f},
                ackee::Color{0.03f, 0.05f, 0.08f, 0.85f});
        draw(after_, ackee::Color{0.95f, 0.55f, 0.15f}, 5.0f, left, foot);
        draw(before_, ackee::Color{0.6f, 0.62f, 0.66f}, 2.0f, left, foot);
        const auto place = assembly_place(*found, "engine").value_or(ackee::AssemblyPlace{});
        const float high = std::floor(place.wear * (graph.y - 10.0f));
        ui_rect({left + graph.x + 8.0f, foot - high, 22.0f, high},
                place.failed ? ackee::Color{1.0f, 0.25f, 0.2f} : ackee::Color{0.3f, 0.9f, 0.35f});
    }

private:
    void draw(const std::vector<ackee::Vec2>& points, ackee::Color color, float wide, float x, float foot) {
        for (const ackee::Vec2& point : points) {
            const float high = std::clamp(std::floor(point.y / scale), 0.0f, graph.y - 10.0f);
            ui_rect({x, foot - high, wide, high}, color);
            x += 6.0f;
        }
    }

    [[nodiscard]] std::vector<ackee::Vec2> torque(ackee::Entity cart) const {
        return assembly_sample(cart, "engine.torque", {.from = 800.0f, .to = 7000.0f}, bars);
    }

    // Everything that is done to the cart before it drives. Answers what went wrong, if anything.
    const char* work(ackee::Entity cart) {
        before_ = torque(cart);
        if (!assembly_validate(cart, limits).sound()) {
            return "the cart as it comes";
        }
        constexpr const char* big = "parts/big_engine.part.ron";
        if (assembly_fit(cart, "wing", big) != ackee::Fitted::WrongKind) {
            return "an engine is no wing";
        }
        if (assembly_fit(cart, "roof", big) != ackee::Fitted::NoPlace) {
            return "there is no roof";
        }
        if (assembly_fit(cart, "engine", big) != ackee::Fitted::Ok) {
            return "the big engine";
        }
        if (assembly_fit(cart, "engine/turbo", "parts/turbo.part.ron") != ackee::Fitted::Ok) {
            return "the turbo";
        }
        if (!assembly_take(cart, "wing") || assembly_take(cart, "wing")) {
            return "the wing off, once";
        }
        if (assembly_fit(cart, "wing", "parts/wing.part.ron") != ackee::Fitted::Ok) {
            return "the wing on";
        }
        const auto check = assembly_validate(cart, limits);
        for (const std::string& problem : check.problems) {
            log(ackee::LogLevel::Info, problem);
        }
        set_global("problems", static_cast<double>(check.problems.size()));

        if (!assembly_tune(cart, "vehicle.wing1", 9.0f)) {
            return "its wing";
        }
        if (assembly_tune(cart, "price", 1.0f)) {
            return "no part lets its price be tuned";
        }
        constexpr std::array later{ackee::Vec2{1000.0f, -2.0f}, ackee::Vec2{7000.0f, -6.0f}};
        if (!assembly_tune_curve(cart, "engine.ignition", later)) {
            return "its ignition";
        }
        if (!assembly_untune(cart, "front.camber")) {
            return "its camber was tuned";
        }
        const auto wing = assembly_value(cart, "vehicle.wing1");
        if (!wing || !wing->tuned || wing->most != 12.0f) {
            return "how far its wing goes";
        }

        // The same again on the stand.
        const auto stand = find_entity("Stand");
        if (!stand) {
            return "the stand";
        }
        if (!assembly_load(*stand, "parts/cart.assembly.ron")) {
            return "the cart's file";
        }
        if (assembly_hash(*stand) == assembly_hash(cart)) {
            return "they differ";
        }
        const std::string text = assembly_export(cart);
        if (!assembly_import(*stand, text) || assembly_hash(*stand) != assembly_hash(cart)) {
            return "both are the same";
        }
        if (assembly_export(cart, true).size() >= text.size()) {
            return "the tuning alone";
        }
        if (!assembly_set_wear(*stand, "engine", 0.5f, false)) {
            return "the stand's wear";
        }
        set_global("places", static_cast<double>(assembly_places(cart).size()));
        set_global("values", static_cast<double>(assembly_values(cart).size()));
        if (assembly_place_text(cart, "engine", ackee::PlaceText::Name) != "Big engine") {
            return "its name";
        }
        after_ = torque(cart);

        const auto shell = find_entity("Shell");
        if (!shell) {
            return "the shell";
        }
        const std::uint32_t count = livery_layer_count(*shell);
        const ackee::LiveryLayer disc{.at = {0.0f, 0.0f, 0.5f},
                                      .size = {0.34f, 0.34f, 0.5f},
                                      .color = {0.9f, 0.9f, 0.9f},
                                      .disc = true};
        if (!livery_layer_set(*shell, count, disc)) {
            return "one more decal";
        }
        const auto same = livery_layer(*shell, count);
        if (!same || !same->disc || livery_layer_image(*shell, 1).empty()) {
            return "the decals";
        }
        if (!livery_import(*shell, livery_export(*shell))) {
            return "the livery's text";
        }

        // The spare one is painted too, for a while.
        const auto spare = find_entity("Spare");
        if (!spare) {
            return "the spare shell";
        }
        const ackee::Paint gold{.color = {0.9f, 0.6f, 0.1f}, .metallic = 1.0f, .roughness = 0.3f};
        const bool painted = livery_load(*spare, "liveries/racer.livery.ron") &&
                             livery_set_paint(*spare, gold) && livery_layer_remove(*spare, 0);
        return painted ? nullptr : "the spare one's livery";
    }

    std::vector<ackee::Entity> wheels_;
    std::vector<ackee::Vec2> before_;
    std::vector<ackee::Vec2> after_;
    bool ready_ = false;
    std::uint32_t ticks_ = 0;
};
ACKEE_REGISTER(Workshop);

// Sets springs until they are as stiff as the parts allow.
void stiffen(ackee::Query<ackee::Write<ackee::VehicleSetup>> carts, ackee::ResMut<Tally> tally) {
    for (auto [setup] : carts) {
        if (setup.front_spring < 45000.0f) {
            setup.front_spring = 60000.0f;
            ++tally->stiffened;
        }
    }
}
ACKEE_SYSTEM(stiffen, ackee::fixed_update, ackee::after("assembly state"));

void broke(ackee::Events events, ackee::ResMut<Tally> tally) {
    for (const auto& event : events) {
        if (const auto part = event.data<ackee::PartFailed>()) {
            ++tally->failed;
            tally->place = part->place;
        }
    }
}
ACKEE_SYSTEM(broke, ackee::fixed_update, ackee::after("parts.wear"), ackee::on_event("parts.Failed"));
