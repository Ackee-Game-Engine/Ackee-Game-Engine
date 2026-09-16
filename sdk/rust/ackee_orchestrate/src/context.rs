//! The callback context the `host engine` functions reach the engine through.
//!
//! The generated program calls host functions synchronously from inside `tick_blocking` and
//! the other blocking calls, on the engine's thread (the runtime is current-thread). The
//! session stores the running callback's context here for the length of each call.

use std::cell::Cell;

use ackee::Context;
use ackee::ffi::AckeeContext;

thread_local! {
    static CURRENT: Cell<*const AckeeContext> = const { Cell::new(std::ptr::null()) };
}

/// Runs `f` with `ctx` as the context host functions use, restoring the previous one after
/// (even if `f` panics). With `None`, host functions see no context.
pub(crate) fn scope<R>(ctx: Option<&mut Context<'_>>, f: impl FnOnce() -> R) -> R {
    struct Restore(*const AckeeContext);

    impl Drop for Restore {
        fn drop(&mut self) {
            CURRENT.with(|current| current.set(self.0));
        }
    }

    let raw = ctx.map_or(std::ptr::null(), |ctx| std::ptr::from_ref(ctx.as_raw()));
    let _restore = Restore(CURRENT.with(|current| current.replace(raw)));
    f()
}

/// Runs `f` with the running callback's context, or returns `None` outside a callback.
pub(crate) fn with<R>(f: impl FnOnce(&mut Context<'_>) -> R) -> Option<R> {
    let raw = CURRENT.with(Cell::get);
    // SAFETY: `scope` only stores a context the engine passed to the callback that is running
    // now, and takes it back before that callback returns.
    let raw = unsafe { raw.as_ref() }?;
    // SAFETY: as above; the context is valid for the rest of the callback.
    let mut ctx = unsafe { Context::from_raw(raw) };
    Some(f(&mut ctx))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_functions_see_no_context_outside_callbacks() {
        assert!(with(|_| ()).is_none());
        assert!(scope(None, || with(|_| ()).is_none()));
        assert!(with(|_| ()).is_none());
    }
}
