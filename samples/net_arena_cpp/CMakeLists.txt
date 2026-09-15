cmake_minimum_required(VERSION 3.28)
project(net_arena_cpp LANGUAGES CXX)

if(NOT CMAKE_CXX_STANDARD)
    set(CMAKE_CXX_STANDARD 20)
endif()
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

find_package(ackee CONFIG REQUIRED PATHS "${CMAKE_CURRENT_LIST_DIR}/../../sdk/cpp" NO_DEFAULT_PATH)

# The module is named `net_arena`, like samples/net_arena_rust's: networked machines agree on
# component types by their qualified names, so a C++ server can take Rust clients and back.
# Components register (and update) in this order, the same as the Rust module's list.
ackee_add_module(net_arena_cpp NAME net_arena SOURCES
    src/game_mode.cpp
    src/player.cpp
    src/pickup.cpp
    src/arena_camera.cpp)
