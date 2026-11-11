cmake_minimum_required(VERSION 3.28)
project(starter_survival_cpp LANGUAGES CXX)

# Ackee requires C++20 or newer. Set -DCMAKE_CXX_STANDARD=23 (or 26) for a newer standard.
if(NOT CMAKE_CXX_STANDARD)
    set(CMAKE_CXX_STANDARD 20)
endif()
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

find_package(ackee CONFIG REQUIRED PATHS "${CMAKE_CURRENT_LIST_DIR}/../../sdk/cpp" NO_DEFAULT_PATH)

# The source order is the update order: alphabetical, as the Rust module and the graphs.
ackee_add_module(starter_survival_cpp SOURCES
    src/campfire.cpp
    src/director.cpp
    src/shade.cpp
    src/survivor.cpp
    src/tree.cpp)
