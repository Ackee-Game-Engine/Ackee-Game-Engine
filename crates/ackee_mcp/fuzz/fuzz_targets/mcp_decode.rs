#![no_main]
//! Whatever libFuzzer makes of the seeds, through the JSON-RPC decoder and back out.

use ackee_mcp::fuzzing::{Target, run};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    run(Target::Decode, data);
});
