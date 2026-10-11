use std::fmt;

#[derive(Debug)]
pub enum RenderError {
    CreateSurface(wgpu::CreateSurfaceError),
    NoAdapter(wgpu::RequestAdapterError),
    RequestDevice(wgpu::RequestDeviceError),
    /// The adapter cannot present to the window surface.
    SurfaceUnsupported,
    /// The surface reported a validation error while acquiring a frame.
    SurfaceValidation,
    /// Pixel readback was requested from a renderer that targets a window.
    NotOffscreen,
    Readback(String),
    /// Waiting for the GPU to finish a frame failed (a lost or timed-out device).
    GpuWait(String),
    /// A backend a window tried did not come up (Phase 28c), and why.
    Backend(String),
    /// The GPU device was lost -- a driver reset, a removed GPU, or out of GPU memory -- and
    /// nothing more can be drawn with it (`device_health.rs`).
    DeviceLost(String),
    /// Something asked of the device is larger than it takes, and what it would need.
    TooLarge(String),
}

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CreateSurface(e) => write!(f, "failed to create a window surface: {e}"),
            Self::NoAdapter(e) => write!(f, "no suitable GPU adapter found: {e}"),
            Self::RequestDevice(e) => write!(f, "failed to create a GPU device: {e}"),
            Self::SurfaceUnsupported => write!(f, "the GPU adapter cannot present to this window"),
            Self::SurfaceValidation => {
                write!(f, "validation error while acquiring a surface texture")
            }
            Self::NotOffscreen => write!(f, "pixel readback requires an offscreen renderer"),
            Self::Readback(e) => write!(f, "failed to read back pixels: {e}"),
            Self::GpuWait(e) => write!(f, "failed to wait for the GPU: {e}"),
            Self::Backend(e) => write!(f, "{e}"),
            Self::DeviceLost(e) => write!(f, "the GPU device was lost: {e}"),
            Self::TooLarge(e) => write!(f, "too large for this GPU: {e}"),
        }
    }
}

impl std::error::Error for RenderError {}
