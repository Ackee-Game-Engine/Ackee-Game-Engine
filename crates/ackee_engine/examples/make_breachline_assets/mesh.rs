//! Meshes out of boxes, cylinders and lumps of rock, and the glTF they are written as.
//!
//! Everything Breachline is built of is made here: nothing is modelled by hand. A mesh is
//! triangles with a normal and a UV at every corner. Faces are flat unless told otherwise,
//! because what is being built is machinery and plate; the round things - pipes, drums, rock -
//! give their own normals.
//!
//! A face is textured in one of two ways. From the **kit sheet** ([`crate::kit_sheet`]): it
//! names a strip, runs along it in U for as far as the face is long, and is fitted to it in V.
//! Or **in metres**, for the tiling sets the big surfaces wear: U and V are the face's own place
//! in the mesh divided by the size of a tile, which is what a scaled unit cube cannot have and
//! why every wall and deck is a mesh made to measure.

use std::f32::consts::{PI, TAU};
use std::path::Path;

use crate::kit_sheet::{KIT_METRES, strip_v};

pub type V3 = [f32; 3];
pub type V2 = [f32; 2];

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn scale(a: V3, by: f32) -> V3 {
    [a[0] * by, a[1] * by, a[2] * by]
}

fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn length(a: V3) -> f32 {
    dot(a, a).sqrt()
}

fn unit(a: V3) -> V3 {
    let long = length(a);
    if long > 0.0 { scale(a, 1.0 / long) } else { a }
}

/// Which way a cylinder runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    X,
    Y,
    Z,
}

/// An integer hash to a float in 0 to 1: the only randomness a mesh has, so that a rock is the
/// same rock on every machine.
fn hash(seed: u32, a: i32, b: i32, c: i32) -> f32 {
    let mut x = seed as u64 ^ 0x9E37_79B9_7F4A_7C15;
    for part in [a, b, c] {
        x = x
            .wrapping_add(part as u32 as u64)
            .wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x ^= x >> 31;
    }
    x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 29;
    (x & 0xFF_FFFF) as f32 / 0xFF_FFFF as f32
}

/// Smooth noise over space, for the lumps in a rock. Not periodic: a rock does not tile.
fn lumps(seed: u32, at: V3, frequency: f32) -> f32 {
    let p = scale(at, frequency);
    let cell = [p[0].floor(), p[1].floor(), p[2].floor()];
    let t: Vec<f32> = (0..3)
        .map(|k| {
            let f = p[k] - cell[k];
            f * f * (3.0 - 2.0 * f)
        })
        .collect();
    let corner = |dx: i32, dy: i32, dz: i32| {
        hash(
            seed,
            cell[0] as i32 + dx,
            cell[1] as i32 + dy,
            cell[2] as i32 + dz,
        )
    };
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let x00 = lerp(corner(0, 0, 0), corner(1, 0, 0), t[0]);
    let x10 = lerp(corner(0, 1, 0), corner(1, 1, 0), t[0]);
    let x01 = lerp(corner(0, 0, 1), corner(1, 0, 1), t[0]);
    let x11 = lerp(corner(0, 1, 1), corner(1, 1, 1), t[0]);
    lerp(lerp(x00, x10, t[1]), lerp(x01, x11, t[1]), t[2])
}

#[derive(Debug, Clone)]
pub struct Mesh {
    pub positions: Vec<V3>,
    pub normals: Vec<V3>,
    pub uvs: Vec<V2>,
    pub indices: Vec<u32>,
    /// Where a tiling texture's tile starts: a wall's is the deck, so that whatever runs along
    /// the bottom of a texture runs along the bottom of the wall.
    pub origin: V3,
    /// How many metres one tile of a tiling texture covers on this mesh.
    pub tile: f32,
}

impl Default for Mesh {
    fn default() -> Self {
        Self::new()
    }
}

impl Mesh {
    pub fn new() -> Self {
        Self {
            positions: Vec::new(),
            normals: Vec::new(),
            uvs: Vec::new(),
            indices: Vec::new(),
            origin: [0.0; 3],
            tile: 2.0,
        }
    }

