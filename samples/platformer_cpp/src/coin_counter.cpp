// The coins taken, on screen. Same behaviour as CoinCounter in
// samples/platformer_rust/src/lib.rs.
#include <ackee/ackee.hpp>

#include <format>

class CoinCounter : public ackee::Component {
    ACKEE_COMPONENT(CoinCounter)
public:
    void on_tick(float) override {
        const int coins = static_cast<int>(global("coins"));
        // Inside the safe area: clear of a phone's notch and rounded corners.
        const ackee::Insets safe = safe_area();
        ui_text({28.0f + safe.left, 20.0f + safe.top}, 32.0f, std::format("COINS {:02}", coins), ackee::Color::rgba(1.0f, 0.85f, 0.3f, 1.0f),
                ackee::Align::Left);
    }
};
ACKEE_REGISTER(CoinCounter);
