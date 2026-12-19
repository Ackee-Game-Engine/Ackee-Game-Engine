//! `r.hide`: parts of the scene left out of the frame, to measure what each costs.
//!
//! A development switch. What a part hides is drawn instead, so the difference between two runs
//! is what leaving it out would save, not all it covers.

/// The parts a frame leaves out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Hidden {
    /// Foliage layers that cast no shadow.
    pub grass: bool,
    /// The meshes of the layers that do, but not their shadows.
    pub trees: bool,
    pub impostors: bool,
    pub terrain: bool,
    /// Every opaque mesh of its own: vehicles, props, roads.
    pub meshes: bool,
    pub sky: bool,
}

impl Hidden {
    /// What the console variable asks for now.
    pub fn asked() -> Self {
        match ackee_core::cvar::text_given("r.hide") {
            Some(text) => Self::parse(&text),
            None => Self::default(),
        }
    }

    fn parse(text: &str) -> Self {
        let has = |part: &str| text.split(',').any(|word| word.trim() == part);
        Self {
            grass: has("grass"),
            trees: has("trees"),
            impostors: has("impostors"),
            terrain: has("terrain"),
            meshes: has("meshes"),
            sky: has("sky"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_are_hidden_by_name() {
        assert_eq!(Hidden::parse(""), Hidden::default());
        let some = Hidden::parse("grass, sky,nothing");
        assert!(some.grass && some.sky);
        assert!(!(some.trees || some.impostors || some.terrain || some.meshes));
    }
}