    pub fn tiled(tile: f32, origin: V3) -> Self {
        Self {
            origin,
            tile,
            ..Self::new()
        }
    }

    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    /// Four corners, anticlockwise seen from outside.
    pub fn quad(&mut self, corners: [V3; 4], uvs: [V2; 4], normals: Option<[V3; 4]>) {
        let flat = unit(cross(
            sub(corners[1], corners[0]),
            sub(corners[3], corners[0]),
        ));
        let start = self.positions.len() as u32;
        for k in 0..4 {
            self.positions.push(corners[k]);
            self.normals.push(normals.map_or(flat, |n| n[k]));
            self.uvs.push(uvs[k]);
        }
        self.indices
            .extend([start, start + 1, start + 2, start, start + 2, start + 3]);
    }

    pub fn triangle(&mut self, corners: [V3; 3], uvs: [V2; 3], normals: Option<[V3; 3]>) {
        let flat = unit(cross(
            sub(corners[1], corners[0]),
            sub(corners[2], corners[0]),
        ));
        let start = self.positions.len() as u32;
        for k in 0..3 {
            self.positions.push(corners[k]);
            self.normals.push(normals.map_or(flat, |n| n[k]));
            self.uvs.push(uvs[k]);
        }
        self.indices.extend([start, start + 1, start + 2]);
    }

    /// UVs in tiles, along whichever two of the mesh's axes a surface facing `normal` lies in.
    /// V runs down the image, so a wall's is taken downwards from the mesh's origin.
    fn metres(&self, at: V3, normal: V3) -> V2 {
        let p = sub(at, self.origin);
        let (u, v) = if normal[1].abs() > 0.7 {
            (p[0], p[2])
        } else if normal[0].abs() > 0.7 {
            (-p[2] * normal[0].signum(), -p[1])
        } else {
            (p[0] * normal[2].signum(), -p[1])
        };
        [u / self.tile, v / self.tile]
    }

    /// A quad, textured from the kit sheet's `strip` or, with none, in metres.
    ///
    /// From a strip, U is the distance along the face's first edge and V fits the strip to the
    /// other. A face much taller than it is long is turned, so that a strip always runs the
    /// long way and is never stretched down a post.
    pub fn face(&mut self, corners: [V3; 4], strip: Option<&str>) {
        let across = sub(corners[1], corners[0]);
        let up = sub(corners[3], corners[0]);
        let Some(strip) = strip else {
            let normal = unit(cross(across, up));
            let uvs = corners.map(|c| self.metres(c, normal));
            self.quad(corners, uvs, None);
            return;
        };
        let (long, tall) = (length(across), length(up));
        let (v0, v1) = strip_v(strip);
        if tall > long * 1.5 {
            let u1 = tall / KIT_METRES;
            self.quad(corners, [[0.0, v1], [0.0, v0], [u1, v0], [u1, v1]], None);
        } else {
            let u1 = long / KIT_METRES;
            self.quad(corners, [[0.0, v1], [u1, v1], [u1, v0], [0.0, v0]], None);
        }
    }

