//! Materials that say the same thing, drawn as one.
//!
//! Draws are grouped by material, because a group binds it: once a pass, a cascade and a phase.
//! A material is made for each model file that names one, though, so the parts of one vehicle
//! and their levels of detail, all drawn from the same three sheets, were twenty materials where
//! there are three, and every pass recorded each of them. The frame draws the twins with one of
//! them instead; the handles, and what the game does with them, stay as they are.

use std::collections::HashMap;

use ackee_core::Handle;

use crate::renderer::{Material, MaterialDesc};

/// Whether a material is all in its description. A face's wrinkles and an eye's pupil are
/// written into its own uniform every frame, and a graph's parameters are the graph's to keep.
fn shareable(desc: &MaterialDesc) -> bool {
    desc.graph.is_none() && desc.surface_kind == crate::faces::SurfaceKind::Standard
}

/// For each material that has a twin with a lower handle, that twin. `materials` may hold a
/// handle more than once. The lowest is taken whatever order they come in, so which one is
/// drawn does not turn on what the frame met first.
pub(crate) fn twins<'a>(
    materials: impl Iterator<Item = (Handle<Material>, &'a MaterialDesc)>,
) -> HashMap<Handle<Material>, Handle<Material>> {
    let mut seen: Vec<(Handle<Material>, &MaterialDesc)> =
        materials.filter(|(_, desc)| shareable(desc)).collect();
    seen.sort_unstable_by_key(|(handle, _)| handle.to_bits());
    seen.dedup_by_key(|(handle, _)| handle.to_bits());
    // By colour and base map first, which tells nearly all of them apart.
    let key = |desc: &MaterialDesc| {
        (
            desc.base_color.map(f32::to_bits),
            desc.base_color_texture.map(|map| map.texture.to_bits()),
        )
    };
    let mut firsts: HashMap<_, Vec<(Handle<Material>, &MaterialDesc)>> = HashMap::new();
    let mut twins = HashMap::new();
    for (handle, desc) in seen {
        let alike = firsts.entry(key(desc)).or_default();
        match alike.iter().find(|(_, first)| *first == desc) {
            Some(&(first, _)) => {
                twins.insert(handle, first);
            }
            None => alike.push((handle, desc)),
        }
    }
    twins
}

#[cfg(test)]
mod tests {
    use super::*;

    fn handle(bits: u64) -> Handle<Material> {
        Handle::from_bits(bits)
    }

    #[test]
    fn alike_materials_are_drawn_as_the_first_whatever_order_they_come_in() {
        let red = MaterialDesc {
            base_color: [0.9, 0.1, 0.1, 1.0],
            ..Default::default()
        };
        let rough = MaterialDesc {
            roughness: 0.123,
            ..red
        };
        let all = [
            (handle(3), &red),
            (handle(9), &rough),
            (handle(1), &red),
            (handle(7), &red),
            (handle(3), &red),
        ];
        let expected = HashMap::from([(handle(3), handle(1)), (handle(7), handle(1))]);
        assert_eq!(twins(all.into_iter()), expected);
        assert_eq!(twins(all.into_iter().rev()), expected);
    }

    #[test]
    fn a_face_keeps_a_material_of_its_own() {
        let skin = MaterialDesc {
            surface_kind: crate::faces::SurfaceKind::Skin,
            ..Default::default()
        };
        let all = [(handle(1), &skin), (handle(2), &skin)];
        assert!(twins(all.into_iter()).is_empty());
    }
}
