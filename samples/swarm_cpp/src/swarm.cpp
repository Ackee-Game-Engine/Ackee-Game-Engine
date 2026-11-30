// Phase 26 sample in C++20: a swarm of flocking agents written entirely as data and systems,
// with a player written as a behaviour flying through them. `samples/swarm_rust` implements the
// same in Rust; both run the shared scene in `samples/swarm_assets` and must agree number for
// number, so the arithmetic is written out in the same order in both (see that file for the
// design).
#include <ackee/ackee.hpp>

#include <array>
#include <bit>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <vector>

namespace swarm {

/// Half the side of the square the swarm keeps to, in metres.
constexpr float half_extent = 40.0f;
/// Cells along each side of the grid.
constexpr std::size_t cells = 32;
constexpr std::size_t cell_count = cells * cells;
constexpr float cell_size = half_extent * 2.0f / static_cast<float>(cells);
/// The height band the swarm flies in.
constexpr float low = 1.5f;
constexpr float high = 7.5f;
/// How hard the edges push back, per metre out.
constexpr float bounds = 6.0f;

// ----- Arithmetic, the same in both languages -----------------------------------------------

constexpr std::uint32_t hash(std::uint32_t x) noexcept {
    x ^= x >> 16;
    x *= 0x7feb352du;
    x ^= x >> 15;
    x *= 0x846ca68bu;
    x ^= x >> 16;
    return x;
}

/// A number in [0, 1) from a hash.
inline float unit(std::uint32_t x) noexcept {
    return static_cast<float>(hash(x) >> 8) / 16777216.0f;
}

inline float dot(ackee::Vec3 a, ackee::Vec3 b) noexcept { return a.x * b.x + a.y * b.y + a.z * b.z; }
inline float length(ackee::Vec3 a) noexcept { return std::sqrt(dot(a, a)); }
/// Componentwise division, as glam's `Vec3 / f32`.
inline ackee::Vec3 divided(ackee::Vec3 a, float n) noexcept { return {a.x / n, a.y / n, a.z / n}; }

inline std::size_t clamp_cell(float f) noexcept {
    if (f < 0.0f) {
        return 0;
    }
    if (f >= static_cast<float>(cells)) {
        return cells - 1;
    }
    return static_cast<std::size_t>(f);
}

/// The grid cell of a point, clamped into the grid.
inline std::pair<std::size_t, std::size_t> cell_of(ackee::Vec3 p) noexcept {
    const float fx = (p.x + half_extent) / cell_size;
    const float fz = (p.z + half_extent) / cell_size;
    return {clamp_cell(fx), clamp_cell(fz)};
}

} // namespace swarm

// ----- Data and resources ----------------------------------------------------------------------

/// One agent: its velocity and the number it was hatched as.
struct Boid {
    ackee::Vec3 velocity{};
    std::uint32_t seed = 0;
};
ACKEE_DATA(Boid, velocity, seed);

/// Hatches agents, `per_frame` at a time, until `remaining` is spent.
struct Hive {
    std::uint32_t remaining = 0;
    std::uint32_t per_frame = 0;
    std::uint32_t hatched = 0;
};
ACKEE_DATA(Hive, remaining, per_frame, hatched);

/// Pushes agents away within `radius`, and catches the ones that get within half of it.
struct Repeller {
    float radius = 4.0f;
    float strength = 30.0f;
};
ACKEE_DATA(Repeller, radius, strength);

/// The flocking rule's weights, and what the swarm has done.
struct Flock {
    float cohesion = 0.4f;
    float alignment = 0.8f;
    float separation = 2.0f;
    float wander = 2.0f;
    float max_speed = 7.0f;
    std::uint32_t alive = 0;
    std::uint32_t hatched = 0;
    std::uint32_t caught = 0;
};
ACKEE_RESOURCE(Flock, cohesion, alignment, separation, wander, max_speed, alive, hatched, caught);

/// The swarm summed per cell, rebuilt every frame: no need to save it or show it.
struct Grid {
    std::array<std::uint32_t, swarm::cell_count> counts{};
    std::array<ackee::Vec3, swarm::cell_count> centres{};
    std::array<ackee::Vec3, swarm::cell_count> headings{};
};
ACKEE_RESOURCE(Grid, counts, centres, headings);
ACKEE_DATA_FIELD(Grid, counts, ackee::transient, ackee::hidden);
ACKEE_DATA_FIELD(Grid, centres, ackee::transient, ackee::hidden);
ACKEE_DATA_FIELD(Grid, headings, ackee::transient, ackee::hidden);

