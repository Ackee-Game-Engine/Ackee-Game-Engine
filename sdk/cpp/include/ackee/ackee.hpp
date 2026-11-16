// Ackee C++ SDK — umbrella header.
//
//     #include <ackee/ackee.hpp>
//
//     class Spinner : public ackee::Component {
//         ACKEE_COMPONENT(Spinner)
//     public:
//         ACKEE_PROPERTY(float, degrees_per_second) = 90.0f;
//         void on_tick(float dt) override {
//             transform().rotate_y(degrees_per_second * dt * 3.14159265f / 180.0f);
//         }
//     };
//     ACKEE_REGISTER(Spinner);
//
// Build the module with `ackee_add_module(<name> SOURCES ...)` from the SDK's CMake package.
#pragma once

#include "config.hpp"
#include "core.hpp"
#include "data.hpp"
#include "ease.hpp"
#include "mathf.hpp"
#include "strings.hpp"
#include "macros.hpp"
#include "math.hpp"
#include "version.hpp"
#include "widgets.hpp"
#include "layout.hpp"
