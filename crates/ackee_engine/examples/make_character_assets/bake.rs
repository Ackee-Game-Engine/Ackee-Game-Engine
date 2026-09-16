//! Bakes the character's texture maps.
//!
//! The mesh is rasterized into the atlas once, which gives every texel the world position and
//! normal of the surface it covers plus the ambient occlusion interpolated from the vertices.
//! The maps are then painted from those in 3D — skin tone by body region, the features of the
//! face by where they sit on the head, fabric by weave — so the maps line up with the geometry
//! by construction, whatever the charts look like.

use ackee_engine::core::math::{Vec2, Vec3};
use image::{GrayImage, Luma, Rgb, RgbImage, Rgba, RgbaImage};

use crate::figure::{self, EYE, EYE_RADIUS, HEAD_CENTRE, mirror};
use crate::mesh::{Mesh, Part, falloff, smoothstep};
use crate::noise::{cells3, fbm3, noise2, noise3};

/// Base colour and normal are baked at this size; roughness and occlusion, which carry less
/// detail than the pores and the weave do, at half of it.
const SIZE: usize = 2048;
const HALF: usize = SIZE / 2;

/// The surface behind each texel of the atlas, as arrays rather than one array of structs:
/// there are four million texels, and this is a few hundred megabytes smaller that way.
#[derive(Debug)]
struct Surfels {
    filled: Vec<bool>,
    position: Vec<Vec3>,
    normal: Vec<Vec3>,
    part: Vec<u8>,
    occlusion: Vec<f32>,
}

impl Surfels {
    fn new() -> Self {
        Self {
            filled: vec![false; SIZE * SIZE],
            position: vec![Vec3::ZERO; SIZE * SIZE],
            normal: vec![Vec3::Y; SIZE * SIZE],
            part: vec![0; SIZE * SIZE],
            occlusion: vec![1.0; SIZE * SIZE],
        }
    }

    fn copy(&mut self, to: usize, from: usize) {
        self.filled[to] = true;
        self.position[to] = self.position[from];
        self.normal[to] = self.normal[from];
        self.part[to] = self.part[from];
        self.occlusion[to] = self.occlusion[from];
    }
}

/// What a texel's surface looks like.
#[derive(Clone, Copy, Debug)]
struct Surface {
    /// sRGB, as stored in the base colour map.
    colour: Vec3,
    alpha: f32,
    roughness: f32,
    metallic: f32,
    /// Fine relief; the normal map is its slope, so only differences matter.
    height: f32,
}

#[derive(Debug)]
pub struct Maps {
    pub base_colour: RgbaImage,
    pub normal: RgbImage,
    pub metallic_roughness: RgbImage,
    pub occlusion: GrayImage,
}

pub fn bake(mesh: &Mesh) -> Maps {
    let occlusion = vertex_occlusion(mesh);
    let mut surfels = rasterize(mesh, &occlusion);
    dilate(&mut surfels);

    let mut base_colour = RgbaImage::new(SIZE as u32, SIZE as u32);
    let mut heights = vec![0.0f32; SIZE * SIZE];
    let mut roughness = vec![1.0f32; SIZE * SIZE];
    let mut metallic = vec![0.0f32; SIZE * SIZE];
    for index in 0..SIZE * SIZE {
        if !surfels.filled[index] {
            continue;
        }
        let (x, y) = ((index % SIZE) as u32, (index / SIZE) as u32);
        let surface = paint(&surfels, index);
        heights[index] = surface.height;
        roughness[index] = surface.roughness;
        metallic[index] = surface.metallic;
        base_colour.put_pixel(
            x,
            y,
            Rgba([
                byte(surface.colour.x),
                byte(surface.colour.y),
                byte(surface.colour.z),
                byte(surface.alpha),
            ]),
        );
    }

    let mut metallic_roughness = RgbImage::new(HALF as u32, HALF as u32);
    let mut occlusion_map = GrayImage::new(HALF as u32, HALF as u32);
    for y in 0..HALF {
        for x in 0..HALF {
            // Average the four texels of the full-size maps this one covers.
            let mut rough = 0.0;
            let mut metal = 0.0;
            let mut occluded = 0.0;
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let index = (y * 2 + dy) * SIZE + x * 2 + dx;
                rough += roughness[index];
                metal += metallic[index];
                occluded += surfels.occlusion[index];
            }
            metallic_roughness.put_pixel(
                x as u32,
                y as u32,
                Rgb([0, byte(rough / 4.0), byte(metal / 4.0)]),
            );
            occlusion_map.put_pixel(x as u32, y as u32, Luma([byte(occluded / 4.0)]));
        }
    }
    let normal = normal_map(&heights, &surfels);
    Maps {
        base_colour,
        normal,
        metallic_roughness,
        occlusion: occlusion_map,
    }
}

