// A minimal module built with ackee_add_module() (compile/link check in each standard).
#include <ackee/ackee.hpp>

#include <cstdint>
#include <string>

namespace example {

class Rotator : public ackee::Component {
    ACKEE_COMPONENT(Rotator)
public:
    ACKEE_PROPERTY(float, radians_per_second) = 1.0f;
    ACKEE_PROPERTY(ackee::Vec3, axis) = ackee::Vec3::up();

    void on_tick(float dt) override {
        transform().rotate_y(radians_per_second * dt);
        label_ += ".";
    }

private:
    std::string label_;
};

/// Plain data and a resource (ABI 1.52), so every standard compiles the templates with the
/// warnings as errors.
struct Spin {
    float radians_per_second = 1.0f;
    float angle = 0.0f;
};

struct Spun {
    std::uint32_t frames = 0;
};

} // namespace example

// At global scope, before anything uses them (as `ACKEE_ENUM`).
ACKEE_DATA(example::Spin, radians_per_second, angle);
ACKEE_RESOURCE(example::Spun, frames);

namespace example {

inline void spin(ackee::SystemCtx& ctx, ackee::Commands& commands, ackee::ResMut<Spun> spun,
                 ackee::Query<ackee::Entity, ackee::Write<Spin>, ackee::Read<ackee::TransformData>,
                              ackee::Without<ackee::ParentData>> spinners) {
    for (auto [entity, s, transform] : spinners) {
        s.angle += s.radians_per_second * ctx.delta_seconds() + transform.translation.x * 0.0f;
        if (s.angle > 100.0f) {
            commands.despawn(entity);
        }
    }
    spun->frames += 1;
}

// A `Marked` term: only the rows written through `write()` count as changed.
inline void wrap(ackee::Query<ackee::Marked<Spin>, ackee::Changed<Spin>> spins) {
    for (auto [s] : spins) {
        if (s->angle > 6.2831853f) {
            s.write().angle -= 6.2831853f;
        }
    }
}

} // namespace example

ACKEE_REGISTER(example::Rotator);
ACKEE_SYSTEM(example::spin, ackee::update, ackee::parallel_system);
ACKEE_SYSTEM(example::wrap, ackee::post_update);
