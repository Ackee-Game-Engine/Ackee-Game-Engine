# find_package(ackee CONFIG REQUIRED PATHS <engine>/sdk/cpp) -> ackee::sdk, ackee_add_module()
include("${CMAKE_CURRENT_LIST_DIR}/cmake/AckeeSdk.cmake")
set(ackee_FOUND TRUE)
