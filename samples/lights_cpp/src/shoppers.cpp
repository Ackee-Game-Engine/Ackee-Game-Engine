// Keeps the market's crowd busy (Phase 67). Same behaviour as Shoppers in
// samples/lights_rust/src/lib.rs.
#include <ackee/ackee.hpp>

#include <algorithm>
#include <array>
#include <cstdint>

namespace {

// No agent: what `own` holds until the component has added its shopper.
constexpr std::uint32_t no_agent = 0xffffffffu;

// The two ends of the aisle, relative to the crowd.
constexpr std::array<ackee::Vec3, 2> aisle_ends{ackee::Vec3{0.0f, 0.0f, -34.0f}, ackee::Vec3{0.0f, 0.0f, 34.0f}};

} // namespace

class Shoppers : public ackee::Component {
    ACKEE_COMPONENT(Shoppers)
public:
    ACKEE_PROPERTY(float, interval) = 2.0f;
    ACKEE_PROPERTY(float, next) = 0.0f;
    ACKEE_PROPERTY(std::uint32_t, sent) = 0u;
    ACKEE_PROPERTY(std::uint32_t, own) = no_agent;
    ACKEE_PROPERTY(std::uint32_t, end) = 1u;
    ACKEE_PROPERTY(std::uint32_t, trips) = 0u;

    void on_tick(float) override {
        const ackee::Entity crowd = entity();
        const std::uint32_t count = crowd_agent_count(crowd);
        if (count == 0) {
            // Not walking yet: the crowd makes its agents on its first fixed step.
            return;
        }
        if (own.get() == no_agent) {
            own = add_crowd_agent(crowd, ackee::Vec3{0.0f, 0.0f, -30.0f}, aisle_ends[end.get()]).value_or(no_agent);
        }
        const float now = static_cast<float>(elapsed());
        if (now < next.get()) {
            return;
        }
        next = next.get() + std::max(interval.get(), 0.1f);
        if (const auto mine = crowd_agent(crowd, own.get()); mine && mine->arrived) {
            end = end.get() ^ 1u;
            trips = trips.get() + 1u;
            set_crowd_agent_goal(crowd, own.get(), aisle_ends[end.get()]);
        }
        const std::uint32_t agent = (sent.get() * 37u) % count;
        if (agent != own.get()) {
            const std::uint32_t stall = sent.get() % 20u;
            const float side = stall < 10u ? -1.0f : 1.0f;
            const ackee::Vec3 front{side * 3.5f, 0.0f, -27.0f + 6.0f * static_cast<float>(stall % 10u)};
            set_crowd_agent_goal(crowd, agent, front);
        }
        sent = sent.get() + 1u;
        const std::uint32_t arrived = crowd_arrived_count(crowd);
        set_global("shoppers_sent", static_cast<double>(sent.get()));
        set_global("shoppers_arrived", static_cast<double>(arrived));
        set_global("shopper_trips", static_cast<double>(trips.get()));
    }
};
ACKEE_REGISTER(Shoppers);
