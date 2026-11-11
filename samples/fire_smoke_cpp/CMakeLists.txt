cmake_minimum_required(VERSION 3.28)
project(fire_smoke_cpp LANGUAGES CXX)

if(NOT CMAKE_CXX_STANDARD)
    set(CMAKE_CXX_STANDARD 20)
endif()
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

find_package(ackee CONFIG REQUIRED PATHS "${CMAKE_CURRENT_LIST_DIR}/../../sdk/cpp" NO_DEFAULT_PATH)

# The one component; it matches samples/fire_smoke_rust/src/lib.rs so both run identically.
ackee_add_module(fire_smoke_cpp SOURCES
    src/stoker.cpp)
