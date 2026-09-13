# C++ probe modules for ackee_script_host tests (built by tests/cpp_modules.rs).
cmake_minimum_required(VERSION 3.28)
project(ackee_probe_cpp LANGUAGES CXX)

set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)
find_package(ackee CONFIG REQUIRED PATHS "${CMAKE_CURRENT_LIST_DIR}/../../../../sdk/cpp" NO_DEFAULT_PATH)

ackee_add_module(probe_cpp20 SOURCES probe.cpp)
set_target_properties(probe_cpp20 PROPERTIES CXX_STANDARD 20)

ackee_add_module(probe_cpp23 SOURCES probe.cpp)
set_target_properties(probe_cpp23 PROPERTIES CXX_STANDARD 23)

# Same module name as probe_cpp20, different behaviour: used to test hot reload.
ackee_add_module(probe_cpp20_b NAME probe_cpp20 SOURCES probe.cpp)
set_target_properties(probe_cpp20_b PROPERTIES CXX_STANDARD 20)
target_compile_definitions(probe_cpp20_b PRIVATE PROBE_VARIANT_B=1)
