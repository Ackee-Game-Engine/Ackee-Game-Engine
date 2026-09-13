function(ackee_set_warnings target)
    if(MSVC)
        target_compile_options(${target} PRIVATE /W4 /permissive-)
        if(ACKEE_WARNINGS_AS_ERRORS)
            target_compile_options(${target} PRIVATE /WX)
        endif()
    else()
        target_compile_options(${target} PRIVATE -Wall -Wextra -Wpedantic)
        if(ACKEE_WARNINGS_AS_ERRORS)
            target_compile_options(${target} PRIVATE -Werror)
        endif()
    endif()
endfunction()

# Headers: must compile in whatever standard (20/23/26) the build selects.
add_executable(ackee_header_smoke header_smoke.cpp)
target_link_libraries(ackee_header_smoke PRIVATE ackee::sdk)
ackee_set_warnings(ackee_header_smoke)
add_test(NAME ackee_header_smoke COMMAND ackee_header_smoke)

# SDK behaviour against a fake in-process engine (reflection, lifecycle, exceptions).
set(behavior_entry "${CMAKE_CURRENT_BINARY_DIR}/sdk_behavior_module_entry.cpp")
file(GENERATE OUTPUT "${behavior_entry}" CONTENT
"#define ACKEE_MODULE_NAME \"sdk_behavior\"
#include \"${ACKEE_SDK_ROOT}/src/module_entry.cpp\"
")
add_executable(ackee_sdk_behavior sdk_behavior.cpp "${behavior_entry}")
target_link_libraries(ackee_sdk_behavior PRIVATE ackee::sdk)
ackee_set_warnings(ackee_sdk_behavior)
add_test(NAME ackee_sdk_behavior COMMAND ackee_sdk_behavior)

# ackee_add_module() produces a loadable module in every supported standard.
ackee_add_module(ackee_example_module SOURCES example_module.cpp)
ackee_set_warnings(ackee_example_module)

# Modules: `import ackee;` must work when enabled.
if(ACKEE_USE_MODULES)
    add_executable(ackee_module_smoke module_smoke.cpp)
    target_link_libraries(ackee_module_smoke PRIVATE ackee::module)
    ackee_set_warnings(ackee_module_smoke)
    add_test(NAME ackee_module_smoke COMMAND ackee_module_smoke)
endif()

# Negative test: building against the SDK headers as C++17 must fail with the
# SDK's own error message. This target deliberately bypasses ackee::sdk (whose
# cxx_std_20 requirement would otherwise raise the standard) and is only built
# by the test itself.
add_executable(ackee_cpp17_must_fail EXCLUDE_FROM_ALL header_smoke.cpp)
target_include_directories(ackee_cpp17_must_fail PRIVATE ${PROJECT_SOURCE_DIR}/include)
set_target_properties(ackee_cpp17_must_fail PROPERTIES
    CXX_STANDARD 17
    CXX_STANDARD_REQUIRED ON
    CXX_EXTENSIONS OFF)
get_property(ackee_multi_config GLOBAL PROPERTY GENERATOR_IS_MULTI_CONFIG)
if(ackee_multi_config)
    set(ackee_config_args --config $<CONFIG>)
endif()
add_test(NAME ackee_rejects_cpp17
    COMMAND ${CMAKE_COMMAND} --build ${CMAKE_BINARY_DIR} --target ackee_cpp17_must_fail ${ackee_config_args})
set_tests_properties(ackee_rejects_cpp17 PROPERTIES
    PASS_REGULAR_EXPRESSION "requires C\\+\\+20 or newer")
