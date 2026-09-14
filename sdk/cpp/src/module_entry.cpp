// Ackee C++ SDK — module entry point.
//
// `ackee_add_module()` compiles this file into every module with ACKEE_MODULE_NAME
// defined. It exports the single function the engine looks for: `ackee_module_init` in a
// shared library, or `ackee_module_init_<name>` (ACKEE_MODULE_STATIC_INIT) in a static library
// linked into a player.
#include <ackee/ackee.hpp>

#if !defined(ACKEE_MODULE_NAME)
#error "ACKEE_MODULE_NAME must be defined; build modules with ackee_add_module() from the Ackee CMake package."
#endif

#if defined(ACKEE_MODULE_STATIC_INIT)
extern "C" const AckeeModuleDesc* ACKEE_MODULE_STATIC_INIT(const AckeeApi* api) noexcept {
#else
extern "C" ACKEE_MODULE_EXPORT const AckeeModuleDesc* ackee_module_init(const AckeeApi* api) noexcept {
#endif
    try {
        return ::ackee::detail::build_module_desc(api, ACKEE_MODULE_NAME);
    } catch (...) {
        return nullptr;
    }
}
