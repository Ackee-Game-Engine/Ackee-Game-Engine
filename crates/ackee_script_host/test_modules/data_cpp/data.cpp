// Phase 26's C++ test module: the same data components, resource and systems as `data_rust`,
// so the two languages can be held to the same results.
#include <ackee/ackee.hpp>

#include <cstdint>

struct Velocity {
    ackee::Vec3 value{};
};
ACKEE_DATA(Velocity, value);

struct Health {
    float hp = 100.0f;
    float max = 100.0f;
};
ACKEE_DATA(Health, hp, max);
ACKEE_DATA_FIELD(Health, max, ackee::replicated);

struct Target {
    ackee::Entity entity{};
};
ACKEE_DATA(Target, entity);

struct Spawner {
    std::uint32_t remaining = 0;
};
ACKEE_DATA(Spawner, remaining);

struct Lifetime {
    float seconds = 0.0f;
};
ACKEE_DATA(Lifetime, seconds);

struct Charge {
    float level = 0.0f;
};
ACKEE_DATA(Charge, level);

struct Tally {
    std::uint32_t changed = 0;
    std::uint32_t spawned = 0;
    std::uint32_t capped = 0;
};
ACKEE_RESOURCE(Tally, changed, spawned, capped);

// A game's typed state kept across scene changes (Phase 87d), as `data_rust`'s `Totals`.
struct Totals {
    std::uint32_t best = 0;
    std::uint32_t runs = 0;
};
ACKEE_RESOURCE_PERSISTENT(Totals, best, runs);

void integrate(ackee::SystemCtx& ctx, ackee::Query<ackee::Write<ackee::TransformData>, ackee::Read<Velocity>> movers) {
    const float dt = ctx.delta_seconds();
    for (auto [transform, velocity] : movers) {
        transform.translation += velocity.value * dt;
    }
}
ACKEE_SYSTEM(integrate, ackee::fixed_update, ackee::predicted);

void decay(ackee::SystemCtx& ctx, ackee::Query<ackee::Write<Health>> healths) {
    const float dt = ctx.delta_seconds();
    for (auto [health] : healths) {
        health.hp -= dt;
    }
}
ACKEE_SYSTEM(decay, ackee::update, ackee::parallel_system);

void count(ackee::ResMut<Tally> tally, ackee::Query<ackee::Entity, ackee::Changed<Health>> changed) {
    std::uint32_t n = 0;
    for ([[maybe_unused]] auto [entity] : changed) {
        ++n;
    }
    tally->changed += n;
}
ACKEE_SYSTEM(count, ackee::update, ackee::after("decay"));

void spawn_children(ackee::Commands& commands, ackee::ResMut<Tally> tally,
                    ackee::Query<ackee::Entity, ackee::Write<Spawner>> spawners) {
    for (auto [entity, spawner] : spawners) {
        if (spawner.remaining == 0) {
            continue;
        }
        spawner.remaining -= 1;
        const ackee::Entity child = commands.spawn(Health{}, Target{entity}, Lifetime{0.25f});
        commands.spawn(Target{child});
        tally->spawned += 2;
    }
}
ACKEE_SYSTEM(spawn_children, ackee::update);

void expire(ackee::SystemCtx& ctx, ackee::Commands& commands, ackee::Query<ackee::Entity, ackee::Write<Lifetime>> lives) {
    const float dt = ctx.delta_seconds();
    for (auto [entity, life] : lives) {
        life.seconds -= dt;
        if (life.seconds <= 0.0f) {
            commands.despawn(entity);
        }
    }
}
ACKEE_SYSTEM(expire, ackee::update);

void census(ackee::SystemCtx& ctx, ackee::Query<ackee::Entity, ackee::Read<Target>> targets) {
    std::uint32_t seen = 0;
    for ([[maybe_unused]] auto [entity, target] : targets) {
        ++seen;
    }
    if (seen > 1000) {
        ctx.log(ackee::LogLevel::Warn, "too many targets");
    }
}
ACKEE_SYSTEM(census, ackee::post_update, ackee::main_thread);

// Caps every charge at 1, writing only the ones above it: a `Marked` term stamps a row changed
// only when it is written through.
void cap(ackee::Query<ackee::Marked<Charge>> charges) {
    for (auto [charge] : charges) {
        if (charge->level > 1.0f) {
            charge.write().level = 1.0f;
        }
    }
}
ACKEE_SYSTEM(cap, ackee::update);

void capped(ackee::ResMut<Tally> tally, ackee::Query<ackee::Entity, ackee::Changed<Charge>> changed) {
    std::uint32_t n = 0;
    for ([[maybe_unused]] auto [entity] : changed) {
        ++n;
    }
    tally->capped += n;
}
ACKEE_SYSTEM(capped, ackee::update, ackee::after("cap"));

// Sends every even-numbered crowd agent to one place: a crowd's agents as data (Phase 67a).
void regroup(ackee::Query<ackee::Write<ackee::CrowdAgentData>> agents) {
    for (auto [agent] : agents) {
        if (agent.slot % 2u == 0u) {
            agent.goal = ackee::Vec2{0.0f, 25.0f};
        }
    }
}
ACKEE_SYSTEM(regroup, ackee::fixed_update);

// The trigger systems (ABI 1.58), as `data_rust`'s.
struct Pulse {
    std::uint32_t beats = 0;
};
ACKEE_DATA(Pulse, beats);

struct Ping {
    std::uint32_t amount = 0;
};