    /// A box, its edges chamfered by `bevel` and the chamfers taken from the `edge` strip: a
    /// sharp cube is what nothing real is, and a chamfer is where the light catches.
    pub fn block(&mut self, centre: V3, size: V3, strip: Option<&str>, bevel: f32, edge: &str) {
        let [hx, hy, hz] = [size[0] / 2.0, size[1] / 2.0, size[2] / 2.0];
        let b = bevel.min(hx * 0.49).min(hy * 0.49).min(hz * 0.49).max(0.0);
        let p = |x: f32, y: f32, z: f32| add(centre, [x, y, z]);
        let faces = [
            [
                p(hx, -hy + b, hz - b),
                p(hx, -hy + b, -hz + b),
                p(hx, hy - b, -hz + b),
                p(hx, hy - b, hz - b),
            ],
            [
                p(-hx, -hy + b, -hz + b),
                p(-hx, -hy + b, hz - b),
                p(-hx, hy - b, hz - b),
                p(-hx, hy - b, -hz + b),
            ],
            [
                p(-hx + b, hy, hz - b),
                p(hx - b, hy, hz - b),
                p(hx - b, hy, -hz + b),
                p(-hx + b, hy, -hz + b),
            ],
            [
                p(-hx + b, -hy, -hz + b),
                p(hx - b, -hy, -hz + b),
                p(hx - b, -hy, hz - b),
                p(-hx + b, -hy, hz - b),
            ],
            [
                p(-hx + b, -hy + b, hz),
                p(hx - b, -hy + b, hz),
                p(hx - b, hy - b, hz),
                p(-hx + b, hy - b, hz),
            ],
            [
                p(hx - b, -hy + b, -hz),
                p(-hx + b, -hy + b, -hz),
                p(-hx + b, hy - b, -hz),
                p(hx - b, hy - b, -hz),
            ],
        ];
        for corners in faces {
            self.face(corners, strip);
        }
        if b <= 0.0 {
            return;
        }
        // A chamfer of a box in metres is in metres too: it is part of the same wall.
        let edge = strip.map(|_| edge);
        let signs = [-1.0f32, 1.0];
        // Twelve chamfers, each between two faces, and eight corners between three.
        for sy in signs {
            for sz in signs {
                let (a, c) = (
                    p(-hx + b, sy * hy, sz * (hz - b)),
                    p(hx - b, sy * hy, sz * (hz - b)),
                );
                let (d, e) = (
                    p(hx - b, sy * (hy - b), sz * hz),
                    p(-hx + b, sy * (hy - b), sz * hz),
                );
                self.face(
                    if sy * sz > 0.0 {
                        [a, c, d, e]
                    } else {
                        [c, a, e, d]
                    },
                    edge,
                );
            }
        }
        for sx in signs {
            for sz in signs {
                let (a, c) = (
                    p(sx * hx, -hy + b, sz * (hz - b)),
                    p(sx * hx, hy - b, sz * (hz - b)),
                );
                let (d, e) = (
                    p(sx * (hx - b), hy - b, sz * hz),
                    p(sx * (hx - b), -hy + b, sz * hz),
                );
                self.face(
                    if sx * sz < 0.0 {
                        [a, c, d, e]
                    } else {
                        [c, a, e, d]
                    },
                    edge,
                );
            }
        }
        for sx in signs {
            for sy in signs {
                let (a, c) = (
                    p(sx * hx, sy * (hy - b), -hz + b),
                    p(sx * hx, sy * (hy - b), hz - b),
                );
                let (d, e) = (
                    p(sx * (hx - b), sy * hy, hz - b),
                    p(sx * (hx - b), sy * hy, -hz + b),
                );
                self.face(
                    if sx * sy < 0.0 {
                        [a, c, d, e]
                    } else {
                        [c, a, e, d]
                    },
                    edge,
                );
            }
        }
        for sx in signs {
            for sy in signs {
                for sz in signs {
                    let corners = [
                        p(sx * hx, sy * (hy - b), sz * (hz - b)),
                        p(sx * (hx - b), sy * hy, sz * (hz - b)),
                        p(sx * (hx - b), sy * (hy - b), sz * hz),
                    ];
                    let corners = if sx * sy * sz > 0.0 {
                        corners
                    } else {
                        [corners[2], corners[1], corners[0]]
                    };
                    let uvs = match edge {
                        Some(edge) => {
                            let (v0, v1) = strip_v(edge);
                            [[0.0, v1], [0.05, v1], [0.025, v0]]
                        }
                        None => {
                            let normal = unit(cross(
                                sub(corners[1], corners[0]),
                                sub(corners[2], corners[0]),
                            ));
                            corners.map(|c| self.metres(c, normal))
                        }
                    };
                    self.triangle(corners, uvs, None);
                }
            }
        }
    }

    /// A kit box with the usual worn edge.
    pub fn kit(&mut self, centre: V3, size: V3, strip: &str, bevel: f32) {
        self.block(centre, size, Some(strip), bevel, "edge");
    }

