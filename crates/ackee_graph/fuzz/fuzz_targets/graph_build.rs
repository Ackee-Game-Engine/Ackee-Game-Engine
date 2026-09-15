#![no_main]
//! Graph-building choices through the compiler and VM, from whatever libFuzzer makes of the seeds.

use ackee_graph::fuzzing::{Fixture, Target, run};
use libfuzzer_sys::fuzz_target;

thread_local! {
    // Building the fixture's registry takes a while; libFuzzer calls from one thread.
    static FIXTURE: Fixture = Fixture::new();
}

fuzz_target!(|data: &[u8]| {
    FIXTURE.with(|fixture| {
        run(Target::Build, fixture, data);
    });
});
