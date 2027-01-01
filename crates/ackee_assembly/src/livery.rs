//! Paint and decals, baked into one picture by a mesh's texture coordinates.
//!
//! Each texel is painted for the place on the mesh that it is drawn at, so a decal goes across the
//! seams of the coordinates and looks the same however they are stretched. Two places on a mesh
//! with the same coordinates look the same.

use std::collections::HashMap;
use std::sync::Arc;

use ackee_core::math::{Quat, Vec2, Vec3, Vec4};
use ackee_core::mathf::quat_from_euler;
use ackee_scene::livery::{LayerDesc, LayerShape, LayerWay, LiveryDesc};

/// A part of the mesh that is painted.
#[derive(Debug, Clone, Copy)]
pub struct Skin<'a> {
    pub positions: &'a [[f32; 3]],
    pub normals: &'a [[f32; 3]],
    pub uvs: &'a [[f32; 2]],
    pub indices: &'a [u32],
}

/// A decal's picture, with smaller ones of itself: linear, not multiplied by its alpha.
#[derive(Debug, Clone)]
pub struct Picture(Vec<(usize, usize, Vec<Vec4>)>);

fn to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn to_srgb(c: f32) -> u8 {
    let c = c.clamp(0.0, 1.0);
    let c = if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (c * 255.0 + 0.5) as u8
}

impl Picture {
    /// From rows of sRGB texels. `None` where there are too few.
    pub fn new(width: u32, height: u32, rgba8: &[u8]) -> Option<Self> {
        let (w, h) = (width as usize, height as usize);
        if w == 0 || h == 0 || rgba8.len() < w * h * 4 {
            return None;
        }
        let table: Vec<f32> = (0..=255u8)
            .map(|c| to_linear(f32::from(c) / 255.0))
            .collect();
        let first = (rgba8.as_chunks::<4>().0.iter().take(w * h))
            .map(|c| {
                let [r, g, b] = [c[0], c[1], c[2]].map(|c| table[usize::from(c)]);
                Vec4::new(r, g, b, f32::from(c[3]) / 255.0)
            })
            .collect();
        let mut levels: Vec<(usize, usize, Vec<Vec4>)> = vec![(w, h, first)];
        while let Some((w, h, was)) = levels.last().filter(|(w, h, _)| *w > 1 || *h > 1) {
            let (w, h) = (*w, *h);
            let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
            let mut next = Vec::with_capacity(nw * nh);
            for y in 0..nh {
                for x in 0..nw {
                    let mut sum = Vec4::ZERO;
                    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        let c = was[(y * 2 + dy).min(h - 1) * w + (x * 2 + dx).min(w - 1)];
                        // What is not there has no colour to lend.
                        sum += (c.truncate() * c.w).extend(c.w);
                    }
                    let covers = sum.w.max(1e-6);
                    next.push((sum.truncate() / covers).extend(sum.w / 4.0));
                }
            }
            levels.push((nw, nh, next));
        }
        Some(Self(levels))
    }

    /// Its colour at a place from 0 to 1, where a texel of what is painted is `step` of it wide.
    fn at(&self, uv: Vec2, step: Vec2) -> Vec4 {
        let (w, h, _) = self.0[0];
        let texels = (step * Vec2::new(w as f32, h as f32))
            .max_element()
            .max(1.0);
        let level = (texels.log2().round() as usize).min(self.0.len() - 1);
        let (w, h, texels) = &self.0[level];
        let at = uv * Vec2::new(*w as f32, *h as f32) - 0.5;
        let low = at.floor();
        let share = at - low;
        let of = |dx: i32, dy: i32| {
            let x = (low.x as i32 + dx).clamp(0, *w as i32 - 1) as usize;
            let y = (low.y as i32 + dy).clamp(0, *h as i32 - 1) as usize;
            texels[y * w + x]
        };
        let (top, bottom) = (
            of(0, 0).lerp(of(1, 0), share.x),
            of(0, 1).lerp(of(1, 1), share.x),
        );
        top.lerp(bottom, share.y)
    }
}

/// A layer, sorted out.
struct Layer<'a> {
    desc: &'a LayerDesc,
    /// Into its box, before its size.
    into: Quat,
    faces: Vec3,
    picture: Option<&'a Picture>,
}

