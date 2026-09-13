// Ackee C++ SDK — C++20 named module `ackee`.
//
// The SDK headers are included in the global module fragment and their
// declarations are re-exported, so `#include <ackee/ackee.hpp>` and
// `import ackee;` expose the same entities and can be mixed in one program.
module;

#include <ackee/ackee.hpp>

export module ackee;

export namespace ackee {
using ackee::ApiVersion;
using ackee::api_version;
using ackee::sdk_version;
} // namespace ackee
