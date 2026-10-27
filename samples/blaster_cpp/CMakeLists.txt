cmake_minimum_required(VERSION 3.28)
project(blaster_cpp LANGUAGES CXX)

if(NOT CMAKE_CXX_STANDARD)
    set(CMAKE_CXX_STANDARD 20)
endif()
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

find_package(ackee CONFIG REQUIRED PATHS "${CMAKE_CURRENT_LIST_DIR}/../../sdk/cpp" NO_DEFAULT_PATH)

# Components register in this order, which is also the order they update in; it matches
# the list in samples/blaster_rust/src/lib.rs so both play identically.
ackee_add_module(blaster_cpp SOURCES
    src/ship.cpp
    src/asteroid.cpp
    src/laser.cpp
    src/spawner.cpp
    src/hud.cpp)

# The HUD's layout (Phase 82), which the Rust module includes too: `hud_layout.hpp`.
ackee_embed_text(blaster_cpp FILE ../blaster_assets/ui/hud.ui.ron NAME hud_layout)
