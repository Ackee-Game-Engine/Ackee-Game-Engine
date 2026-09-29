//! `[window] backend` (Phase 28c): each value makes the renderer a window would make on the
//! backend it names, and `auto` on the one ADR 0066 measured as Windows' default.
//! `tests/backend_fallback.rs` is the other half, in a process of its own.
//!
//! Skips (passes with a message) where `WGPU_BACKEND` decides instead, and for a backend this
//! machine has no adapter on.

use ackee_render::backend::{self, BackendChoice};
use ackee_render::{RenderError, Renderer, wgpu};

fn on(choice: BackendChoice) -> Option<Renderer> {
    match pollster::block_on(Renderer::headless_on_choice(choice, 64, 64)) {
        Ok(renderer) => Some(renderer),
        Err(error @ (RenderError::NoAdapter(_) | RenderError::Backend(_))) => {
            eprintln!("skipping {}: {error}", choice.name());
            None
        }
        Err(error) => panic!("{}: {error}", choice.name()),
    }
}

#[test]
fn each_value_picks_what_it_names() {
    if std::env::var_os("WGPU_BACKEND").is_some() {
        eprintln!("skipping: WGPU_BACKEND decides for this run");
        return;
    }
    let mut named = vec![(BackendChoice::Vulkan, wgpu::Backend::Vulkan)];
    if cfg!(windows) {
        named.push((BackendChoice::Dx12, wgpu::Backend::Dx12));
    }
    for (choice, backend) in named {
        let Some(renderer) = on(choice) else {
            continue;
        };
        let outcome = renderer.backend_outcome();
        eprintln!("{}: {}", choice.name(), outcome.describe());
        assert_eq!(outcome.chosen, Some(choice));
        if outcome.fell_back.is_empty() {
            assert_eq!(outcome.active, backend, "{} renders on it", choice.name());
        }
    }
    if cfg!(windows)
        && let Some(renderer) = on(BackendChoice::Auto)
        && renderer.backend_outcome().fell_back.is_empty()
    {
        let expected = match backend::WINDOWS_DEFAULT {
            BackendChoice::Dx12 => wgpu::Backend::Dx12,
            _ => wgpu::Backend::Vulkan,
        };
        assert_eq!(renderer.backend_outcome().active, expected);
    }
}

/// A renderer made on an instance it was handed takes what it was told, and says so.
#[test]
fn a_renderer_on_a_given_instance_was_told() {
    let Ok(renderer) = pollster::block_on(Renderer::headless(64, 64)) else {
        eprintln!("skipping: no adapter");
        return;
    };
    let outcome = renderer.backend_outcome();
    assert_eq!(outcome.chosen, None);
    assert!(outcome.fell_back.is_empty());
    assert_eq!(outcome.active, renderer.adapter().get_info().backend);
}
