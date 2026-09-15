cmake_minimum_required(VERSION 3.28)
project(graph_interop_cpp LANGUAGES CXX)

if(NOT CMAKE_CXX_STANDARD)
    set(CMAKE_CXX_STANDARD 20)
endif()
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

find_package(ackee CONFIG REQUIRED PATHS "${CMAKE_CURRENT_LIST_DIR}/../../sdk/cpp" NO_DEFAULT_PATH)

# The door graphs in samples/graph_interop_assets/graphs load after this module (see
# [[graphs]] in ackee.toml).
ackee_add_module(graph_interop_cpp SOURCES
    src/keypad.cpp)
