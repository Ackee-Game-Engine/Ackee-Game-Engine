//! Frames captured for Xcode's Metal debugger (Phase 100A22): the GPU's work between
//! [`Renderer::start_gpu_capture`](crate::Renderer::start_gpu_capture) and
//! [`Renderer::stop_gpu_capture`](crate::Renderer::stop_gpu_capture), written as a
//! `.gputrace` Xcode opens, with every render-graph pass a debug group named as the pass.
//!
//! Metal writes a capture only where capturing is enabled: `MTL_CAPTURE_ENABLED=1` in the
//! environment of a game Xcode did not start (on a Mac, the Simulator and a device alike).

use std::path::Path;

use objc2_foundation::{NSString, NSURL};
use objc2_metal::{MTLCaptureDescriptor, MTLCaptureDestination, MTLCaptureManager, MTLDevice};

/// Starts capturing `device`'s work into `path`.
pub(crate) fn start(
    device: &objc2::runtime::ProtocolObject<dyn MTLDevice>,
    path: &Path,
) -> Result<(), String> {
    // SAFETY: the process's shared capture manager, which Metal makes on first use.
    let manager = unsafe { MTLCaptureManager::sharedCaptureManager() };
    if !manager.supportsDestination(MTLCaptureDestination::GPUTraceDocument) {
        return Err(
            "Metal is not capturing to files in this process: start the game with \
             MTL_CAPTURE_ENABLED=1"
                .into(),
        );
    }
    let descriptor = MTLCaptureDescriptor::new();
    // SAFETY: the capture object is the device whose work is captured, as Metal asks; it is
    // retained by the descriptor for as long as the descriptor lives.
    unsafe { descriptor.setCaptureObject(Some(device.as_ref())) };
    descriptor.setDestination(MTLCaptureDestination::GPUTraceDocument);
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    descriptor.setOutputURL(Some(&url));
    manager
        .startCaptureWithDescriptor_error(&descriptor)
        .map_err(|error| error.localizedDescription().to_string())
}

/// Ends the capture, writing its file.
pub(crate) fn stop() {
    // SAFETY: as in `start`.
    let manager = unsafe { MTLCaptureManager::sharedCaptureManager() };
    if manager.isCapturing() {
        manager.stopCapture();
    }
}
