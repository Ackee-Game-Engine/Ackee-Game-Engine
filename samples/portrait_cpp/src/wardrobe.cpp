// Cycles the material variants the generator adds over Ada's dress. Same behaviour as Wardrobe
// in samples/portrait_rust/src/lib.rs.
#include "portrait.hpp"

#include <format>

class Wardrobe : public ackee::Component {
    ACKEE_COMPONENT(Wardrobe)
public:
    /// Which of `portrait::outfits` is on.
    ACKEE_PROPERTY(std::uint32_t, outfit) = 0;
    ACKEE_PROPERTY(bool, dressed) = false;

    void on_tick(float /*dt*/) override {
        const ackee::Entity me = entity();
        if (!dressed) {
            dressed = true;
            set_character_variant(me, portrait::outfits[outfit % 2]);
        }
        if (action_pressed("Wardrobe")) {
            outfit = (outfit + 1) % 2;
            const char* worn = portrait::outfits[outfit];
            set_character_variant(me, worn);
            set_status(std::format("Wearing {}", worn));
        }
        set_global("outfit", static_cast<double>(outfit.get()));
    }
};
ACKEE_REGISTER(Wardrobe);
