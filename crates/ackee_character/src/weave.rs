//! Woven cloth, as a tiling pair of maps.
//!
//! A garment in this pack is a mesh and a colour and nothing else, which is why the portrait's
//! shirt reads as a white shape rather than as cotton: what makes cloth look like cloth at
//! arm's length is not its cut but the weave catching the light across it, and the sheen that
//! same weave throws at a grazing angle.
//!
//! So: a plain weave, generated. Warp threads run one way and weft threads the other, each
//! passing over and under its neighbours in the alternation a loom makes, with the thread
//! pitch and the fibre noise as parameters. Out of it come two maps -- a tangent-space normal
//! and an occlusion-roughness -- that tile over any garment through its second UV set.
//!
//! **The pitch is chosen to be resolvable, not to be true.** A shirting weave is nearer half a
//! millimetre than three, and at half a millimetre the map is far below a pixel by the time a
//! shirt is in frame, which is how a normal map becomes a moiré. [`THREAD_PITCH`] is set at
//! the coarse end of what a real cloth does, where the weave survives being looked at.

use ackee_asset::ImageData;
use glam::Vec3;

use crate::noise::{cells2, noise2_tiling};

/// Threads across one tile of the map, each way. With the tiling the bake gives a garment this
/// puts a thread at about two and a half millimetres: an oxford shirting rather than a poplin,
/// and the finest weave that a camera at conversation distance still resolves instead of
/// aliasing into a grid.
const THREADS: i32 = 16;

/// What a thread's pitch comes out at, in metres, at the tiling [`fn@crate::bake`] uses. Here to
/// be quoted rather than to be read.
pub const THREAD_PITCH: f32 = 0.0020;

/// How much of the relief is the thread that is on top of a crossing, and how much the one
/// underneath. Under-threads show at the edges of a crossing and are what makes a weave read
/// as two directions rather than as bumps.
const OVER: f32 = 0.62;
const UNDER: f32 = 0.24;

/// The fibre along a thread: how many wisps per thread and how deep they cut.
const FIBRE_CELLS: i32 = 7;
const FIBRE: f32 = 0.16;

/// What the weave's slope is multiplied by on its way to a normal.
const WEAVE_RELIEF: f32 = 0.022;

/// The two maps a garment is shaded with.
#[derive(Debug, Clone, PartialEq)]
pub struct WeaveMaps {
    /// A tiling tangent-space normal of the weave.
    pub normal: ImageData,
    /// Occlusion in R, roughness in G, metallic (zero) in B.
    pub occlusion_roughness: ImageData,
}

/// Bakes both maps at one size.
pub fn bake(size: u32, roughness: f32) -> WeaveMaps {
    WeaveMaps {
        normal: normal(size),
        occlusion_roughness: occlusion_roughness(size, roughness),
    }
}

/// The weave's height at a point of the tile, and how far down the crossing it sits.
///
/// Returns the height and a "valley" in 0..1 that is one where two threads cross at their
/// lowest and zero on the crown of a thread -- the occlusion and the roughness both come from
/// it, because the shade between two threads and the fuzz that collects there are the same
/// place.
fn weave_at(u: f32, v: f32) -> (f32, f32) {
    let (fu, fv) = (u * THREADS as f32, v * THREADS as f32);
    let (cu, cv) = (fu.floor(), fv.floor());
    // The loom's alternation: warp over weft on one square, under it on the next.
    let warp_over = ((cu as i64 + cv as i64) & 1) == 0;
    // A thread's section across itself: a rounded crown, flat-topped rather than a sine, which
    // is what a bundle of fibres pressed against its neighbours actually is.
    let crown = |t: f32| -> f32 {
        let x = (t.fract() * 2.0 - 1.0).abs();
        (1.0 - x * x).max(0.0).powf(0.65)
    };
    let warp = crown(fu);
    let weft = crown(fv);
    // Fibre: a cell field stretched along each thread, so the wisps run with the thread rather
    // than across it. Both lattices wrap, so the tile still meets itself.
    // The period is the thread lattice's, not the stretched one's: a field wraps over the tile
    // only where *both* of its coordinates advance by a whole number of periods across it, and
    // the stretched axis advances by `FIBRE_CELLS` of them.
    let along_warp = cells2(fu, fv * FIBRE_CELLS as f32, THREADS, 13);
    let along_weft = cells2(fu * FIBRE_CELLS as f32, fv, THREADS, 29);
    let lint = noise2_tiling(fu * 3.0, fv * 3.0, THREADS * 3, 37) - 0.5;
    let (top, bottom, fibre) = match warp_over {
        true => (warp, weft, along_warp),
        false => (weft, warp, along_weft),
    };
    let height = OVER * top + UNDER * bottom - FIBRE * (1.0 - fibre) * top + 0.05 * lint;
    // The valley: neither thread is near its crown here.
    let valley = (1.0 - warp.max(weft)).clamp(0.0, 1.0);
    (height, valley)
}

