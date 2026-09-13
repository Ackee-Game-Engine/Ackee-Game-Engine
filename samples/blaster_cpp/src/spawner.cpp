// Drops asteroids from the top of the screen, faster as time goes on.
// Same behaviour as Spawner in samples/blaster_rust/src/lib.rs.
#include <ackee/ackee.hpp>

#include <algorithm>

class Spawner : public ackee::Component {
    ACKEE_COMPONENT(Spawner)
public:
    ACKEE_PROPERTY(float, interval) = 1.1f;
    ACKEE_PROPERTY(float, min_interval) = 0.35f;
    ACKEE_PROPERTY(float, timer) = 0.6f;
    ACKEE_PROPERTY(float, elapsed) = 0.0f;

    void on_tick(float dt) override {
        if (global("game_over") > 0.5) {
            return;
        }
        elapsed += dt;
        timer -= dt;
        if (timer <= 0.0f) {
            const float x = random_range(-14.0f, 14.0f);
            spawn_prefab("prefabs/asteroid.ron", ackee::Transform::from_xyz(x, 10.5f, 0.0f));
            timer = std::max(interval - elapsed * 0.02f, min_interval.get());
        }
    }
};
ACKEE_REGISTER(Spawner);