namespace swarm {

/// A repeller as `steer` and `catch` see it.
struct Repel {
    ackee::Vec3 at{};
    float radius = 0.0f;
    float strength = 0.0f;
};

/// One agent's new velocity: the flocking rule.
inline ackee::Vec3 steer_one(ackee::Vec3 p, ackee::Vec3 v, std::uint32_t seed, float dt, const Flock& flock,
                             const Grid& grid, const std::vector<Repel>& repellers) {
    const auto [cx, cz] = cell_of(p);
    std::uint32_t count = 0;
    ackee::Vec3 centre{};
    ackee::Vec3 heading{};
    const std::size_t x0 = cx == 0 ? 0 : cx - 1;
    const std::size_t z0 = cz == 0 ? 0 : cz - 1;
    const std::size_t x1 = cx + 1 < cells - 1 ? cx + 1 : cells - 1;
    const std::size_t z1 = cz + 1 < cells - 1 ? cz + 1 : cells - 1;
    for (std::size_t z = z0; z <= z1; ++z) {
        for (std::size_t x = x0; x <= x1; ++x) {
            const std::size_t i = z * cells + x;
            count += grid.counts[i];
            centre += grid.centres[i];
            heading += grid.headings[i];
        }
    }
    ackee::Vec3 accel{};
    if (count > 1) {
        const float n = static_cast<float>(count);
        const ackee::Vec3 to_centre = divided(centre, n) - p;
        const ackee::Vec3 match_heading = divided(heading, n) - v;
        accel += to_centre * flock.cohesion + match_heading * flock.alignment;
        const std::size_t own = cz * cells + cx;
        const std::uint32_t own_count = grid.counts[own];
        if (own_count > 1) {
            const ackee::Vec3 away = p - divided(grid.centres[own], static_cast<float>(own_count));
            const float crowd = static_cast<float>(own_count) / 8.0f;
            accel += away * (flock.separation * crowd);
        }
    }
    for (const Repel& r : repellers) {
        const ackee::Vec3 away = p - r.at;
        const float d = length(away);
        if (d < r.radius && d > 0.0001f) {
            accel += away * (r.strength * (1.0f - d / r.radius) / d);
        }
    }
    const float edge = half_extent - 6.0f;
    if (p.x > edge) {
        accel.x -= (p.x - edge) * bounds;
    }
    if (p.x < -edge) {
        accel.x -= (p.x + edge) * bounds;
    }
    if (p.z > edge) {
        accel.z -= (p.z - edge) * bounds;
    }
    if (p.z < -edge) {
        accel.z -= (p.z + edge) * bounds;
    }
    if (p.y > high) {
        accel.y -= (p.y - high) * bounds;
    }
    if (p.y < low) {
        accel.y -= (p.y - low) * bounds;
    }
    const ackee::Vec3 lean{unit(seed) - 0.5f, (unit(seed ^ 0x5bd1u) - 0.5f) * 0.25f, unit(seed ^ 0x9e37u) - 0.5f};
    accel += lean * flock.wander;
    ackee::Vec3 next = v + accel * dt;
    const float speed = length(next);
    if (speed > flock.max_speed) {
        next = next * (flock.max_speed / speed);
    }
    return next;
}

// ----- Systems ---------------------------------------------------------------------------------

void hatch(ackee::Commands& commands, ackee::ResMut<Flock> flock,
           ackee::Query<ackee::Write<Hive>, ackee::Read<ackee::TransformData>> hives) {
    for (auto [hive, at] : hives) {
        const std::uint32_t n = hive.per_frame < hive.remaining ? hive.per_frame : hive.remaining;
        for (std::uint32_t k = 0; k < n; ++k) {
            const std::uint32_t seed = hash(hive.hatched + std::bit_cast<std::uint32_t>(at.translation.x));
            const ackee::Vec3 offset{unit(seed) * 4.0f - 2.0f, unit(seed ^ 1u) * 2.0f, unit(seed ^ 2u) * 4.0f - 2.0f};
            const ackee::Vec3 velocity{unit(seed ^ 3u) * 6.0f - 3.0f, 0.0f, unit(seed ^ 4u) * 6.0f - 3.0f};
            ackee::TransformData transform{};
            transform.translation = at.translation + offset;
            commands.spawn(transform, Boid{velocity, seed});
            hive.hatched += 1;
            hive.remaining -= 1;
            flock->hatched += 1;
        }
    }
}
ACKEE_SYSTEM(hatch, ackee::update);

void bin(ackee::ResMut<Grid> grid, ackee::ResMut<Flock> flock,
         ackee::Query<ackee::Read<ackee::TransformData>, ackee::Read<Boid>> boids) {
    grid->counts.fill(0);
    grid->centres.fill(ackee::Vec3{});
    grid->headings.fill(ackee::Vec3{});
    std::uint32_t alive = 0;
    for (auto [at, boid] : boids) {
        const auto [x, z] = cell_of(at.translation);
        const std::size_t i = z * cells + x;
        grid->counts[i] += 1;
        grid->centres[i] += at.translation;
        grid->headings[i] += boid.velocity;
        alive += 1;
    }
    flock->alive = alive;
}
ACKEE_SYSTEM(bin, ackee::update, ackee::after("hatch"));

void steer(ackee::SystemCtx& ctx, ackee::Query<ackee::Write<Boid>, ackee::Read<ackee::TransformData>> boids,
           ackee::Query<ackee::Read<ackee::TransformData>, ackee::Read<Repeller>> repellers, ackee::Res<Grid> grid,
           ackee::Res<Flock> flock) {
    const float dt = ctx.delta_seconds();
    std::vector<Repel> repel;
    for (auto [at, r] : repellers) {
        repel.push_back(Repel{at.translation, r.radius, r.strength});
    }
    for (auto [boid, at] : boids) {
        boid.velocity = steer_one(at.translation, boid.velocity, boid.seed, dt, *flock, *grid, repel);
    }
}
ACKEE_SYSTEM(steer, ackee::update, ackee::parallel_system, ackee::after("bin"));

void fly(ackee::SystemCtx& ctx, ackee::Query<ackee::Write<ackee::TransformData>, ackee::Read<Boid>> boids) {
    const float dt = ctx.delta_seconds();
    for (auto [at, boid] : boids) {
        at.translation += boid.velocity * dt;
    }
}
ACKEE_SYSTEM(fly, ackee::update, ackee::parallel_system, ackee::after("steer"));

// `catch` is a keyword in C++: the function is `catch_`, and the system keeps the Rust sample's
// name, so both schedules list and order it alike.
void catch_(ackee::Commands& commands, ackee::ResMut<Flock> flock,
            ackee::Query<ackee::Entity, ackee::Read<ackee::TransformData>, ackee::With<Boid>> boids,
            ackee::Query<ackee::Read<ackee::TransformData>, ackee::Read<Repeller>> repellers) {
    std::vector<std::pair<ackee::Vec3, float>> repel;
    for (auto [at, r] : repellers) {
        repel.emplace_back(at.translation, r.radius * 0.5f);
    }
    for (auto [entity, at] : boids) {
        for (const auto& [centre, reach] : repel) {
            if (length(at.translation - centre) < reach) {
                commands.despawn(entity);
                flock->caught += 1;
                break;
            }
        }
    }
}

ACKEE_SYSTEM_NAMED(catch_, "catch", ackee::update, ackee::after("fly"));

void draw(ackee::SystemCtx& ctx, ackee::Query<ackee::Read<ackee::TransformData>, ackee::Read<Boid>> boids,
          ackee::Res<Flock> flock) {
    for (auto [at, boid] : boids) {
        const float speed = length(boid.velocity) / flock->max_speed;
        const ackee::Vec3 tail = at.translation - boid.velocity * 0.22f;
        const ackee::Color color =
            ackee::Color::rgba(0.35f + speed * 0.65f, 0.55f + speed * 0.25f, 1.0f - speed * 0.7f, 1.0f);
        ctx.debug_line(at.translation, tail, color, false);
    }
}
ACKEE_SYSTEM(draw, ackee::post_update, ackee::main_thread);

} // namespace swarm

// ----- The player: a behaviour on an entity with a data component -----------------------------

/// Flies the player over the field with the input's axes; holding Boost widens its repeller.
/// It writes the swarm's counts to globals, which the game's report carries.
class Pilot : public ackee::Component {
    ACKEE_COMPONENT(Pilot)
public:
    ACKEE_PROPERTY(float, speed) = 9.0f;
    ACKEE_PROPERTY(float, boost_radius) = 8.0f;

    void on_tick(float dt) override {
        const float turn = axis("Strafe");
        const float thrust = axis("Thrust");
        const bool boost = action_down("Boost");
        const ackee::Entity me = entity();
        const float s = speed;
        ackee::Transform t = get_transform();
        t.translation.x += turn * s * dt;
        t.translation.z -= thrust * s * dt;
        set_transform(t);
        const float radius = boost ? boost_radius.get() : 4.0f;
        if (Repeller* repeller = data_mut<Repeller>(me)) {
            repeller->radius = radius;
        }
        if (const Flock* flock = resource<Flock>()) {
            set_global("alive", static_cast<double>(flock->alive));
            set_global("hatched", static_cast<double>(flock->hatched));
            set_global("caught", static_cast<double>(flock->caught));
        }
    }
};
ACKEE_REGISTER(Pilot);