/// A triangle of the mesh: how places and coordinates go over it.
#[derive(Clone, Copy)]
struct Patch {
    at: Vec3,
    /// What a texel to the right, and one down, adds to the place.
    right: Vec3,
    down: Vec3,
    /// Its first corner, in texels.
    corner: Vec2,
    normals: [Vec3; 3],
    /// Into the shares of its second and third corner.
    shares: [Vec2; 2],
}

impl Patch {
    fn new(corners: [Vec3; 3], normals: [Vec3; 3], uv: [Vec2; 3]) -> Option<Self> {
        let (a, b) = (uv[1] - uv[0], uv[2] - uv[0]);
        let area = a.perp_dot(b);
        if !area.is_finite() || area.abs() < 1e-9 {
            return None;
        }
        let shares = [Vec2::new(b.y, -b.x) / area, Vec2::new(-a.y, a.x) / area];
        let (ab, ac) = (corners[1] - corners[0], corners[2] - corners[0]);
        Some(Self {
            at: corners[0],
            right: ab * shares[0].x + ac * shares[1].x,
            down: ab * shares[0].y + ac * shares[1].y,
            corner: uv[0],
            normals,
            shares,
        })
    }

    fn shares(&self, texel: Vec2) -> Vec3 {
        let from = texel - self.corner;
        let (b, c) = (self.shares[0].dot(from), self.shares[1].dot(from));
        Vec3::new(1.0 - b - c, b, c)
    }

    fn place(&self, texel: Vec2) -> (Vec3, Vec3) {
        let from = texel - self.corner;
        let s = self.shares(texel).max(Vec3::ZERO);
        let [a, b, c] = self.normals;
        (
            self.at + self.right * from.x + self.down * from.y,
            (a * s.x + b * s.y + c * s.z).normalize_or_zero(),
        )
    }
}

/// Which patch each texel is of, 0 for none. Those a little outside one are its too, where no
/// other has them, so that no seam shows when the picture is drawn smaller.
fn map(skins: &[Skin<'_>], size: usize) -> (Vec<Patch>, Vec<u32>) {
    const OVER: f32 = 2.0;
    let mut patches = Vec::new();
    let mut owner = vec![0u32; size * size];
    let mut apart = vec![f32::MAX; size * size];
    for skin in skins {
        for t in skin.indices.as_chunks::<3>().0 {
            let t = [t[0] as usize, t[1] as usize, t[2] as usize];
            let all = [skin.positions.len(), skin.normals.len(), skin.uvs.len()];
            if t.iter().any(|i| all.iter().any(|len| i >= len)) {
                continue;
            }
            let mut uv = t.map(|i| Vec2::from_array(skin.uvs[i]));
            // One that lies in a repeat of the picture is brought into it.
            let out = ((uv[0] + uv[1] + uv[2]) / 3.0).floor();
            uv = uv.map(|uv| (uv - out) * size as f32);
            let corners = t.map(|i| Vec3::from_array(skin.positions[i]));
            let normals = t.map(|i| Vec3::from_array(skin.normals[i]));
            let Some(patch) = Patch::new(corners, normals, uv) else {
                continue;
            };
            patches.push(patch);
            let number = patches.len() as u32;
            let low = uv[0].min(uv[1]).min(uv[2]) - OVER;
            let high = uv[0].max(uv[1]).max(uv[2]) + OVER;
            let range = |low: f32, high: f32| {
                let to = |v: f32| v.clamp(0.0, size as f32) as usize;
                to(low.floor())..to(high.ceil())
            };
            // Texels from each side, for one whole share of a corner.
            let tall = [
                (patch.shares[0] + patch.shares[1]).length(),
                patch.shares[0].length(),
                patch.shares[1].length(),
            ];
            for y in range(low.y, high.y) {
                for x in range(low.x, high.x) {
                    let s = patch.shares(Vec2::new(x as f32 + 0.5, y as f32 + 0.5));
                    let out = (-s.x / tall[0]).max(-s.y / tall[1]).max(-s.z / tall[2]);
                    let out = out.max(0.0);
                    let at = y * size + x;
                    if out <= OVER && out < apart[at] {
                        (apart[at], owner[at]) = (out, number);
                    }
                }
            }
        }
    }
    (patches, owner)
}

impl Layer<'_> {
    /// Its colour and how much it covers.
    fn paint(&self, texel: Vec2, size: f32, place: Option<(&Patch, Vec3, Vec3)>) -> Option<Vec4> {
        let d = self.desc;
        // From its middle, 1 from side to side, and what a texel adds to that.
        let (mut on, right, down) = match d.way {
            LayerWay::Flat => {
                let turn = |v: Vec2| {
                    let v = self.into * v.extend(0.0);
                    Vec2::new(v.x / d.size[0], v.y / d.size[1])
                };
                let from = texel / size - Vec2::new(d.at[0], d.at[1]);
                let step = 1.0 / size;
                (
                    turn(from),
                    turn(Vec2::new(step, 0.0)),
                    turn(Vec2::new(0.0, step)),
                )
            }
            LayerWay::Projected | LayerWay::Through => {
                let (patch, at, normal) = place?;
                let turn = |v: Vec3| self.into * v / Vec3::from_array(d.size);
                let from = turn(at - Vec3::from_array(d.at));
                let faces = normal.dot(self.faces);
                if from.z.abs() > 0.5 || (d.way == LayerWay::Projected && faces <= 0.02) {
                    return None;
                }
                let flat = |v: Vec3| Vec2::new(if faces < 0.0 { -v.x } else { v.x }, -v.y);
                (flat(from), flat(turn(patch.right)), flat(turn(patch.down)))
            }
        };
        let step = right.abs().max(down.abs()).max(Vec2::splat(1e-6));
        // Its edge is as soft as a texel is wide.
        let inside = match (self.picture, d.shape) {
            (None, LayerShape::Disc) => (0.5 - on.length()) / step.max_element(),
            _ => ((Vec2::splat(0.5) - on.abs()) / step).min_element(),
        };
        let covers = (inside + 0.5).clamp(0.0, 1.0);
        if covers <= 0.0 {
            return None;
        }
        on = (on + 0.5).clamp(Vec2::ZERO, Vec2::ONE);
        let own = self
            .picture
            .map_or(Vec4::ONE, |picture| picture.at(on, step));
        let mut color = own * Vec4::from_array(d.color);
        color.w = (color.w * covers).clamp(0.0, 1.0);
        Some(color)
    }
}