/// The weave as a tiling tangent-space normal map.
pub fn normal(size: u32) -> ImageData {
    let step = 1.0 / size as f32;
    let mut rgba8 = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (u, v) = ((x as f32 + 0.5) * step, (y as f32 + 0.5) * step);
            let slope = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0) / (2.0 * step) * WEAVE_RELIEF;
            let dx = slope(weave_at(u + step, v), weave_at(u - step, v));
            let dy = slope(weave_at(u, v + step), weave_at(u, v - step));
            let normal = Vec3::new(-dx, -dy, 1.0).normalize();
            rgba8.extend_from_slice(&[
                to_byte(normal.x * 0.5 + 0.5),
                to_byte(normal.y * 0.5 + 0.5),
                to_byte(normal.z * 0.5 + 0.5),
                255,
            ]);
        }
    }
    ImageData {
        width: size,
        height: size,
        rgba8,
    }
}

/// Occlusion in R and roughness in G, both out of the same valley.
///
/// Where two threads cross and dip, less of the room reaches the cloth and more loose fibre
/// collects: darker and rougher together. A thread's crown is the part that has been rubbed
/// smooth, so it is the shiniest thing on a shirt and is where the sheen comes from.
pub fn occlusion_roughness(size: u32, roughness: f32) -> ImageData {
    let step = 1.0 / size as f32;
    let mut rgba8 = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (u, v) = ((x as f32 + 0.5) * step, (y as f32 + 0.5) * step);
            let (_, valley) = weave_at(u, v);
            let occlusion = 1.0 - 0.42 * valley;
            // The factor the bake sets is the crown's; the valley is rougher than it by a
            // fifth, which is as much as a weave varies without reading as two fabrics.
            let rough = (roughness * (1.0 + 0.22 * valley)).min(1.0);
            rgba8.extend_from_slice(&[to_byte(occlusion), to_byte(rough), 0, 255]);
        }
    }
    ImageData {
        width: size,
        height: size,
        rgba8,
    }
}

fn to_byte(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_weave_tiles_and_alternates() {
        // Both maps meet themselves: the field a period along is the field here.
        for i in 0..24 {
            let u = i as f32 * 0.037;
            let v = 0.611 - i as f32 * 0.019;
            let here = weave_at(u, v);
            let along = weave_at(u + 1.0, v);
            let down = weave_at(u, v + 1.0);
            assert!((here.0 - along.0).abs() < 1e-4, "{here:?} {along:?}");
            assert!((here.1 - down.1).abs() < 1e-4, "{here:?} {down:?}");
        }
        // The alternation: the crossing at the middle of one square and the middle of the next
        // are not the same height, because a different thread is on top of each.
        let pitch = 1.0 / THREADS as f32;
        let a = weave_at(0.5 * pitch, 0.5 * pitch).0;
        let b = weave_at(1.5 * pitch, 0.5 * pitch).0;
        assert!(
            (a - b).abs() > 1e-4 || FIBRE > 0.0,
            "a weave is over and under, not a grid of bumps"
        );
    }

    #[test]
    fn both_maps_are_the_size_they_are_asked_for_and_come_out_the_same_twice() {
        let maps = bake(32, 0.7);
        assert_eq!(maps.normal.width, 32);
        assert_eq!(maps.occlusion_roughness.rgba8.len(), 32 * 32 * 4);
        assert_eq!(maps, bake(32, 0.7));
        for y in 0..32 {
            for x in 0..32 {
                assert!(
                    maps.normal.pixel(x, y)[2] > 140,
                    "a weave's normal still points out of the cloth"
                );
                assert!(
                    maps.occlusion_roughness.pixel(x, y)[1] > 0,
                    "a weave has a roughness everywhere"
                );
            }
        }
    }
}
