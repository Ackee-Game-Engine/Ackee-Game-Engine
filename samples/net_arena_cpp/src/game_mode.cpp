// Runs the match: spawns players and draws the HUD.
// Same behaviour as GameMode in samples/net_arena_rust/src/lib.rs.
#include "arena.hpp"

#include <string>

class GameMode : public ackee::Component {
    ACKEE_COMPONENT(GameMode)
public:
    // The next spawn point to hand out.
    ACKEE_PROPERTY(std::int32_t, next_slot) = 0;

    void on_begin_play() override {
        const ackee::NetMode mode = net_mode();
        if (mode == ackee::NetMode::Standalone || mode == ackee::NetMode::ListenServer) {
            spawn_player(ackee::net_server);
        }
    }

    void on_client_connected(std::uint32_t client) override { spawn_player(client); }

    void on_tick(float) override {
        const ackee::Vec2 screen = ui_screen_size();
        const ackee::Color white = ackee::Color::rgb(1.0f, 1.0f, 1.0f);
        if (global("has_view") > 0.5) {
            const std::string text = "Health " + std::to_string(static_cast<std::int32_t>(global("my_health"))) +
                                     "   Score " + std::to_string(static_cast<std::int32_t>(global("my_score")));
            ui_text({16.0f, 16.0f}, 24.0f, text, white, ackee::Align::Left);
            ui_text({screen.x * 0.5f, screen.y * 0.5f - 12.0f}, 24.0f, "+", white, ackee::Align::Center);
        } else {
            const std::string_view text =
                net_mode() == ackee::NetMode::DedicatedServer ? "Dedicated server" : "Waiting to spawn";
            ui_text({16.0f, 16.0f}, 24.0f, text, white, ackee::Align::Left);
        }
    }

private:
    void spawn_player(std::uint32_t owner) {
        if (net_spawn("prefabs/player.ron", arena::spawn_point(next_slot), owner)) {
            next_slot += 1;
        }
    }
};
ACKEE_REGISTER(GameMode);
