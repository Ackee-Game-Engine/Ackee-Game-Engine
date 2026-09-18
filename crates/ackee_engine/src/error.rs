use std::fmt;

use ackee_render::RenderError;

#[derive(Debug)]
pub enum EngineError {
    EventLoop(winit::error::EventLoopError),
    Window(winit::error::OsError),
    Render(RenderError),
    /// Something the engine was asked to do that is not a window or a GPU: writing a captured
    /// frame to disk, and whatever else the offline paths need to report.
    Message(String),
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EventLoop(e) => write!(f, "event loop error: {e}"),
            Self::Window(e) => write!(f, "failed to create window: {e}"),
            Self::Render(e) => write!(f, "{e}"),
            Self::Message(message) => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for EngineError {}

impl From<RenderError> for EngineError {
    fn from(e: RenderError) -> Self {
        Self::Render(e)
    }
}
