cmake_minimum_required(VERSION 3.28)

project(ackee_sdk VERSION 0.1.0 LANGUAGES CXX)

option(ACKEE_USE_MODULES "Build the `ackee` C++20 named module (requires Ninja or Visual Studio 17.8+)" OFF)
option(ACKEE_BUILD_TESTS "Build the SDK smoke tests" ${PROJECT_IS_TOP_LEVEL})
option(ACKEE_WARNINGS_AS_ERRORS "Treat compiler warnings as errors in SDK tests" OFF)

# --- ackee::sdk (header-only) ------------------------------------------------
add_library(ackee_sdk INTERFACE)
add_library(ackee::sdk ALIAS ackee_sdk)
target_include_directories(ackee_sdk INTERFACE
    $<BUILD_INTERFACE:${CMAKE_CURRENT_SOURCE_DIR}/include>
    $<INSTALL_INTERFACE:include>)
# C++20 is the minimum. Consumers may raise it to 23 or 26.
target_compile_features(ackee_sdk INTERFACE cxx_std_20)

# --- ackee::module (optional `import ackee;`) --------------------------------
if(ACKEE_USE_MODULES)
    add_library(ackee_module)
    add_library(ackee::module ALIAS ackee_module)
    target_sources(ackee_module PUBLIC
        FILE_SET CXX_MODULES
        BASE_DIRS ${CMAKE_CURRENT_SOURCE_DIR}/modules
        FILES ${CMAKE_CURRENT_SOURCE_DIR}/modules/ackee.cppm)
    target_link_libraries(ackee_module PUBLIC ackee::sdk)
endif()

if(ACKEE_BUILD_TESTS)
    enable_testing()
    add_subdirectory(tests)
endif()
