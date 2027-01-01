//! ABI 1.62 engine functions (ADR 0162): data overlays, grids of a game's values that tint the
//! world. What is kept here is drawn by the engine from the [`Overlays`] resource.

use std::collections::BTreeMap;
use std::sync::Arc;

use ackee_ecs::World;
use ackee_scene::world_origin::WorldOrigin;
use ackee_script_api::*;

use crate::api::HostState;

/// The most cells along a side.
const MAX_SIDE: u32 = 2048;
/// The most colours a scale has.
const MAX_COLORS: usize = 64;

/// A grid of values over the world.
#[derive(Debug, Clone, PartialEq)]
pub struct Overlay {
    pub columns: u32,
    pub rows: u32,
    /// The corner with the least X and Z, as an absolute position.
    pub origin: [f64; 2],
    pub cell: f32,
    pub smooth: bool,
    /// Absolute heights tinted between, when `top` is over `bottom`.
    pub bottom: f64,
    pub top: f64,
    /// Where each value is on the scale, 0 to 1; negative for a cell left as it is.
    pub values: Arc<Vec<f32>>,
    /// The scale, linear RGBA, from its low end to its high end.
    pub colors: Vec<[f32; 4]>,
}

/// The world's overlays and the one that is shown (a resource, made with the first).
#[derive(Debug, Clone, Default)]
pub struct Overlays {
    by: BTreeMap<String, Overlay>,
    shown: Option<(String, f32)>,
    /// Counts changes, so what was uploaded is known to be old.
    pub changes: u64,
}

impl Overlays {
    /// The overlay shown and how strongly.
    pub fn shown(&self) -> Option<(&Overlay, f32)> {
        let (name, opacity) = self.shown.as_ref()?;
        Some((self.by.get(name)?, *opacity))
    }
}

fn overlays(world: &mut World) -> &mut Overlays {
    if world.resource::<Overlays>().is_none() {
        world.insert_resource(Overlays::default());
    }
    world.resource_mut::<Overlays>().expect("made above")
}

pub(crate) fn overlay_set(
    _: &mut HostState,
    world: &mut World,
    name: &str,
    desc: AckeeOverlayDesc,
    values: &[f32],
    colors: &[AckeeColor],
) -> bool {
    let sides = 1..=MAX_SIDE;
    let numbers = [
        desc.origin.x,
        desc.origin.z,
        desc.cell,
        desc.low,
        desc.high,
        desc.bottom,
        desc.top,
    ];
    if name.is_empty()
        || !sides.contains(&desc.columns)
        || !sides.contains(&desc.rows)
        || values.len() != desc.columns as usize * desc.rows as usize
        || colors.is_empty()
        || colors.len() > MAX_COLORS
        || numbers.iter().any(|n| !n.is_finite())
        || desc.cell <= 0.0
        || desc.low == desc.high
    {
        return false;
    }
    let origin = (world.resource::<WorldOrigin>()).map_or([0.0; 3], |origin| origin.offset);
    let span = desc.high - desc.low;
    let number = |v: f32| if v.is_finite() { v.max(0.0) } else { 0.0 };
    let overlay = Overlay {
        columns: desc.columns,
        rows: desc.rows,
        origin: [
            f64::from(desc.origin.x) + origin[0],
            f64::from(desc.origin.z) + origin[2],
        ],
        cell: desc.cell,
        smooth: desc.flags & ACKEE_OVERLAY_SMOOTH != 0,
        bottom: f64::from(desc.bottom) + origin[1],
        top: f64::from(desc.top) + origin[1],
        values: Arc::new(
            (values.iter())
                .map(|v| match v.is_nan() {
                    true => -1.0,
                    false => ((v - desc.low) / span).clamp(0.0, 1.0),
                })
                .collect(),
        ),
        colors: (colors.iter())
            .map(|c| [number(c.r), number(c.g), number(c.b), number(c.a).min(1.0)])
            .collect(),
    };
    let all = overlays(world);
    all.by.insert(name.to_string(), overlay);
    all.changes += 1;
    true
}

pub(crate) fn overlay_show(_: &mut HostState, world: &mut World, name: &str, opacity: f32) -> bool {
    if !opacity.is_finite() {
        return false;
    }
    if name.is_empty() {
        if let Some(all) = world.resource_mut::<Overlays>() {
            all.shown = None;
        }
        return true;
    }
    let all = overlays(world);
    if !all.by.contains_key(name) {
        return false;
    }
    all.shown = Some((name.to_string(), opacity.clamp(0.0, 1.0)));
    all.changes += 1;
    true
}

pub(crate) fn overlay_remove(_: &mut HostState, world: &mut World, name: &str) -> bool {
    let Some(all) = world.resource_mut::<Overlays>() else {
        return false;
    };
    if all.shown.as_ref().is_some_and(|(shown, _)| shown == name) {
        all.shown = None;
    }
    all.changes += 1;
    all.by.remove(name).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_overlay_is_shown_at_a_time() {
        let host = crate::ScriptHost::new();
        let mut state = HostState::new(&host);
        let mut world = World::new();
        let desc = AckeeOverlayDesc {
            struct_size: size_of::<AckeeOverlayDesc>() as u32,
            columns: 3,
            rows: 1,
            cell: 10.0,
            low: 10.0,
            high: 20.0,
            ..Default::default()
        };
        let colors = [AckeeColor::default(); 2];
        let values = [10.0, 25.0, f32::NAN];
        for name in ["noise", "power"] {
            assert!(overlay_set(
                &mut state, &mut world, name, desc, &values, &colors
            ));
        }
        assert!(!overlay_set(
            &mut state,
            &mut world,
            "short",
            desc,
            &values[1..],
            &colors
        ));
        assert!(world.resource::<Overlays>().unwrap().shown().is_none());
        assert!(!overlay_show(&mut state, &mut world, "water", 1.0));
        assert!(overlay_show(&mut state, &mut world, "noise", 1.0));
        assert!(overlay_show(&mut state, &mut world, "power", 3.0));
        let (shown, opacity) = world.resource::<Overlays>().unwrap().shown().unwrap();
        assert_eq!(*shown.values, [0.0, 1.0, -1.0]);
        assert_eq!(opacity, 1.0);
        assert!(overlay_remove(&mut state, &mut world, "power"));
        assert!(world.resource::<Overlays>().unwrap().shown().is_none());
    }
}
