cmake_minimum_required(VERSION 3.28)
project(demo_cpp LANGUAGES CXX)

if(NOT CMAKE_CXX_STANDARD)
    set(CMAKE_CXX_STANDARD 20)
endif()
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

find_package(ackee CONFIG REQUIRED PATHS "${CMAKE_CURRENT_LIST_DIR}/../../sdk/cpp" NO_DEFAULT_PATH)

ackee_add_module(demo_cpp SOURCES
    src/player_controller.cpp
    src/camera_follow.cpp
    src/pickup.cpp
    src/score_manager.cpp)
