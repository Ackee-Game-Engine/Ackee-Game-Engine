cmake_minimum_required(VERSION 3.28)
project(harbour_cpp LANGUAGES CXX)

if(NOT CMAKE_CXX_STANDARD)
    set(CMAKE_CXX_STANDARD 20)
endif()
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

find_package(ackee CONFIG REQUIRED PATHS "${CMAKE_CURRENT_LIST_DIR}/../../sdk/cpp" NO_DEFAULT_PATH)

ackee_add_module(harbour_cpp SOURCES
    src/sailor.cpp
    src/harbourmaster.cpp
    src/harbour_camera.cpp)
