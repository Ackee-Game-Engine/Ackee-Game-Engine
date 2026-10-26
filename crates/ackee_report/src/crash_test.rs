//! Crashing on purpose (`ackee_player --crash-test`), to check that a game's reports arrive.

/// Crashes the way `kind` names: `panic`, `native` (a write through a null pointer) or
/// `stack-overflow`. Returns only to say the kind is not one of those.
#[expect(
    unsafe_code,
    reason = "the native crash test writes through a null pointer on purpose"
)]
#[inline(never)]
pub fn crash_for_test(kind: &str) -> Result<std::convert::Infallible, String> {
    match kind {
        "panic" => panic!("a crash test asked for with --crash-test panic"),
        "native" => {
            let target = std::hint::black_box(std::ptr::null_mut::<u32>());
            // SAFETY: none -- this is the fault the crash test exists to cause. A volatile
            // write to the null page faults with an access violation (SIGSEGV elsewhere) that
            // the crash handler reports; the compiler may not remove or reorder it.
            unsafe { target.write_volatile(0xACEE) };
            unreachable!("a write through a null pointer returned");
        }
        "stack-overflow" => {
            let depth = overflow(0);
            unreachable!("unbounded recursion returned after {depth} calls");
        }
        other => Err(format!(
            "--crash-test takes `panic`, `native` or `stack-overflow`, not `{other}`"
        )),
    }
}

/// Recurses until the stack runs out, each call keeping a buffer alive so it cannot be
/// turned into a loop.
#[inline(never)]
#[allow(unconditional_recursion, reason = "running out of stack is the point")]
fn overflow(depth: u64) -> u64 {
    let frame = std::hint::black_box([depth; 64]);
    overflow(depth + 1) + frame[7]
}
