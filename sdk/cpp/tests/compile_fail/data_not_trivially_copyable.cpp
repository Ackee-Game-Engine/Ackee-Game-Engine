// Must not compile: a data component is moved by copying its bytes, so it must be trivially
// copyable; a std::string member owns memory.
#include <ackee/ackee.hpp>

#include <string>

struct Named {
    std::string label;
};
ACKEE_DATA(Named, label);

int main() { return 0; }
