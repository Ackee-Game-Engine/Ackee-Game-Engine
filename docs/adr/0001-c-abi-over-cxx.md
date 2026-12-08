# ADR 0001: Stable C ABI for gameplay modules (not a transpiler, not `cxx`)

- **Status:** Accepted
- **Date:** 2026-09-12

## Context
Developers should be able to write gameplay in C++ without learning Rust, and Rust developers should keep full access. We considered three options:
1. **Translating C++ source to Rust.** Arbitrary C++ (templates, inheritance, manual lifetimes, UB-dependent code) doesn't map cleanly to safe Rust. Such a tool would be enormous, incomplete, and would produce code nobody wants to maintain.
2. **`cxx` / `autocxx` bindings.** These are safe and ergonomic, but both sides must be compiled together with matching toolchains. They don't give an ABI that separately built, hot-reloadable DLLs can target.
3. **A versioned C ABI with idiomatic SDKs on top.** Every compiler (MSVC, Clang, GCC) and Rust can target it, and it lets modules be built separately and hot-reloaded.

## Decision
Use option 3.
- The engine exposes an `extern "C"` function table (`AckeeApi`, versioned by its `abi_major`, `abi_minor` and `struct_size` fields) defined in `ackee_script_api`, and cbindgen generates `ackee_api.h` from it.
- The C++ SDK (C++20+) and the Rust SDK (edition 2024+) wrap this ABI in idiomatic APIs.
- Only handles, POD structs and function pointers cross the boundary.
- Panics and exceptions are caught on their own side of the boundary.

## Consequences
- **Good:** hot reload for both languages; engine and game build independently; a module built as C++20, 23 or 26 loads into the same engine.
- **Good:** easier bindings for other languages later.
- **Cost:** every engine feature exposed to gameplay needs a C function plus wrappers in both SDKs. We reduce this with codegen (cbindgen, macros).
- **Cost:** an indirect call per API call in dylib mode. Static linking (ADR 0016) doesn't remove it: a linked module still calls through the table. Calling the engine directly is planned as Phase 118.
- A restricted C++→Rust conversion tool remains possible later as a separate, optional utility.
