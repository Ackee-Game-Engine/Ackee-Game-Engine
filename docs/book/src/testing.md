# Testing a game

`ackee test` runs tests written in the game's own module. A test is a component: it is spawned
into a scene loaded headless, plays it for a number of frames -- replaying an input recording if
it names one -- and checks the world as it goes.

```rust
use ackee::prelude::*;

/// The scripted run through the docking ring unlocks the first kill and the breach.
#[ackee::test(scene = "level.ron", replay = "replays/clear_ring.ron", frames = 1600)]
#[derive(Component, Debug, Default)]
pub struct ClearsTheRing {
    ticks: u32,
}

impl Behaviour for ClearsTheRing {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        self.ticks += 1;
        if self.ticks == 1580 {
            ctx.check(ctx.achievement_unlocked("first_kill"), "no first kill");
            ctx.check(ctx.achievement_unlocked("breach"), "never left the ring");
            ctx.test_pass();
        }
    }
}

ackee::module!("breachline_rust", [Game, ClearsTheRing]);
```

```cpp
class OpensTheDoor : public ackee::Component {
    ACKEE_COMPONENT(OpensTheDoor)
public:
    int ticks = 0;
    void on_tick(float) override {
        if (++ticks == 300) {
            check(global("door_open") == 1.0, "the door stayed shut");
            test_pass();
        }
    }
};
ACKEE_REGISTER(OpensTheDoor);
ACKEE_TEST_REPLAY(OpensTheDoor, "level.ron", "replays/door.ron", 400);
```

- `test_fail(message)` fails the test; the first failure is the one reported, with the frame it
  came in. `check(condition, message)` fails it unless the condition holds.
- `test_pass()` ends it early, passed. A test that runs out of frames without failing passes.
- The test's entity is not part of the scene, so it outlives a scene the game reloads.
- In Rust the test is named after the component in snake case (`clears_the_ring`), or by
  `name = "..."`; in C++ after the component.

## Running them

```text
$ ackee test samples/breachline_rust
ok clears_the_ring (1580 frames)
ok starts_at_the_menu (80 frames)
2 passed, 0 failed
```

The module is built once, and each test runs in a process of its own, several at once
(`--jobs`), with a save directory of its own under `target/ackee-test/`, so tests that save
never read each other's slots. `--filter` runs the tests whose names contain it. Each process
reports to `ackee test` in one line of JSON, so a failure's message comes back whole whatever it
holds -- quotes, back slashes, colour codes, any Unicode. A failure prints its test, frame and
message, and the test's log:

```text
FAILED clears_the_ring at frame 1580: never left the ring
```

The MCP tool `test.game` runs them for an assistant and answers with each failure's test,
frame and message.

A test runs on the null platform services, whose record of achievements and stats it reads
back with `achievement_unlocked` and `stat`, so a test checks what the game unlocks without a
store. It owns no DLC; run it under `ACKEE_FAKE_DLC=<id>,<id>` (`ACKEE_FAKE_DLC=2460010 ackee
test`) for a player who bought those, and `open_store` succeeds without a store (see
[Platform services](platform-services.md#dlc)).