/// Paints a livery for a mesh: rows of `desc.size` sRGB texels. A layer whose picture is not there
/// is left out.
pub fn bake(
    desc: &LiveryDesc,
    skins: &[Skin<'_>],
    pictures: &HashMap<String, Arc<Picture>>,
) -> Vec<u8> {
    let size = desc.size as usize;
    let projects = desc.layers.iter().any(|l| l.way != LayerWay::Flat);
    let (patches, owner) = match projects {
        true => map(skins, size),
        false => (Vec::new(), Vec::new()),
    };
    let layers: Vec<Layer<'_>> = (desc.layers.iter())
        .filter_map(|layer| {
            let turned = match layer.way {
                LayerWay::Flat => [0.0, 0.0, layer.rotation[2]],
                _ => layer.rotation,
            };
            let turn = Quat::from_array(quat_from_euler(turned.map(f32::to_radians))).normalize();
            Some(Layer {
                desc: layer,
                into: turn.inverse(),
                faces: turn * Vec3::Z,
                picture: match layer.image.is_empty() {
                    true => None,
                    false => Some(&**pictures.get(&layer.image)?),
                },
            })
        })
        .collect();
    let plain = Vec3::from_array(desc.paint.color);
    let paint = |index: usize, row: &mut [u8]| {
        let first = plain.to_array().map(to_srgb);
        for (x, out) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let texel = Vec2::new(x as f32 + 0.5, index as f32 + 0.5);
            let patch = (owner.get(index * size + x))
                .and_then(|n| patches.get((*n as usize).checked_sub(1)?));
            let place = patch.map(|patch| {
                let (at, normal) = patch.place(texel);
                (patch, at, normal)
            });
            let mut color = plain;
            let mut painted = false;
            for layer in &layers {
                if let Some(over) = layer.paint(texel, size as f32, place) {
                    color = color.lerp(over.truncate(), over.w);
                    painted = true;
                }
            }
            let rgb = if painted {
                color.to_array().map(to_srgb)
            } else {
                first
            };
            out.copy_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
    };
    let mut out = vec![0; size * size * 4];
    // Rows are each their own, so how many threads share them changes nothing.
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    let rows = size.div_ceil(threads);
    std::thread::scope(|scope| {
        for (chunk, rows_of) in out.chunks_mut(rows * size * 4).enumerate() {
            let paint = &paint;
            scope.spawn(move || {
                for (y, row) in rows_of.chunks_exact_mut(size * 4).enumerate() {
                    paint(chunk * rows + y, row);
                }
            });
        }
    });
    out
}
