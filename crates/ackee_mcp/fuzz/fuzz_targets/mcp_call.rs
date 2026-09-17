#![no_main]
//! Bytes read as the choices for a whole `tools/call`, dispatched to a server that has
//! finished its handshake.

use ackee_mcp::fuzzing::{Target, run};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    run(Target::Call, data);
});