    /// A cylinder or, with two radii, a cone's frustum, from `base` along `axis`, smooth round
    /// the side. U goes round it.
    #[allow(clippy::too_many_arguments)]
    pub fn tube(
        &mut self,
        base: V3,
        radius: (f32, f32),
        long: f32,
        strip: &str,
        axis: Axis,
        segments: u32,
        cap_strip: Option<&str>,
    ) {
        let place = |angle: f32, along: f32, r: f32| {
            let (c, s) = (angle.cos() * r, angle.sin() * r);
            add(
                base,
                match axis {
                    Axis::Y => [c, along, s],
                    Axis::X => [along, c, s],
                    Axis::Z => [c, s, along],
                },
            )
        };
        // The side leans by as much as the radii differ over its length.
        let lean = (radius.0 - radius.1) / long.max(1e-6);
        let outward = |angle: f32| {
            let (c, s) = (angle.cos(), angle.sin());
            unit(match axis {
                Axis::Y => [c, lean, s],
                Axis::X => [lean, c, s],
                Axis::Z => [c, s, lean],
            })
        };
        // Which way round is outside depends on the axis's handedness.
        let flip = axis == Axis::Y;
        let (v0, v1) = strip_v(strip);
        let around = TAU * radius.0.max(radius.1) / KIT_METRES;
        for k in 0..segments {
            let (a0, a1) = (
                TAU * k as f32 / segments as f32,
                TAU * (k + 1) as f32 / segments as f32,
            );
            let mut corners = [
                place(a0, 0.0, radius.0),
                place(a1, 0.0, radius.0),
                place(a1, long, radius.1),
                place(a0, long, radius.1),
            ];
            let mut normals = [outward(a0), outward(a1), outward(a1), outward(a0)];
            let (u0, u1) = (
                around * k as f32 / segments as f32,
                around * (k + 1) as f32 / segments as f32,
            );
            let mut uvs = [[u0, v1], [u1, v1], [u1, v0], [u0, v0]];
            if flip {
                corners.reverse();
                normals.reverse();
                uvs.reverse();
            }
            self.quad(corners, uvs, Some(normals));
        }
        let Some(cap) = cap_strip else {
            return;
        };
        let (c0, c1) = strip_v(cap);
        let middle = (c0 + c1) / 2.0;
        for (along, r, top) in [(0.0, radius.0, false), (long, radius.1, true)] {
            if r <= 0.0 {
                continue;
            }
            let centre = place(0.0, along, 0.0);
            for k in 0..segments {
                let (a0, a1) = (
                    TAU * k as f32 / segments as f32,
                    TAU * (k + 1) as f32 / segments as f32,
                );
                let rim = [place(a0, along, r), place(a1, along, r)];
                let corners = if top != flip {
                    [centre, rim[0], rim[1]]
                } else {
                    [centre, rim[1], rim[0]]
                };
                self.triangle(corners, [[0.1, middle], [0.0, c1], [0.2, c1]], None);
            }
        }
    }

    /// A plain cylinder with both ends closed.
    pub fn cylinder(
        &mut self,
        base: V3,
        radius: f32,
        long: f32,
        strip: &str,
        axis: Axis,
        segments: u32,
    ) {
        self.tube(
            base,
            (radius, radius),
            long,
            strip,
            axis,
            segments,
            Some(strip),
        );
    }

    /// A lump of rock: a sphere pushed in and out by noise and squashed to `size`, textured in
    /// metres from whichever side each facet faces most, which is how a tiling rock texture
    /// goes round a thing with no seams worth the name. `flat_base` sinks the bottom into the
    /// ground so that it sits rather than balances.
    pub fn rock(&mut self, centre: V3, size: V3, seed: u32, roughness: f32, flat_base: bool) {
        let (rings, around) = (7u32, 10u32);
        let point = |ring: u32, k: u32| -> V3 {
            let polar = PI * ring as f32 / rings as f32;
            let angle = TAU * (k % around) as f32 / around as f32;
            let on = [
                polar.sin() * angle.cos(),
                polar.cos(),
                polar.sin() * angle.sin(),
            ];
            let bump = 1.0
                + roughness * (lumps(seed, on, 1.7) - 0.5) * 1.4
                + roughness * 0.4 * (lumps(seed + 7, on, 4.3) - 0.5);
            let mut at = [
                on[0] * bump * size[0] / 2.0,
                on[1] * bump * size[1] / 2.0,
                on[2] * bump * size[2] / 2.0,
            ];
            if flat_base {
                at[1] = at[1].max(-size[1] * 0.3);
            }
            add(centre, at)
        };
        for ring in 0..rings {
            for k in 0..around {
                let corners = [
                    point(ring + 1, k),
                    point(ring + 1, k + 1),
                    point(ring, k + 1),
                    point(ring, k),
                ];
                let normal = unit(cross(
                    sub(corners[1], corners[0]),
                    sub(corners[3], corners[0]),
                ));
                let normal = if length(normal) > 0.0 {
                    normal
                } else {
                    unit(sub(corners[0], centre))
                };
                let uvs = corners.map(|c| self.metres(c, normal));
                if ring == 0 {
                    self.triangle(
                        [corners[0], corners[1], corners[2]],
                        [uvs[0], uvs[1], uvs[2]],
                        None,
                    );
                } else if ring == rings - 1 {
                    self.triangle(
                        [corners[0], corners[2], corners[3]],
                        [uvs[0], uvs[2], uvs[3]],
                        None,
                    );
                } else {
                    self.quad(corners, uvs, None);
                }
            }
        }
    }

