#![no_main]
//! The ownership decoder against whatever libFuzzer makes of the seeds.

use ackee_net::fuzzing::{Fixture, Target, run};
use libfuzzer_sys::fuzz_target;

thread_local! {
    // The world in the fixture is not shareable; libFuzzer calls from one thread.
    static FIXTURE: Fixture = Fixture::new();
}

fuzz_target!(|data: &[u8]| {
    FIXTURE.with(|fixture| {
        run(Target::Ownership, fixture, data);
    });
});
