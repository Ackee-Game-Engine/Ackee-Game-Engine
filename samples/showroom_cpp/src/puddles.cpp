// Standing water that spreads and shrinks. The entity is a hinge with the puddle planes as its
// children, and this scales it, so the water grows and drains on a cycle. Same behaviour as
// Puddles in samples/showroom_rust/src/lib.rs.
//
// The roadmap called for a roughness map this animated, which would want an ABI call for
// writing a material and there isn't one yet. Scaling the water is the same thing as far as the
// reflections are concerned: the room slides across the puddles as they grow.
#include <ackee/ackee.hpp>

#include <cmath>
#include <numbers>

class Puddles : public ackee::Component {
    ACKEE_COMPONENT(Puddles)
public:
    // Seconds for a full cycle: dry, full, dry again.
    ACKEE_PROPERTY(float, seconds) = 9.0f;
    // How wide the water gets, as a scale on the puddle planes.
    ACKEE_PROPERTY(float, max_scale) = 5.5f;
    // The smallest it shrinks to. Never zero: a plane of scale 0 is a degenerate triangle, and
    // a structure built over one is a structure over nothing.
    ACKEE_PROPERTY(float, min_scale) = 0.4f;

    void on_tick(float) override {
        const float fullness = this->fullness(static_cast<float>(elapsed()));
        const float scale = min_scale + (max_scale - min_scale) * fullness;
        // The children are the water; the hinge itself has no mesh, so scaling it scales them.
        ackee::Transform puddles = get_transform();
        puddles.scale = ackee::Vec3{scale, 1.0f, scale};
        set_transform(puddles);
        set_global("puddles", static_cast<double>(fullness));
    }

private:
    // How full the water is at `seconds`, from 0 (dry) to 1 (full). A cosine, so it does not
    // snap from draining to filling.
    float fullness(float elapsed_seconds) const {
        constexpr float kTau = 2.0f * std::numbers::pi_v<float>;
        const float phase = elapsed_seconds / std::max(seconds.get(), 0.1f) * kTau;
        return 0.5f - 0.5f * std::cos(phase);
    }
};
ACKEE_REGISTER(Puddles);
