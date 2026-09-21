//! The kit sheet's layout: what the textures draw and what the models' UVs point at, in one
//! place so that the two cannot disagree.
//!
//! The sheet is strips that run its whole width, top to bottom. A face of a model picks a strip
//! by name, runs along it in U for as long as it likes - the sheet tiles sideways, at
//! [`KIT_METRES`] a width - and is fitted to it in V. That is a trim sheet, and it is why a
//! blast door, a console, a crate and the ribs of the ship's frames all share one material.

/// The side of the sheet, in pixels.
pub const KIT_SIZE: u32 = 1024;
/// How many metres of a face one width of the sheet covers.
pub const KIT_METRES: f32 = 2.0;

/// The strips, top to bottom, and how many pixels tall each is. They add up to [`KIT_SIZE`].
pub const KIT_STRIPS: [(&str, u32); 9] = [
    ("panel", 224),  // painted plate: the default for anything
    ("dark", 160),   // dark bare metal: frames, legs, housings
    ("hazard", 112), // yellow and black, diagonal
    ("vent", 128),   // louvres
    ("edge", 64),    // worn bright metal: bevels and lips
    ("rubber", 64),  // gaskets and grips
    ("light", 48),   // a strip that glows
    ("screen", 160), // a console's display
    ("white", 64),   // clean paint for the level to tint
];

/// The rows of pixels a strip covers: its top, and one past its bottom.
pub fn strip_rows(name: &str) -> (u32, u32) {
    let mut top = 0;
    for (strip, tall) in KIT_STRIPS {
        if strip == name {
            return (top, top + tall);
        }
        top += tall;
    }
    panic!("the kit sheet has no strip called `{name}`");
}

/// A strip's V range, a few pixels in from its edges: a filtered sample at the very edge of a
/// strip would pick up its neighbour.
pub fn strip_v(name: &str) -> (f32, f32) {
    let (top, bottom) = strip_rows(name);
    let margin = 3.0;
    (
        (top as f32 + margin) / KIT_SIZE as f32,
        (bottom as f32 - margin) / KIT_SIZE as f32,
    )
}
