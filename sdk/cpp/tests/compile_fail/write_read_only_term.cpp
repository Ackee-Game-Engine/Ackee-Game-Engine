// Must not compile: `GlobalTransformData` is read only in a query.
#include <ackee/ackee.hpp>

void pin(ackee::Query<ackee::Write<ackee::GlobalTransformData>> transforms) { (void)transforms; }
ACKEE_SYSTEM(pin, ackee::update);

int main() { return 0; }
