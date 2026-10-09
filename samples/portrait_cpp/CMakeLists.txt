cmake_minimum_required(VERSION 3.28)
project(portrait_cpp LANGUAGES CXX)

if(NOT CMAKE_CXX_STANDARD)
    set(CMAKE_CXX_STANDARD 20)
endif()
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

find_package(ackee CONFIG REQUIRED PATHS "${CMAKE_CURRENT_LIST_DIR}/../../sdk/cpp" NO_DEFAULT_PATH)

# Components register in this order, which is also the order they update in; it matches the
# list in samples/portrait_rust/src/lib.rs so both run identically. The camera moves first
# because the look-at aims at where it has just gone, and the knockdown runs before the stroll
# because the stroll asks whether she is down.
ackee_add_module(portrait_cpp SOURCES
    src/portrait_camera.cpp
    src/performance.cpp
    src/look_at.cpp
    src/wardrobe.cpp
    src/knockdown.cpp
    src/stroll.cpp
    src/fan_spin.cpp
    src/reach.cpp)
