//! `ACKEE_GPU_CAPTURE=<file.gputrace>`: a few frames of the GPU's work captured for Xcode's
//! Metal debugger, from the frame `ACKEE_GPU_CAPTURE_FRAME` names (60 by default), so the
//! passes a frame ran can be read on a Mac, the Simulator or a device without Xcode attached
//! (Phase 100A22). Metal writes it only with `MTL_CAPTURE_ENABLED=1` set as well.

use ackee_ecs::World;
use ackee_render::Renderer;

/// The variable naming the capture's file.
pub const ENV: &str = "ACKEE_GPU_CAPTURE";
/// The variable naming the first frame captured.
pub const FRAME_ENV: &str = "ACKEE_GPU_CAPTURE_FRAME";
/// How many frames are captured: with a render thread, a frame's work is submitted a frame
/// after it is read.
pub const FRAMES: u64 = 3;

/// The file and first frame asked for, read once.
fn asked() -> Option<&'static (std::path::PathBuf, u64)> {
    static ASKED: std::sync::OnceLock<Option<(std::path::PathBuf, u64)>> =
        std::sync::OnceLock::new();
    ASKED
        .get_or_init(|| {
            let path = std::env::var_os(ENV).filter(|path| !path.is_empty())?;
            let frame = std::env::var(FRAME_ENV)
                .ok()
                .and_then(|frame| frame.parse().ok())
                .unwrap_or(60);
            Some((path.into(), frame))
        })
        .as_ref()
}

/// Which of the capture's ends `frame` is, if either.
pub fn step(frame: u64, first: u64) -> Option<bool> {
    if frame == first {
        Some(true)
    } else if frame == first + FRAMES {
        Some(false)
    } else {
        None
    }
}

/// Starts or ends the capture at the frame about to be drawn.
pub(crate) fn before_render(world: &World, frame: u64) {
    let Some((path, first)) = asked() else {
        return;
    };
    let Some(renderer) = world.resource::<Renderer>() else {
        return;
    };
    match step(frame, *first) {
        Some(true) => match renderer.start_gpu_capture(path) {
            Ok(()) => ackee_core::log::info!(path = %path.display(), frame, "capturing the GPU"),
            Err(error) => ackee_core::log::warn!(%error, "no GPU capture"),
        },
        Some(false) => {
            renderer.stop_gpu_capture();
            ackee_core::log::info!(path = %path.display(), "wrote the GPU capture");
        }
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_capture_starts_at_its_frame_and_ends_three_later() {
        assert_eq!(step(59, 60), None);
        assert_eq!(step(60, 60), Some(true));
        assert_eq!(step(62, 60), None);
        assert_eq!(step(63, 60), Some(false));
    }
}
