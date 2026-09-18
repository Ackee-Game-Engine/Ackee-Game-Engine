cmake_minimum_required(VERSION 3.28)
project(gallery_cpp LANGUAGES CXX)

if(NOT CMAKE_CXX_STANDARD)
    set(CMAKE_CXX_STANDARD 20)
endif()
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

find_package(ackee CONFIG REQUIRED PATHS "${CMAKE_CURRENT_LIST_DIR}/../../sdk/cpp" NO_DEFAULT_PATH)

# Components register in this order, which is also the order they update in; it matches the
# list in samples/gallery_rust/src/lib.rs so both run identically.
ackee_add_module(gallery_cpp SOURCES
    src/gallery.cpp
    src/turntable.cpp
    src/spotlight.cpp
    src/curator.cpp
    src/gallery_hud.cpp)
