cmake_minimum_required(VERSION 3.28)
project(spinner_cpp LANGUAGES CXX)

# C++20 is the minimum; set -DCMAKE_CXX_STANDARD=23 (or 26) to use a newer standard.
if(NOT CMAKE_CXX_STANDARD)
    set(CMAKE_CXX_STANDARD 20)
endif()
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

find_package(ackee CONFIG REQUIRED PATHS "${CMAKE_CURRENT_LIST_DIR}/../../sdk/cpp" NO_DEFAULT_PATH)

ackee_add_module(spinner_cpp SOURCES src/spinner.cpp)
