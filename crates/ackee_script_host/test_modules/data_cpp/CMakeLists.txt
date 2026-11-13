# Phase 26's C++ test module: data components, a resource and systems (built by the host's
# tests/data_systems_cpp.rs), at C++20, 23 and 26 where the compiler has them.
cmake_minimum_required(VERSION 3.28)
project(ackee_data_cpp LANGUAGES CXX)

set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)
find_package(ackee CONFIG REQUIRED PATHS "${CMAKE_CURRENT_LIST_DIR}/../../../../sdk/cpp" NO_DEFAULT_PATH)

ackee_add_module(data_cpp20 SOURCES data.cpp)
set_target_properties(data_cpp20 PROPERTIES CXX_STANDARD 20)

ackee_add_module(data_cpp23 SOURCES data.cpp)
set_target_properties(data_cpp23 PROPERTIES CXX_STANDARD 23)

if("cxx_std_26" IN_LIST CMAKE_CXX_COMPILE_FEATURES)
    ackee_add_module(data_cpp26 SOURCES data.cpp)
    set_target_properties(data_cpp26 PROPERTIES CXX_STANDARD 26)
endif()
