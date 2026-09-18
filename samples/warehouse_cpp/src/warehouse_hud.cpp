// The status line: what the warehouse holds and where the camera is in it. Same text as
// WarehouseHud in samples/warehouse_rust/src/lib.rs, which the parity run compares.
#include <ackee/ackee.hpp>

#include <cstdio>

class WarehouseHud : public ackee::Component {
    ACKEE_COMPONENT(WarehouseHud)
public:
    void on_tick(float) override {
        char text[64];
        std::snprintf(text, sizeof(text), "%lld props | camera z %.0f m",
                      static_cast<long long>(global("props")), global("camera_z"));
        set_status(text);
    }
};
ACKEE_REGISTER(WarehouseHud);