struct Heard {
    std::uint32_t pings = 0;
    std::uint32_t ping_runs = 0;
    std::uint32_t amount = 0;
    std::uint32_t unnamed = 0;
    std::uint32_t echoes = 0;
    std::uint32_t fresh = 0;
    std::uint32_t beats = 0;
    std::uint32_t beat_runs = 0;
    std::uint32_t gone = 0;
};
ACKEE_RESOURCE(Heard, pings, ping_runs, amount, unnamed, echoes, fresh, beats, beat_runs, gone);

void on_ping(ackee::Events events, ackee::ResMut<Heard> heard, ackee::Commands& commands) {
    heard->ping_runs += 1;
    for (const ackee::SystemEvent event : events) {
        const std::uint32_t amount = event.data<Ping>().value_or(Ping{}).amount;
        heard->pings += 1;
        heard->amount += amount;
        heard->unnamed += event.entity() == ackee::Entity{} ? 1u : 0u;
        commands.send_event(event.entity(), "echo", Ping{amount * 2u});
    }
}
ACKEE_SYSTEM(on_ping, ackee::update, ackee::on_event("ping"));

void on_echo(ackee::Events events, ackee::ResMut<Heard> heard) {
    for (const ackee::SystemEvent event : events) {
        heard->echoes += event.data<Ping>().value_or(Ping{}).amount;
    }
}
ACKEE_SYSTEM(on_echo, ackee::post_update, ackee::on_event("echo"));

void on_fresh(ackee::Events events, ackee::ResMut<Heard> heard) {
    heard->fresh += static_cast<std::uint32_t>(events.size());
}
ACKEE_SYSTEM(on_fresh, ackee::update, ackee::on_added<Pulse>());

void on_beat(ackee::ResMut<Heard> heard, ackee::Query<ackee::Read<Pulse>, ackee::Changed<Pulse>> changed) {
    heard->beat_runs += 1;
    for (auto [pulse] : changed) {
        heard->beats += pulse.beats;
    }
}
ACKEE_SYSTEM(on_beat, ackee::update, ackee::on_changed<Pulse>());

void on_gone(ackee::Events events, ackee::ResMut<Heard> heard) {
    heard->gone += static_cast<std::uint32_t>(events.size());
}
ACKEE_SYSTEM(on_gone, ackee::update, ackee::on_removed<Pulse>());

/// A behaviour reaching data by type, as `data_rust`'s `Medic` does.
class Medic : public ackee::Component {
    ACKEE_COMPONENT(Medic)
public:
    ACKEE_PROPERTY(std::uint32_t, ticks) = 0;
    ACKEE_PROPERTY(float, seen_hp) = 0.0f;
    ACKEE_PROPERTY(std::int32_t, best) = 0;

    void on_tick(float) override {
        const ackee::Entity me = entity();
        ticks = ticks + 1;
        if (const Health* health = data<Health>(me)) {
            seen_hp = health->hp;
        }
        if (ticks == 1u) {
            if (Health* health = data_mut<Health>(me)) {
                health->hp *= 0.5f;
            }
            insert_data(me, Velocity{{1.0f, 0.0f, 0.0f}});
            if (Tally* tally = resource_mut<Tally>()) {
                tally->spawned += 1000;
            }
        }
        if (ticks == 2u) {
            // A persistent value named as a resource's field is that field (Phase 87d).
            persist("Totals.best", ackee::PersistValue{std::int64_t{11}});
            if (const auto value = persisted("Totals.best"); value && std::holds_alternative<std::int64_t>(*value)) {
                best = static_cast<std::int32_t>(std::get<std::int64_t>(*value));
            }
        }
        if (ticks == 3u) {
            remove_data<Velocity>(me);
        }
    }
};
ACKEE_REGISTER(Medic);

/// A behaviour moving its own transform as `integrate` moves a mover's.
class Walker : public ackee::Component {
    ACKEE_COMPONENT(Walker)
public:
    ACKEE_PROPERTY(ackee::Vec3, velocity);

    void on_fixed_tick(float step) override {
        auto t = get_local_transform();
        t.translation += velocity.get() * step;
        set_local_transform(t);
    }

    void scale(float factor) { velocity = velocity.get() * factor; }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(scale, ackee::params("factor")))
};
ACKEE_REGISTER(Walker);

ACKEE_RULE_FUNCTION(bump, (std::uint32_t amount), ackee::params("amount")) {
    std::uint32_t carried = 0;
    for (const ackee::SystemEvent event : events()) {
        if (const auto ping = event.data<Ping>()) {
            carried += ping->amount;
        }
    }
    if (Pulse* pulse = data_mut<Pulse>(entity())) {
        pulse->beats += amount + carried;
    }
}

ACKEE_RULE_FUNCTION(note, (std::uint32_t by, bool loud, std::string name), ackee::params("by", "loud", "name")) {
    if (Heard* heard = resource_mut<Heard>()) {
        heard->pings += by + (loud ? 1u : 0u) + static_cast<std::uint32_t>(name.size());
    }
}

/// Observes data components coming and going, as `data_rust`'s `Watcher` does.
class Watcher : public ackee::Component {
    ACKEE_COMPONENT(Watcher)
public:
    ACKEE_PROPERTY(std::int32_t, added) = 0;
    ACKEE_PROPERTY(std::int32_t, removed) = 0;
    ACKEE_PROPERTY(ackee::Entity, subject);

    void seen(ackee::Entity who) {
        added = added + 1;
        subject = who;
    }
    void lost(ackee::Entity who) {
        removed = removed + 1;
        subject = who;
    }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(seen, ackee::params("subject")),
                    ACKEE_FUNCTION(lost, ackee::params("subject")))
};
ACKEE_REGISTER(Watcher);
