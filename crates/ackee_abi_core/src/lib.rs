//! The audited core of the scripting ABI's host shims (Phase 68f, ADR 0123).
//!
//! Every call a gameplay module makes into the engine arrives as an `unsafe extern "C" fn`
//! taking raw pointers. Before Phase 68f each of those ~430 shims was written by hand, with
//! its own null checks, length checks, UTF-8 decoding and buffer copies in `unsafe` blocks of
//! its own. Now each call is one row of a table ([`abi_table!`]) and the shim is generated:
//! the row names the call, its parameters by *kind* and the safe engine function it calls.
//! Every raw-pointer operation lives here, once:
//!
//! | kind in a row | C parameters | the engine function gets | refused (the row's default) |
//! |---|---|---|---|
//! | `T` (a plain value) | `T` | `T` | never |
//! | `Str` | `const char *, size_t` | `&str` | null with a length, bad UTF-8 |
//! | `OptStr` | `const char *, size_t` | `Option<&str>` | never (`None` for those) |
//! | `LossyStr` | `const char *, size_t` | `Cow<str>` | never (null is empty, bad bytes U+FFFD) |
//! | `Bytes` | `const char *, size_t` | `&[u8]` | null with a length |
//! | `OptBytes` | `const char *, size_t` | `Option<&[u8]>` | never (`None` for null with a length) |
//! | `AbiStr` | `AckeeStr` | `&str` | as `Str` |
//! | `NonNullAbiStr` | `AckeeStr` | `&str` | as `Str`, and null even with length 0 |
//! | `OptAbiStr` | `AckeeStr` | `Option<&str>` | never |
//! | `In<T>` | `const T *` | `T` (a copy) | null |
//! | `OptIn<T>` | `const T *` | `Option<T>` | never |
//! | `ArrayIn<T, N>` | `const T *` (N of them) | `[T; N]` | null |
//! | `Out<T>` | `T *` | [`Out<T>`] | null |
//! | `OptOut<T>` | `T *` | [`OptOut<T>`] | never |
//! | `ArrayOut<T, N>` / `OptArrayOut<T, N>` | `T *` (N of them) | [`Out`] / [`OptOut`] of `[T; N]` | null / never |
//! | `InOut<T>` | `T *` | [`InOut<T>`] | null |
//! | `TextOut` / `TextOut<N>` | `char *, size_t` (or `N`) | [`TextOut`] | never |
//! | `InValue` | `const AckeeValue *` | [`Value`] | null, a tag that is not a value, bad UTF-8 |
//! | `Values<N>` | `const AckeeValue *, N` | [`Values`] | never (null or 0 is empty) |
//! | `InText<T>` / `OptInText<T>` | `const T *` | [`TextIn`] / `Option` of it | null / never |
//! | `StrSlice<N>` / `StrPairs<N>` | `const AckeeStr *, N` (strings or pairs) | [`Texts`] | never |
//! | `Slice<T, N>` | `const T *, N` | `&[T]` | never (null or 0 is empty) |
//! | `StrictSlice<T, N>` | `const T *, N` | `&[T]` | null with a count |
//! | `SlicePair<T, U, N>` | `const T *, const U *, N` (one count for both) | `(&[T], &[U])` | never (a null one is empty) |
//! | `SliceOut<T, N>` | `T *, N` | [`SliceOut<T>`] | never (null holds nothing) |
//! | `SizedIn<T>` | `const T *` | `T` | null, `struct_size` below the first version's |
//! | `SizedOut<T>` | `T *` | [`SizedOut<T>`] | as `SizedIn` |
//!
//! The rules are the ones the hand-written shims followed, so the generated ones behave the
//! same: text is copied out up to the buffer's capacity with no terminator and the call returns
//! the whole length ([`TextOut::put`]); a null out-buffer only asks for the length; an entity
//! out-array takes as many as fit and the call says how many there are. Versioned structs
//! (ABI 1.51 on) are read and written up to the smaller of the caller's `struct_size` and the
//! host's, so a module built against an older or a newer header works ([`Versioned`]).
//!
//! The crate has no engine dependency, so Miri runs its tests (the decoders and a table of
//! generated shims over a stand-in host) in CI's `miri` step.
#![expect(
    unsafe_code,
    reason = "the one place the host's ABI shims turn a module's raw pointers into Rust values"
)]

mod args;
mod table;

/// The ABI's types the kinds name, for the generated shims.
pub use ackee_script_api::{AckeeStr, AckeeValue};
pub use args::*;

use std::panic::{AssertUnwindSafe, catch_unwind};

/// Runs `f`, returning `default` if it panics: a panic must not unwind into a module's C or
/// C++ frames. The host's own wrappers (`with_host` and friends) guard the same way; this is
/// the guard for a call that does not reach the host's state.
pub fn guard<T>(default: T, f: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(default)
}

/// A count parameter (`uint32_t` or `size_t`) as a `usize`; one that does not fit is 0.
pub fn count<N: TryInto<usize>>(n: N) -> usize {
    n.try_into().unwrap_or(0)
}

#[cfg(test)]
mod tests;
