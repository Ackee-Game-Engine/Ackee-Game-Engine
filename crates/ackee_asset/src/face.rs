//! The facial convention: the fifty-two ARKit blendshape names.
//!
//! A face needs one vocabulary that capture tools, characters and clips all speak, and the
//! ARKit names are the one the free tools already share: MediaPipe's Face Landmarker emits
//! them, Live Link Face records them, Blender rigs and VRM avatars are routinely authored to
//! them. They are names in a public specification, not software, so adopting them ties the
//! engine to nobody. A character whose morph targets carry these names can play any
//! performance; one that lacks some is mapped through a face map (Phase 20h).

/// The fifty-two shapes, in alphabetical order, which is the order of Apple's documentation
/// and of the curves in a `*.facecap.ron` clip.
pub const ARKIT_SHAPES: [&str; 52] = [
    "browDownLeft",
    "browDownRight",
    "browInnerUp",
    "browOuterUpLeft",
    "browOuterUpRight",
    "cheekPuff",
    "cheekSquintLeft",
    "cheekSquintRight",
    "eyeBlinkLeft",
    "eyeBlinkRight",
    "eyeLookDownLeft",
    "eyeLookDownRight",
    "eyeLookInLeft",
    "eyeLookInRight",
    "eyeLookOutLeft",
    "eyeLookOutRight",
    "eyeLookUpLeft",
    "eyeLookUpRight",
    "eyeSquintLeft",
    "eyeSquintRight",
    "eyeWideLeft",
    "eyeWideRight",
    "jawForward",
    "jawLeft",
    "jawOpen",
    "jawRight",
    "mouthClose",
    "mouthDimpleLeft",
    "mouthDimpleRight",
    "mouthFrownLeft",
    "mouthFrownRight",
    "mouthFunnel",
    "mouthLeft",
    "mouthLowerDownLeft",
    "mouthLowerDownRight",
    "mouthPressLeft",
    "mouthPressRight",
    "mouthPucker",
    "mouthRight",
    "mouthRollLower",
    "mouthRollUpper",
    "mouthShrugLower",
    "mouthShrugUpper",
    "mouthSmileLeft",
    "mouthSmileRight",
    "mouthStretchLeft",
    "mouthStretchRight",
    "mouthUpperUpLeft",
    "mouthUpperUpRight",
    "noseSneerLeft",
    "noseSneerRight",
    "tongueOut",
];

/// The index of an ARKit shape by name. Case is ignored and so are `_`, `-`, `.` and
/// spaces, because the same shape is `jawOpen` in ARKit, `JawOpen` in a Live Link Face CSV
/// and `jaw_open` or `Jaw Open` in hand-named Blender shape keys.
pub fn arkit_index(name: &str) -> Option<usize> {
    let fold = |s: &str| -> String {
        s.chars()
            .filter(|c| !matches!(c, '_' | '-' | '.' | ' '))
            .map(|c| c.to_ascii_lowercase())
            .collect()
    };
    let wanted = fold(name);
    ARKIT_SHAPES.iter().position(|shape| fold(shape) == wanted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_are_fifty_two_distinct_sorted_names() {
        let mut sorted = ARKIT_SHAPES.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted, ARKIT_SHAPES);
    }

    #[test]
    fn names_are_found_however_a_tool_spells_them() {
        assert_eq!(arkit_index("jawOpen"), Some(24));
        assert_eq!(arkit_index("JawOpen"), arkit_index("jaw_open"));
        assert_eq!(
            arkit_index("Mouth Smile Left"),
            arkit_index("mouthSmileLeft")
        );
        assert_eq!(arkit_index("tongueOut"), Some(51));
        assert_eq!(arkit_index("eyebrowWiggle"), None);
    }
}
