# The C++ twin of samples/level_tools_extension (Phase 47e): the same panel, inspector, gizmo
# and menu item for a `tools.Spawner` component, through <ackee/editor.hpp>.
cmake_minimum_required(VERSION 3.28)
project(level_tools_extension_cpp LANGUAGES CXX)

if(NOT CMAKE_CXX_STANDARD)
    set(CMAKE_CXX_STANDARD 20)
endif()
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

# The panel's heading, which is how the editor's tests see a hot reload take.
set(ACKEE_EXTENSION_VARIANT "" CACHE STRING "The Level Tools panel's heading")

find_package(ackee CONFIG REQUIRED PATHS "${CMAKE_CURRENT_LIST_DIR}/../../sdk/cpp" NO_DEFAULT_PATH)

ackee_add_editor_extension(level_tools_extension_cpp SOURCES src/level_tools.cpp)
if(ACKEE_EXTENSION_VARIANT)
    target_compile_definitions(level_tools_extension_cpp PRIVATE
        ACKEE_EXTENSION_VARIANT="${ACKEE_EXTENSION_VARIANT}")
endif()
