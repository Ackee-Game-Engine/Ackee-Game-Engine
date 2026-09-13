// Ackee C++ SDK — compiler and language-standard configuration.
//
// The Ackee C++ SDK supports C++20 and newer only. This check must stay the
// first thing any SDK header does, before including standard headers that
// might fail in confusing ways on older standards.
#pragma once

#if defined(_MSVC_LANG)
#  define ACKEE_CPLUSPLUS _MSVC_LANG
#else
#  define ACKEE_CPLUSPLUS __cplusplus
#endif

#if ACKEE_CPLUSPLUS < 202002L
#  error "The Ackee C++ SDK requires C++20 or newer. Set CMAKE_CXX_STANDARD to 20, 23 or 26 (or link ackee::sdk, which does this for you)."
#endif

#if ACKEE_CPLUSPLUS > 202002L
#  define ACKEE_CPP23_OR_NEWER 1
#else
#  define ACKEE_CPP23_OR_NEWER 0
#endif

// Symbols exported from a gameplay module (C ABI entry points).
#if defined(_WIN32)
#  define ACKEE_MODULE_EXPORT __declspec(dllexport)
#else
#  define ACKEE_MODULE_EXPORT __attribute__((visibility("default")))
#endif
