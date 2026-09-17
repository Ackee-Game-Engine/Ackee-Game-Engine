cmake_minimum_required(VERSION 3.28)
project(warehouse_cpp LANGUAGES CXX)

if(NOT CMAKE_CXX_STANDARD)
    set(CMAKE_CXX_STANDARD 20)
endif()
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

find_package(ackee CONFIG REQUIRED PATHS "${CMAKE_CURRENT_LIST_DIR}/../../sdk/cpp" NO_DEFAULT_PATH)

# Components register in this order, which is also the order they update in; it matches the
# list in samples/warehouse_rust/src/lib.rs so both run identically.
ackee_add_module(warehouse_cpp SOURCES
    src/warehouse.cpp
    src/fly_through.cpp
    src/forklift.cpp
    src/conveyor.cpp
    src/warehouse_hud.cpp)