fn byte(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

// ----- Rasterizing the atlas ---------------------------------------------------------------

fn rasterize(mesh: &Mesh, occlusion: &[f32]) -> Surfels {
    let mut surfels = Surfels::new();
    for [a, b, c] in mesh.triangles() {
        let uv: Vec<Vec2> = [a, b, c]
            .iter()
            .map(|&i| {
                let uv = mesh.uvs[i as usize];
                Vec2::new(uv[0] * SIZE as f32 - 0.5, uv[1] * SIZE as f32 - 0.5)
            })
            .collect();
        let area = edge(uv[0], uv[1], uv[2]);
        if area.abs() < 1e-9 {
            continue;
        }
        let min = uv[0].min(uv[1]).min(uv[2]).floor().max(Vec2::ZERO);
        let max = uv[0]
            .max(uv[1])
            .max(uv[2])
            .ceil()
            .min(Vec2::splat(SIZE as f32 - 1.0));
        if max.x < min.x || max.y < min.y {
            continue;
        }
        for y in (min.y as usize)..=(max.y as usize) {
            for x in (min.x as usize)..=(max.x as usize) {
                let p = Vec2::new(x as f32, y as f32);
                let w = Vec3::new(
                    edge(uv[1], uv[2], p) / area,
                    edge(uv[2], uv[0], p) / area,
                    edge(uv[0], uv[1], p) / area,
                );
                // A little slack claims the texels a triangle only clips, so that filtering
                // near a chart's edge never reaches into empty space.
                if w.min_element() < -0.4 {
                    continue;
                }
                let at = |values: [Vec3; 3]| values[0] * w.x + values[1] * w.y + values[2] * w.z;
                let index = y * SIZE + x;
                surfels.filled[index] = true;
                surfels.position[index] = at([
                    mesh.positions[a as usize],
                    mesh.positions[b as usize],
                    mesh.positions[c as usize],
                ]);
                surfels.normal[index] = at([
                    mesh.normals[a as usize],
                    mesh.normals[b as usize],
                    mesh.normals[c as usize],
                ])
                .normalize_or(Vec3::Y);
                surfels.part[index] = mesh.parts[a as usize];
                surfels.occlusion[index] = (occlusion[a as usize] * w.x
                    + occlusion[b as usize] * w.y
                    + occlusion[c as usize] * w.z)
                    .clamp(0.0, 1.0);
            }
        }
    }
    surfels
}

fn edge(a: Vec2, b: Vec2, p: Vec2) -> f32 {
    (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x)
}

/// Grows the baked texels a few pixels past the edge of each chart, so that filtering and
/// mipmapping never pull in empty space.
fn dilate(surfels: &mut Surfels) {
    for _ in 0..8 {
        let filled = surfels.filled.clone();
        for y in 0..SIZE {
            for x in 0..SIZE {
                let index = y * SIZE + x;
                if filled[index] {
                    continue;
                }
                let mut source = None;
                'search: for dy in -1i32..=1 {
                    for dx in -1i32..=1 {
                        let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                        if nx < 0 || ny < 0 || nx >= SIZE as i32 || ny >= SIZE as i32 {
                            continue;
                        }
                        let neighbour = ny as usize * SIZE + nx as usize;
                        if filled[neighbour] {
                            source = Some(neighbour);
                            break 'search;
                        }
                    }
                }
                if let Some(source) = source {
                    surfels.copy(index, source);
                }
            }
        }
    }
}

// ----- Ambient occlusion -------------------------------------------------------------------

