#![no_main]
//! The connect-token decoder and a server's check of a token (Phase 69c) against whatever
//! libFuzzer makes of the seeds: none may panic, and whatever decodes re-encodes the same.

use ackee_net::fuzzing::{Fixture, Target, run};
use libfuzzer_sys::fuzz_target;

thread_local! {
    // The world in the fixture is not shareable; libFuzzer calls from one thread.
    static FIXTURE: Fixture = Fixture::new();
}

fuzz_target!(|data: &[u8]| {
    FIXTURE.with(|fixture| {
        run(Target::Token, fixture, data);
    });
});
