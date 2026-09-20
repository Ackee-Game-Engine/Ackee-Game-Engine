// The tally, in a std::map that outlives the calls.
//
// A foreign module's state is per process, not per world, so a program wanting one tally per
// world would key this on `engine.world_id()`. This sample runs one world.
//
// Note the plain iterator loop: `ackee build` hands a C++ sidecar to the `cc` crate with no
// `-std` flag, so it compiles under the compiler's default standard rather than the C++20
// the engine's own C++ SDK requires. Structured bindings and `auto` would warn here.
#include <map>

namespace {
typedef std::map<long long, long long> Counts;
Counts counts;
}

extern "C" {

/// Counts one opening of `vault` and returns how many times it has now been opened.
long long record(long long vault) {
    return ++counts[vault];
}

/// The vault opened most often, or -1 before any has been.
long long leader() {
    long long best_vault = -1;
    long long best_count = 0;
    for (Counts::const_iterator it = counts.begin(); it != counts.end(); ++it) {
        if (it->second > best_count) {
            best_count = it->second;
            best_vault = it->first;
        }
    }
    return best_vault;
}

/// How many times the leader has been opened.
long long best() {
    long long best_count = 0;
    for (Counts::const_iterator it = counts.begin(); it != counts.end(); ++it) {
        if (it->second > best_count) {
            best_count = it->second;
        }
    }
    return best_count;
}
}