/// Occlusion at every vertex, from rays traced through a voxel grid of the figure. Baking it
/// per vertex and interpolating is enough here: the map only darkens ambient light, and the
/// mesh is finer than the occlusion it would resolve.
fn vertex_occlusion(mesh: &Mesh) -> Vec<f32> {
    const CELL: f32 = 0.0085;
    const RAYS: usize = 48;
    const REACH: f32 = 0.30;
    let (min, max) = mesh.positions.iter().fold(
        (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
        |(lo, hi), p| (lo.min(*p), hi.max(*p)),
    );
    let origin = min - Vec3::splat(CELL * 2.0);
    let size = ((max - origin) / CELL).ceil() + Vec3::splat(2.0);
    let dims = [size.x as usize, size.y as usize, size.z as usize];
    let mut solid = vec![false; dims[0] * dims[1] * dims[2]];
    let cell_of = |p: Vec3| -> Option<usize> {
        let cell = ((p - origin) / CELL).floor();
        if cell.min_element() < 0.0
            || cell.x as usize >= dims[0]
            || cell.y as usize >= dims[1]
            || cell.z as usize >= dims[2]
        {
            return None;
        }
        Some((cell.z as usize * dims[1] + cell.y as usize) * dims[0] + cell.x as usize)
    };
    for [a, b, c] in mesh.triangles() {
        let [p0, p1, p2] = [
            mesh.positions[a as usize],
            mesh.positions[b as usize],
            mesh.positions[c as usize],
        ];
        let longest = p0.distance(p1).max(p0.distance(p2)).max(p1.distance(p2));
        let steps = (longest / (CELL * 0.5)).ceil().max(1.0) as usize;
        for i in 0..=steps {
            for j in 0..=(steps - i) {
                let point = p0
                    + (p1 - p0) * (i as f32 / steps as f32)
                    + (p2 - p0) * (j as f32 / steps as f32);
                if let Some(index) = cell_of(point) {
                    solid[index] = true;
                }
            }
        }
    }
    // A fixed set of directions over the hemisphere, spread by the golden angle and weighted
    // towards the normal the way diffuse light is.
    let directions: Vec<(Vec3, f32)> = (0..RAYS)
        .map(|i| {
            let t = (i as f32 + 0.5) / RAYS as f32;
            let radius = t.sqrt();
            let angle = i as f32 * 2.399_963_2;
            let (sin, cos) = angle.sin_cos();
            let up = (1.0 - t).sqrt();
            (Vec3::new(cos * radius, sin * radius, up), up)
        })
        .collect();
    mesh.positions
        .iter()
        .zip(&mesh.normals)
        .map(|(&position, &normal)| {
            let right = if normal.x.abs() < 0.9 {
                Vec3::X
            } else {
                Vec3::Y
            }
            .cross(normal)
            .normalize_or(Vec3::X);
            let forward = normal.cross(right);
            let start = position + normal * (CELL * 1.2);
            let mut lit = 0.0;
            let mut total = 0.0;
            for (direction, weight) in &directions {
                let ray = right * direction.x + forward * direction.y + normal * direction.z;
                let mut distance = CELL;
                let mut blocked = 0.0f32;
                while distance < REACH {
                    if cell_of(start + ray * distance).is_some_and(|index| solid[index]) {
                        // A near hit blocks more light than a distant one.
                        blocked = 1.0 - smoothstep(REACH * 0.35, REACH, distance);
                        break;
                    }
                    distance += CELL * 0.75;
                }
                lit += weight * (1.0 - blocked);
                total += weight;
            }
            (lit / total).clamp(0.0, 1.0).powf(1.15)
        })
        .collect()
}

// ----- Painting -----------------------------------------------------------------------------

fn srgb(r: u8, g: u8, b: u8) -> Vec3 {
    Vec3::new(r as f32, g as f32, b as f32) / 255.0
}

fn mix(a: Vec3, b: Vec3, t: f32) -> Vec3 {
    a + (b - a) * t.clamp(0.0, 1.0)
}

fn paint(surfels: &Surfels, index: usize) -> Surface {
    let position = surfels.position[index];
    let normal = surfels.normal[index];
    match surfels.part[index] {
        p if p == Part::Face as u8 => face(position),
        p if p == Part::Skin as u8 => skin(position, normal),
        p if p == Part::Lid as u8 => lid(position, normal),
        p if p == Part::Eye as u8 => eye(position),
        p if p == Part::Hair as u8 => hair(position),
        p if p == Part::Shirt as u8 => shirt(position),
        p if p == Part::Trousers as u8 => trousers(position),
        p if p == Part::Shoe as u8 => shoe(position),
        _ => skin(position, normal),
    }
}

/// Bare skin: a warm mid tone that drifts from place to place, with pores in the relief and a
/// sheen that varies with how oily the skin is there.
fn skin(p: Vec3, normal: Vec3) -> Surface {
    let base = srgb(193, 140, 110);
    // Large, slow variation in tone, then blotchier reds on top of it.
    let drift = fbm3(p * 9.0, 4, 11) - 0.5;
    let blotch = (fbm3(p * 26.0, 3, 23) - 0.5).max(0.0);
    let mut colour = base * (1.0 + 0.14 * drift);
    colour = mix(colour, srgb(184, 106, 92), 0.36 * blotch);
    // Blood sits closer to the surface at the knuckles and the elbows.
    let warm: f32 = [
        Vec3::new(0.238, 0.790, 0.010),
        Vec3::new(-0.238, 0.790, 0.010),
        Vec3::new(0.206, 1.135, -0.004),
        Vec3::new(-0.206, 1.135, -0.004),
    ]
    .iter()
    .map(|&centre| falloff(p.distance(centre), 0.10))
    .sum();
    colour = mix(colour, srgb(191, 118, 100), 0.30 * warm.min(1.0));
    // Skin is a little darker where the sun reaches it, and cooler in the shade of a fold.
    colour *= 1.0 - 0.05 * normal.y.max(0.0);
    let deep = fbm3(p * 4.5, 3, 47);
    colour = mix(colour, srgb(206, 146, 118), (deep - 0.5).max(0.0) * 0.5);
    colour = mix(colour, srgb(176, 136, 116), (0.5 - deep).max(0.0) * 0.35);
    let pores = cells3(p * 900.0, 5) * 0.55 + fbm3(p * 420.0, 2, 7) * 0.45;
    let fine = fbm3(p * 160.0, 3, 13);
    Surface {
        colour,
        alpha: 1.0,
        roughness: (0.49 + 0.12 * (fine - 0.5) - 0.07 * blotch).clamp(0.28, 0.68),
        metallic: 0.0,
        height: 0.48 * pores + 0.30 * fine,
    }
}

/// The head: skin, with the features painted where the sculpt put them.
fn face(p: Vec3) -> Surface {
    let mut surface = skin(p, Vec3::Y);
    let q = p - HEAD_CENTRE;
    let front = smoothstep(-0.01, -0.04, q.z);
    let mirrored = Vec3::new(q.x.abs(), q.y, q.z);

    // The lips, with their vertical creases and a wetter sheen.
    let lip_shape =
        ((q - Vec3::new(0.0, -0.0722, -0.087)) / Vec3::new(0.0310, 0.0180, 0.030)).length();
    let lip = falloff(lip_shape, 1.0) * front;
    if lip > 0.0 {
        surface.colour = mix(surface.colour, srgb(158, 82, 78), lip.min(1.0));
        surface.roughness += (0.34 - surface.roughness) * lip * 0.9;
        let creases = (noise2(q.x * 620.0, q.y * 60.0, 31) - 0.5).abs();
        surface.height += lip * (0.5 - creases * 1.4);
        // The line between the lips.
        let line = falloff((q.y + 0.0722).abs(), 0.0038) * falloff(q.x.abs(), 0.033);
        surface.colour = mix(surface.colour, srgb(120, 62, 58), line * front * 0.8);
        surface.height -= line * front * 1.4;
    }
    // Nostrils and the crease around each wing of the nose.
    let nostril = falloff(
        ((mirrored - Vec3::new(0.0120, -0.0480, -0.0900)) / Vec3::new(0.0070, 0.0060, 0.013))
            .length(),
        1.0,
    );
    surface.colour = mix(surface.colour, srgb(84, 50, 42), nostril * front * 0.95);
    surface.height -= nostril * front * 2.0;
    let alar = falloff(
        ((mirrored - Vec3::new(0.0215, -0.0415, -0.0800)) / Vec3::new(0.0055, 0.013, 0.013))
            .length(),
        1.0,
    );
    surface.height -= alar * front * 0.8;
    surface.colour = mix(surface.colour, srgb(178, 116, 98), alar * front * 0.35);

    // Around the eyes: the socket is a touch darker and cooler, the inner corner pinker.
    for eye in [EYE, mirror(EYE)] {
        let to_eye = q - eye;
        let socket = falloff(to_eye.length(), 0.040) * front;
        surface.colour = mix(surface.colour, srgb(168, 116, 100), socket * 0.30);
        let corner = falloff(
            (to_eye - Vec3::new(-eye.x.signum() * 0.016, -0.002, 0.004)).length(),
            0.010,
        );
        surface.colour = mix(surface.colour, srgb(186, 108, 100), corner * front * 0.5);
        // The crease of the upper lid.
        let crease = falloff((to_eye - Vec3::new(0.0, 0.0175, 0.0)).length(), 0.016);
        surface.colour = mix(surface.colour, srgb(172, 118, 100), crease * front * 0.45);
        surface.height -= crease * front * 0.6;
    }
    // The eyebrows: an arch over each brow ridge, thicker at the inner end, broken up by
    // the hairs that make it.
    for eye in [EYE, mirror(EYE)] {
        // -1 at the inner end of the brow, +1 at the outer end.
        let along = (q.x.abs() - eye.x.abs()) / 0.021;
        let arch =
            eye.y + 0.0205 + 0.0050 * (1.0 - along * along).max(0.0) - 0.0060 * along.max(0.0);
        let thickness = 0.0030
            * smoothstep(-1.05, -0.75, along)
            * smoothstep(1.25, 0.85, along)
            * (1.0 - 0.35 * along.max(0.0));
        let hairs =
            noise2(q.x * 900.0, (q.y - arch) * 320.0, 97) * 0.5 + fbm3(q * 520.0, 2, 101) * 0.5;
        let brow = falloff(
            (q.y - arch).abs(),
            thickness.max(0.0006) * (0.75 + 0.5 * hairs),
        ) * front;
        // Only the near side of the face has this brow on it.
        let side = f32::from(q.x * eye.x >= 0.0);
        let brow = brow * side;
        surface.colour = mix(surface.colour, srgb(43, 30, 23), brow.min(1.0));
        surface.roughness += 0.10 * brow;
        surface.height += brow * (0.4 + 0.8 * hairs);
    }

    // Cheeks and the tip of the nose catch colour; the forehead and the nose are oilier.
    let cheek = falloff(
        (mirrored - Vec3::new(0.0510, -0.0230, -0.0640)).length(),
        0.042,
    );
    surface.colour = mix(surface.colour, srgb(199, 124, 108), cheek * front * 0.40);
    let nose_tip = falloff((q - Vec3::new(0.0, -0.0330, -0.1035)).length(), 0.022);
    surface.colour = mix(surface.colour, srgb(202, 130, 112), nose_tip * 0.35);
    let shine = (falloff((q - Vec3::new(0.0, 0.0470, -0.0840)).length(), 0.050)
        + nose_tip
        + falloff(
            (mirrored - Vec3::new(0.0510, -0.0060, -0.0600)).length(),
            0.030,
        ))
    .min(1.0);
    surface.roughness -= 0.13 * shine * front;

    // Stubble on the jaw and above the lip: speckled and slightly cool.
    let beard_zone = smoothstep(-0.038, -0.065, q.y)
        * smoothstep(0.068, 0.034, q.x.abs())
        * front
        * (1.0 - falloff(lip_shape * 0.9, 1.0));
    let philtrum = falloff((q - Vec3::new(0.0, -0.0595, -0.0890)).length(), 0.018) * front;
    let beard = (beard_zone + philtrum * 0.8).min(1.0);
    if beard > 0.01 {
        let speckle = smoothstep(0.42, 0.62, cells3(p * 1500.0, 91));
        surface.colour = mix(
            surface.colour,
            srgb(146, 114, 101),
            beard * 0.17 * (0.40 + 0.60 * speckle),
        );
        surface.roughness += 0.06 * beard;
        surface.height += 0.35 * beard * speckle;
    }
    // The ears are thin enough to let more red through, and darker in the hollow.
    let ear = falloff(
        (mirrored - Vec3::new(0.0855, -0.0180, 0.0230)).length(),
        0.038,
    );
    surface.colour = mix(surface.colour, srgb(199, 128, 110), ear * 0.45);
    // Where hair grows, the scalp is dark, so nothing pale shows between the strands.
    let scalp = smoothstep(0.0, 0.004, figure::hair_cover(p));
    surface.colour = mix(surface.colour, srgb(74, 52, 42), scalp * 0.75);
    surface.roughness = surface.roughness.clamp(0.26, 0.74);
    surface
}

/// The eyelids: skin outside, a dark lash line along the margin.
fn lid(p: Vec3, normal: Vec3) -> Surface {
    let mut surface = skin(p, normal);
    let q = p - HEAD_CENTRE;
    let eye = if q.x > 0.0 { EYE } else { mirror(EYE) };
    // The margin is the part of the lid nearest the front of the eye.
    let local = (q - eye).normalize_or(Vec3::NEG_Z);
    let margin = smoothstep(0.55, 0.92, (-local.z).max(0.0));
    // The upper lid is the one above the eye's middle; its margin carries the lashes.
    let upper = smoothstep(-0.1, 0.25, local.y);
    let lashes = noise2(p.x * 1400.0, p.y * 160.0, 109);
    let lash_line = smoothstep(0.72, 0.97, (-local.z).max(0.0)) * (0.55 + 0.75 * lashes);
    surface.colour = mix(surface.colour, srgb(96, 62, 52), margin * 0.6);
    surface.colour = mix(
        surface.colour,
        srgb(26, 19, 17),
        (lash_line * (0.35 + 0.65 * upper)).min(1.0),
    );
    surface.colour = mix(surface.colour, srgb(176, 120, 104), 0.25);
    surface.roughness = (surface.roughness - 0.08).max(0.28);
    surface
}

/// The eye: a white with its own shading, a brown iris with radial fibres, a dark limbal ring
/// and a black pupil. The cornea is the smoothest surface on the character, which is what
/// gives the eye its highlight.
fn eye(p: Vec3) -> Surface {
    let centre = HEAD_CENTRE + if p.x > 0.0 { EYE } else { mirror(EYE) };
    let local = (p - centre) / EYE_RADIUS;
    // 0 straight ahead, growing with the angle round the eyeball.
    let angle = local
        .normalize_or(Vec3::NEG_Z)
        .dot(Vec3::NEG_Z)
        .clamp(-1.0, 1.0)
        .acos();
    // 1 at the edge of the iris.
    let radius = angle / 0.56;
    let mut colour = srgb(226, 224, 221);
    // The upper lid shades the top of the eyeball, the lower one bounces a little light back.
    let from_above = local.normalize_or(Vec3::NEG_Z).y;
    colour *= 1.0 - 0.42 * smoothstep(-0.05, 0.75, from_above);
    colour *= 1.0 - 0.10 * smoothstep(-0.15, -0.85, from_above);
    // Veins, and the shadow the lids cast into the corners of the white.
    let veins = smoothstep(0.62, 0.96, fbm3(p * 700.0, 3, 61));
    colour = mix(
        colour,
        srgb(206, 150, 142),
        veins * 0.5 * smoothstep(0.9, 1.6, radius),
    );
    colour *= 1.0 - 0.18 * smoothstep(1.2, 2.2, radius);
    let mut roughness = 0.22;
    if radius < 1.06 {
        let fibres = fbm3(
            Vec3::new(local.x.atan2(local.y) * 5.2, radius * 10.0, 0.0),
            3,
            43,
        );
        let iris = mix(srgb(96, 66, 42), srgb(148, 110, 62), fibres);
        let iris = mix(iris, srgb(62, 44, 30), smoothstep(0.55, 1.0, radius));
        colour = mix(colour, iris, smoothstep(1.06, 0.98, radius));
        // The limbal ring, then the pupil.
        colour = mix(
            colour,
            srgb(38, 28, 22),
            falloff((radius - 0.98).abs(), 0.10) * 0.8,
        );
        colour = mix(colour, srgb(8, 7, 7), smoothstep(0.42, 0.34, radius));
        roughness = 0.14;
    }
    Surface {
        colour,
        alpha: 1.0,
        roughness,
        metallic: 0.0,
        height: 0.0,
    }
}

/// Hair: strands combed back over the scalp, cut out by the alpha at the hairline so the edge
/// of the shell never reads as a hard rim.
fn hair(p: Vec3) -> Surface {
    let q = p - HEAD_CENTRE;
    // Strands follow the direction the hair is combed in: back and down.
    let flow = Vec3::new(q.x * 3.4, q.y * 1.5 + q.z * 2.6, q.z * 0.6);
    let strand = fbm3(flow * 260.0, 3, 71);
    let fine = noise3(flow * 900.0, 83);
    let base = mix(srgb(38, 27, 21), srgb(72, 51, 37), strand);
    let colour = mix(base, srgb(120, 92, 66), (fine - 0.62).max(0.0) * 1.6);
    // The shell fades out along the hairline, and the strands break its edge up.
    let cover = figure::hair_cover(p);
    let edge = smoothstep(0.06, 0.34, cover);
    // Strands of different lengths cross the hairline, so the edge is never a clean curve.
    let fringe = fbm3(q * 900.0, 2, 131) - 0.5 + 0.7 * (noise3(q * 260.0, 137) - 0.5);
    let alpha = (edge * 1.6 - 0.42 + fringe * 0.9 * (1.0 - edge * 0.6)).clamp(0.0, 1.0);
    Surface {
        colour,
        alpha: if cover > 0.55 { 1.0 } else { alpha },
        // Hair is shiny along the strands; the variation stands in for that.
        roughness: (0.50 + 0.26 * strand).clamp(0.42, 0.78),
        metallic: 0.0,
        height: 0.8 * strand + 0.4 * fine,
    }
}

/// A woven cotton shirt: the weave in the relief, a little variation in the dye, and seams.
fn shirt(p: Vec3) -> Surface {
    let weave = weave_height(p, 760.0);
    let thread = fbm3(p * 260.0, 2, 17);
    let colour = mix(srgb(46, 82, 88), srgb(62, 104, 108), thread) * (0.95 + 0.10 * weave);
    // Seams: over the shoulders, down the sides, and around the collar and the hem.
    let shoulder = falloff((p.x.abs() - 0.118).abs(), 0.012) * smoothstep(1.34, 1.40, p.y);
    let side = falloff((p.x.abs() - 0.152).abs(), 0.010) * smoothstep(1.30, 1.20, p.y);
    let collar = falloff((p.y - 1.441).abs(), 0.009);
    let hem = falloff((p.y - 0.902).abs(), 0.009);
    let seam = (shoulder + side + collar + hem).min(1.0);
    Surface {
        colour: mix(colour, srgb(34, 62, 68), seam * 0.55),
        alpha: 1.0,
        roughness: (0.78 - 0.06 * thread + 0.05 * seam).clamp(0.6, 0.92),
        metallic: 0.0,
        height: weave * 0.9 + seam * 1.6,
    }
}

/// Trousers: a twill with a diagonal weave, worn lighter at the knees.
fn trousers(p: Vec3) -> Surface {
    let twill = ((p.x * 130.0 + p.y * 130.0).sin() * 0.5 + 0.5).powf(2.0);
    let weave = weave_height(p, 420.0) * 0.75 + twill * 0.25;
    let grain = fbm3(p * 190.0, 3, 29);
    let mut colour = mix(
        srgb(46, 48, 54),
        srgb(58, 61, 68),
        grain * 0.8 + twill * 0.2,
    );
    // Wear at the knees.
    let knee = falloff(
        Vec3::new(p.x.abs() - 0.098, p.y - 0.515, p.z + 0.060).length(),
        0.075,
    );
    colour = mix(colour, srgb(92, 95, 102), knee * 0.35);
    let seam = falloff((p.x.abs() - 0.096).abs(), 0.008) * smoothstep(0.95, 0.80, p.y);
    let waist = falloff((p.y - 0.998).abs(), 0.012);
    Surface {
        colour: mix(colour, srgb(38, 40, 46), (seam + waist).min(1.0) * 0.5),
        alpha: 1.0,
        roughness: (0.84 - 0.05 * grain).clamp(0.7, 0.95),
        metallic: 0.0,
        height: weave * 0.45 + (seam + waist).min(1.0) * 1.8,
    }
}

/// Leather shoes on a rubber sole.
fn shoe(p: Vec3) -> Surface {
    let sole = smoothstep(0.036, 0.022, p.y);
    let grain = cells3(p * 700.0, 37);
    let scuff = smoothstep(0.55, 0.9, fbm3(p * 60.0, 3, 53));
    let leather = mix(
        srgb(38, 30, 27),
        srgb(58, 46, 40),
        grain * 0.6 + scuff * 0.4,
    );
    let colour = mix(leather, srgb(26, 26, 28), sole);
    let laces = falloff((p.x.abs() - 0.100).abs(), 0.012)
        * smoothstep(-0.10, -0.03, p.z)
        * smoothstep(0.045, 0.075, p.y);
    Surface {
        colour: mix(colour, srgb(190, 182, 168), laces * 0.55),
        alpha: 1.0,
        roughness: (0.42 + 0.14 * grain) + (0.86 - (0.42 + 0.14 * grain)) * sole + 0.10 * laces,
        metallic: 0.0,
        height: grain * 0.5 + laces * 2.2 + sole * 0.4,
    }
}

/// A plain weave: threads crossing over and under at the surface's own scale.
fn weave_height(p: Vec3, frequency: f32) -> f32 {
    let warp = (p.y * frequency).sin();
    let weft = ((p.x + p.z) * frequency * 0.92).sin();
    let plain = (warp * weft * 0.5 + 0.5).powf(0.8);
    plain * 0.7 + fbm3(p * frequency * 0.08, 2, 5) * 0.3
}

// ----- The normal map ------------------------------------------------------------------------

/// Turns the relief into a tangent-space normal map. The relief is a height field in texture
/// space, so its slopes are the normal's X and Y directly, with +Y along the bitangent as glTF
/// expects. The map is written at half the size the relief was baked at, averaging four slopes
/// into each texel: the detail survives and the file is a quarter of the size.
fn normal_map(heights: &[f32], surfels: &Surfels) -> RgbImage {
    let mut image = RgbImage::new(HALF as u32, HALF as u32);
    let sample = |x: i32, y: i32| -> f32 {
        let x = x.clamp(0, SIZE as i32 - 1) as usize;
        let y = y.clamp(0, SIZE as i32 - 1) as usize;
        heights[y * SIZE + x]
    };
    for y in 0..HALF {
        for x in 0..HALF {
            let mut normal = Vec3::ZERO;
            let mut filled = 0;
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let (ix, iy) = ((x * 2 + dx) as i32, (y * 2 + dy) as i32);
                if !surfels.filled[iy as usize * SIZE + ix as usize] {
                    continue;
                }
                filled += 1;
                let slope_x = (sample(ix + 1, iy) - sample(ix - 1, iy)) * 0.5;
                let slope_y = (sample(ix, iy + 1) - sample(ix, iy - 1)) * 0.5;
                normal += Vec3::new(-slope_x * 2.6, slope_y * 2.6, 1.0).normalize();
            }
            let normal = if filled == 0 {
                Vec3::Z
            } else {
                normal.normalize_or(Vec3::Z)
            };
            image.put_pixel(
                x as u32,
                y as u32,
                Rgb([
                    byte(normal.x * 0.5 + 0.5),
                    byte(normal.y * 0.5 + 0.5),
                    byte(normal.z * 0.5 + 0.5),
                ]),
            );
        }
    }
    image
}
