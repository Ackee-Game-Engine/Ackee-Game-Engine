//! A backend whose device will not come up falls back to the other (Phase 28c):
//! `ACKEE_BACKEND_FAIL` makes the chosen one fail as a machine without it would, and the
//! renderer comes up on the next one, saying why.
//!
//! Its own file, so its own process: it sets `ACKEE_BACKEND_FAIL` before anything reads it.
#![expect(
    unsafe_code,
    reason = "the test sets an environment variable before any thread reads it"
)]

use ackee_render::backend::BackendChoice;
use ackee_render::{Renderer, wgpu};

#[test]
fn a_forced_failure_falls_back_to_the_other_backend() {
    if !cfg!(windows) {
        eprintln!("skipping: the fallback between Vulkan and D3D12 is Windows' ");
        return;
    }
    if std::env::var_os("WGPU_BACKEND").is_some() {
        eprintln!("skipping: WGPU_BACKEND decides for this run");
        return;
    }
    // SAFETY: this file's only test, before any other thread of it reads the environment.
    unsafe { std::env::set_var("ACKEE_BACKEND_FAIL", "dx12") };
    let renderer =
        match pollster::block_on(Renderer::headless_on_choice(BackendChoice::Dx12, 64, 64)) {
            Ok(renderer) => renderer,
            Err(error) => {
                eprintln!("skipping: nothing came up after D3D12 ({error})");
                return;
            }
        };
    let outcome = renderer.backend_outcome();
    eprintln!("{}", outcome.describe());
    assert_eq!(outcome.chosen, Some(BackendChoice::Dx12));
    assert_ne!(
        outcome.active,
        wgpu::Backend::Dx12,
        "D3D12 was made to fail"
    );
    assert_eq!(outcome.fell_back.len(), 1);
    assert_eq!(outcome.fell_back[0].0, "D3D12");
    assert!(outcome.fell_back[0].1.contains("ACKEE_BACKEND_FAIL"));
    assert!(outcome.describe().contains("D3D12 did not come up"));
}
