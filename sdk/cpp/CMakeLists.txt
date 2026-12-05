cmake_minimum_required(VERSION 3.28)

# The oldest macOS Ackee runs on (ackee_project::MACOS_MINIMUM). It has to be set before
# project(); other platforms ignore it.
if(NOT DEFINED CMAKE_OSX_DEPLOYMENT_TARGET AND NOT DEFINED ENV{MACOSX_DEPLOYMENT_TARGET})
    set(CMAKE_OSX_DEPLOYMENT_TARGET "26.0" CACHE STRING "Oldest macOS the build runs on")
endif()

project(ackee_sdk VERSION 0.1.0 LANGUAGES CXX)

option(ACKEE_USE_MODULES "Build the `ackee` C++20 named module (requires Ninja or Visual Studio 17.8+)" OFF)
option(ACKEE_BUILD_TESTS "Build the SDK tests" ${PROJECT_IS_TOP_LEVEL})
option(ACKEE_WARNINGS_AS_ERRORS "Treat compiler warnings as errors in SDK tests" OFF)

# ackee::sdk (header-only) and ackee_add_module()
include("${CMAKE_CURRENT_SOURCE_DIR}/cmake/AckeeSdk.cmake")

# ackee::module (optional `import ackee;`)
if(ACKEE_USE_MODULES)
    add_library(ackee_module)
    add_library(ackee::module ALIAS ackee_module)
    target_sources(ackee_module PUBLIC
        FILE_SET CXX_MODULES
        BASE_DIRS ${CMAKE_CURRENT_SOURCE_DIR}/modules
        FILES ${CMAKE_CURRENT_SOURCE_DIR}/modules/ackee.cppm)
    target_link_libraries(ackee_module PUBLIC ackee::sdk)
    # In place of ease.hpp's and mathf.hpp's GCC optimize pragmas, which GCC 14 cannot write
    # into a module: no fused multiply-adds, so the maths keeps the Rust SDK's bits.
    target_compile_options(ackee_module PUBLIC $<$<CXX_COMPILER_ID:GNU>:-ffp-contract=off>)
endif()

if(ACKEE_BUILD_TESTS)
    enable_testing()
    add_subdirectory(tests)
endif()