    /// A spike of rock or ice: a leaning cone with a ragged foot, in metres.
    pub fn spike(&mut self, base: V3, radius: f32, tall: f32, seed: u32, sides: u32) {
        let tip = add(
            base,
            [
                (hash(seed, 1, 0, 0) - 0.5) * radius,
                tall,
                (hash(seed, 2, 0, 0) - 0.5) * radius,
            ],
        );
        let foot = |k: u32| {
            let angle = TAU * (k % sides) as f32 / sides as f32;
            let r = radius * (0.75 + 0.5 * hash(seed, k as i32 % sides as i32, 3, 0));
            add(base, [angle.cos() * r, 0.0, angle.sin() * r])
        };
        for k in 0..sides {
            let corners = [foot(k + 1), foot(k), tip];
            let normal = unit(cross(
                sub(corners[1], corners[0]),
                sub(corners[2], corners[0]),
            ));
            let uvs = corners.map(|c| self.metres(c, normal));
            self.triangle(corners, uvs, None);
        }
    }

    /// Adds another mesh to this one, turned about Y by `yaw` radians and moved to `at`. How a
    /// sector's dressing becomes one mesh instead of a hundred: a rib, a beam and a skirting
    /// drawn one at a time cost far more than the triangles in them.
    pub fn merge(&mut self, other: &Mesh, at: V3, yaw: f32) {
        let (c, s) = (yaw.cos(), yaw.sin());
        let turn = |v: V3| [v[0] * c + v[2] * s, v[1], -v[0] * s + v[2] * c];
        let start = self.positions.len() as u32;
        self.positions
            .extend(other.positions.iter().map(|p| add(turn(*p), at)));
        self.normals.extend(other.normals.iter().map(|n| turn(*n)));
        self.uvs.extend_from_slice(&other.uvs);
        self.indices.extend(other.indices.iter().map(|i| start + i));
    }

    /// A copy turned about its own origin: by `yaw` about Y, then `pitch` about X, then `roll`
    /// about Z, in radians. For the parts of a model that lean - a dish, a mortar's tube, a
    /// plate torn loose - since a box can only be built square to the axes.
    pub fn turned(&self, yaw: f32, pitch: f32, roll: f32) -> Mesh {
        let (cy, sy, cp, sp, cr, sr) = (
            yaw.cos(),
            yaw.sin(),
            pitch.cos(),
            pitch.sin(),
            roll.cos(),
            roll.sin(),
        );
        let turn = |v: V3| {
            let v = [v[0] * cr - v[1] * sr, v[0] * sr + v[1] * cr, v[2]];
            let v = [v[0], v[1] * cp - v[2] * sp, v[1] * sp + v[2] * cp];
            [v[0] * cy + v[2] * sy, v[1], -v[0] * sy + v[2] * cy]
        };
        Mesh {
            positions: self.positions.iter().map(|p| turn(*p)).collect(),
            normals: self.normals.iter().map(|n| turn(*n)).collect(),
            ..self.clone()
        }
    }

    /// The smallest box round the mesh: its low corner and its high one.
    pub fn bounds(&self) -> (V3, V3) {
        let mut low = [f32::MAX; 3];
        let mut high = [f32::MIN; 3];
        for p in &self.positions {
            for k in 0..3 {
                low[k] = low[k].min(p[k]);
                high[k] = high[k].max(p[k]);
            }
        }
        (low, high)
    }

