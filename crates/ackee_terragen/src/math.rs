//! The transcendental functions generation uses, from `libm` rather than the platform's maths
//! library, so a graph gives the same bits on Windows, Linux and macOS (the committed highlands
//! sample's tiles are checked against hashes made on another machine). Square roots and the
//! four operations are exact in IEEE 754 everywhere and need no help.

pub fn powf(x: f32, y: f32) -> f32 {
    libm::powf(x, y)
}

pub fn cos(x: f32) -> f32 {
    libm::cosf(x)
}

pub fn sin(x: f32) -> f32 {
    libm::sinf(x)
}

pub fn tan(x: f32) -> f32 {
    libm::tanf(x)
}

pub fn atan(x: f32) -> f32 {
    libm::atanf(x)
}

pub fn exp(x: f32) -> f32 {
    libm::expf(x)
}

pub fn ln(x: f32) -> f32 {
    libm::logf(x)
}

pub fn sq(x: f32) -> f32 {
    x * x
}
