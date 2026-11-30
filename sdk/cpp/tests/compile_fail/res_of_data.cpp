// Must not compile: `Health` is a data component, not a resource (`ACKEE_RESOURCE`).
#include <ackee/ackee.hpp>

struct Health {
    float hp = 100.0f;
};
ACKEE_DATA(Health, hp);

void score(ackee::Res<Health> total) { (void)total; }
ACKEE_SYSTEM(score, ackee::update);

int main() { return 0; }