    /// Writes the mesh as a binary glTF: geometry only, since the scene says what material an
    /// entity wears. Binary because a level's dressing is a few megabytes of vertices, and as
    /// text - base64 inside JSON - it is a third more again, all of it in the repository.
    pub fn write(&self, path: &Path, name: &str) {
        assert!(!self.is_empty(), "`{name}` has no triangles");
        let mut blob: Vec<u8> = Vec::new();
        for p in &self.positions {
            blob.extend(p.iter().flat_map(|v| v.to_le_bytes()));
        }
        for n in &self.normals {
            blob.extend(n.iter().flat_map(|v| v.to_le_bytes()));
        }
        for uv in &self.uvs {
            blob.extend(uv.iter().flat_map(|v| v.to_le_bytes()));
        }
        let count = self.positions.len();
        let wide = count > 65_535;
        let index_at = blob.len();
        for index in &self.indices {
            if wide {
                blob.extend(index.to_le_bytes());
            } else {
                blob.extend((*index as u16).to_le_bytes());
            }
        }
        let index_bytes = blob.len() - index_at;
        while !blob.len().is_multiple_of(4) {
            blob.push(0);
        }
        let (low, high) = self.bounds();
        let list = |v: V3| format!("[{},{},{}]", v[0], v[1], v[2]);
        let mut json = format!(
            concat!(
                "{{\"asset\":{{\"version\":\"2.0\",\"generator\":\"Ackee make_breachline_assets\"}},\"scene\":0,",
                "\"scenes\":[{{\"nodes\":[0]}}],\"nodes\":[{{\"name\":\"{name}\",\"mesh\":0}}],",
                "\"meshes\":[{{\"name\":\"{name}\",\"primitives\":[{{\"attributes\":{{\"POSITION\":0,\"NORMAL\":1,\"TEXCOORD_0\":2}},\"indices\":3}}]}}],",
                "\"accessors\":[",
                "{{\"bufferView\":0,\"componentType\":5126,\"count\":{count},\"type\":\"VEC3\",\"min\":{low},\"max\":{high}}},",
                "{{\"bufferView\":1,\"componentType\":5126,\"count\":{count},\"type\":\"VEC3\"}},",
                "{{\"bufferView\":2,\"componentType\":5126,\"count\":{count},\"type\":\"VEC2\"}},",
                "{{\"bufferView\":3,\"componentType\":{index_type},\"count\":{indices},\"type\":\"SCALAR\"}}],",
                "\"bufferViews\":[",
                "{{\"buffer\":0,\"byteOffset\":0,\"byteLength\":{vec3},\"target\":34962}},",
                "{{\"buffer\":0,\"byteOffset\":{vec3},\"byteLength\":{vec3},\"target\":34962}},",
                "{{\"buffer\":0,\"byteOffset\":{uv_at},\"byteLength\":{vec2},\"target\":34962}},",
                "{{\"buffer\":0,\"byteOffset\":{index_at},\"byteLength\":{index_bytes},\"target\":34963}}],",
                "\"buffers\":[{{\"byteLength\":{total}}}]}}",
            ),
            name = name,
            count = count,
            low = list(low),
            high = list(high),
            index_type = if wide { 5125 } else { 5123 },
            indices = self.indices.len(),
            vec3 = count * 12,
            uv_at = count * 24,
            vec2 = count * 8,
            index_at = index_at,
            index_bytes = index_bytes,
            total = blob.len(),
        )
        .into_bytes();
        // A chunk is a multiple of four bytes long: the JSON is padded with spaces.
        while json.len() % 4 != 0 {
            json.push(b' ');
        }
        let mut file: Vec<u8> = Vec::with_capacity(28 + json.len() + blob.len());
        file.extend(b"glTF");
        file.extend(2u32.to_le_bytes());
        file.extend((28 + json.len() as u32 + blob.len() as u32).to_le_bytes());
        file.extend((json.len() as u32).to_le_bytes());
        file.extend(b"JSON");
        file.extend(&json);
        file.extend((blob.len() as u32).to_le_bytes());
        file.extend(b"BIN ");
        file.extend(&blob);
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder).expect("the models folder can be made");
        }
        std::fs::write(path, file).expect("the model can be written");
    }
}
