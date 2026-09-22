cmake_minimum_required(VERSION 3.28)
project(seasons_cpp LANGUAGES CXX)

if(NOT CMAKE_CXX_STANDARD)
    set(CMAKE_CXX_STANDARD 20)
endif()
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

find_package(ackee CONFIG REQUIRED PATHS "${CMAKE_CURRENT_LIST_DIR}/../../sdk/cpp" NO_DEFAULT_PATH)

# Components register in this order, which is also the order they update in; it matches the list
# in samples/seasons_rust/src/lib.rs so both run the frame the same way round. The day is read
# before the forecast changes it, and the HUD is last because it draws what the other four have
# just written.
ackee_add_module(seasons_cpp SOURCES
    src/day_cycle.cpp
    src/forecast.cpp
    src/walker.cpp
    src/lightning.cpp
    src/hud.cpp)
