// Must not compile: one term writes `Health` and another of the system's terms reaches it.
#include <ackee/ackee.hpp>

struct Health {
    float hp = 100.0f;
};
ACKEE_DATA(Health, hp);

void heal(ackee::Query<ackee::Write<Health>> writers, ackee::Query<ackee::Read<Health>> readers) {
    (void)writers;
    (void)readers;
}
ACKEE_SYSTEM(heal, ackee::update);

int main() { return 0; }
