// The status line: what the gallery holds and where the camera is in it. Same text as
// GalleryHud in samples/gallery_rust/src/lib.rs, which the parity run compares.
#include <ackee/ackee.hpp>

#include <cstdio>

class GalleryHud : public ackee::Component {
    ACKEE_COMPONENT(GalleryHud)
public:
    void on_tick(float) override {
        char text[64];
        std::snprintf(text, sizeof(text), "%lld statues | camera z %.0f m",
                      static_cast<long long>(global("statues")), global("camera_z"));
        set_status(text);
    }
};
ACKEE_REGISTER(GalleryHud);
