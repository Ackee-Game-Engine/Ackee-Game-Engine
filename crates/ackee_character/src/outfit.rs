//! Outfits, and fitting them by proxy.
//!
//! An outfit is authored around the **base** body and worn by a morphed one. Between the two
//! stands a proxy binding: at authoring time each cloth vertex is tied to the three vertices of
//! the base body nearest to it ([`crate::proxy`]), and fitting is then the same sum twice
//! over — the cloth vertex moves by its proxies' weighted displacement, and its skin weights
//! are its proxies' skin weights merged and renormalised. Nothing about an outfit knows which
//! sliders exist, so a slider added tomorrow fits every outfit written today.
//!
//! The pieces themselves are generated, which is what makes them CC0. Most of an outfit is an
//! **offset shell**: the body's own triangles over a region, pushed out along their normals by
//! a few millimetres, which is exactly what a t-shirt is. What no shell can be — a skirt, which
//! leaves the body and hangs — is built as its own stack of rings, and is the part that carries
//! cloth weights.
//!
//! **One primitive per piece.** An outfit is a list of [`OutfitPiece`]s rather than one mesh,
//! and what simulates is always a piece of its own. Both cloth solvers count their budget in
//! particles per mesh, so a skirt sewn to the bodice above it is measured with the bodice's
//! vertices added to its own; a skirt that would simulate anywhere then follows the skin
//! everywhere. Split, the bodice is skinned because it never moved and the skirt blows.
//!
//! **Poke-through.** A body vertex with cloth within three centimetres of it is listed in
//! [`Outfit::hides`], and the bake drops the body triangles whose three corners are all
//! hidden. The list is measured rather than remembered, and eroded twice from its own edge, so
//! the body survives right up to a hem and stops a ring inside it: a shoulder never shows
//! through a shirt and a shirt never shows a hole.

use std::collections::{BTreeMap, BTreeSet};

use ackee_asset::{AlphaMode, MaterialData, MeshData};
use glam::Vec3;

use crate::base::HumanBase;
use crate::proxy::{self, ProxyBinding};
use crate::surface::{Build, Chart, ring, smoothstep, superellipse};

/// The side-car format itself lives beside the character file that names it, so the cook and
/// the engine can read one without linking the creator that wrote it.
pub use ackee_scene::character::{CLOTH_SUFFIX, ClothRegion, ClothSidecar};

/// One piece of an outfit: a mesh around the base body, which becomes a primitive of its own.
///
/// Most garments are one piece. What is split off is what simulates, because both cloth solvers
/// count their budget in particles **per mesh**: a bodice is most of a dress's vertices and none
/// of its motion, so a skirt sewn to one would be measured against the budget with the bodice's
/// vertices added to its own and drawn skinned for it. Split, each half is judged as what it is.
#[derive(Debug, Clone, PartialEq)]
pub struct OutfitPiece {
    /// The name its glTF primitive takes, which is also the name a cloth region calls it by.
    pub name: String,
    /// The cloth in the base's rest pose. [`MeshData::cloth`] carries the paint: 0 pins a
    /// vertex to the skin, 1 lets the solver have it. It rides in glTF's `_CLOTH` attribute,
    /// which is what the side-car reference says a painted mesh carries, and a piece that does
    /// not simulate carries none.
    pub mesh: MeshData,
    /// How the cloth behaves, where the piece simulates.
    pub cloth: Option<ClothRegion>,
    /// Which vertices of the base body each of this piece's vertices follows.
    pub binding: ProxyBinding,
}

impl OutfitPiece {
    /// The piece fitted to a morphed body: moved by its proxies and skinned from them.
    pub fn fit(&self, body: &MeshData, before: &[[f32; 3]], after: &[[f32; 3]]) -> MeshData {
        let mut mesh = self.mesh.clone();
        let deltas = proxy::displacement(&self.binding, before, after);
        for (position, delta) in mesh.positions.iter_mut().zip(&deltas) {
            for k in 0..3 {
                position[k] += delta[k];
            }
        }
        proxy::copy_skin(&self.binding, body, &mut mesh);
        crate::surface::smooth_normals(&mut mesh);
        crate::surface::finish(&mut mesh);
        mesh
    }

    /// How many particles the piece would weld to, counted the way [`ackee_render::build_cloth`]
    /// counts them: one per distinct rest position, by the bits of its three floats.
    ///
    /// The creator cannot ask the renderer -- the dependency would run the wrong way -- so it
    /// counts for itself, and `crates/ackee_engine/tests/cloth.rs` holds the two to the same
    /// answer for every outfit the pack ships.
    pub fn particle_count(&self) -> usize {
        let mut seen: BTreeSet<[u32; 3]> = BTreeSet::new();
        for position in &self.mesh.positions {
            seen.insert(position.map(|v| if v == 0.0 { 0.0f32 } else { v }.to_bits()));
        }
        seen.len()
    }
}

/// One outfit: the pieces it is cut from, what it is made of, and what it hides.
#[derive(Debug, Clone, PartialEq)]
pub struct Outfit {
    pub name: String,
    pub label: String,
    /// The pieces, in the order they are written. Never empty; the first is the outfit's own
    /// name and is the one a material variant dresses first.
    pub pieces: Vec<OutfitPiece>,
    pub material: MaterialData,
    /// Vertices of the base body this outfit covers, sorted.
    pub hides: Vec<u32>,
}

impl Outfit {
    /// Whether any of the outfit simulates.
    pub fn has_cloth(&self) -> bool {
        self.pieces.iter().any(|piece| piece.cloth.is_some())
    }

    /// Every region the outfit's pieces simulate under, in the order the pieces are written.
    pub fn cloth_regions(&self) -> Vec<ClothRegion> {
        self.pieces
            .iter()
            .filter_map(|piece| piece.cloth.clone())
            .collect()
    }

    /// One piece by name.
    pub fn piece(&self, name: &str) -> Option<&OutfitPiece> {
        self.pieces.iter().find(|piece| piece.name == name)
    }
}

/// How the outfits are generated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OutfitOptions {
    /// Rings around a generated skirt; the shells take the body's own density.
    pub skirt_sides: usize,
    pub skirt_rings: usize,
}

impl OutfitOptions {
    pub fn detailed() -> Self {
        Self {
            skirt_sides: 48,
            skirt_rings: 16,
        }
    }

    pub fn coarse() -> Self {
        Self {
            skirt_sides: 12,
            skirt_rings: 5,
        }
    }
}

/// The three outfits the pack ships, in the order it writes them.
pub fn library(base: &HumanBase, options: OutfitOptions) -> Vec<Outfit> {
    let options = if options == OutfitOptions::default() {
        OutfitOptions::detailed()
    } else {
        options
    };
    vec![casual(base), dress(base, options), jacket(base)]
}

fn cloth_material(name: &str, colour: [f32; 4], roughness: f32) -> MaterialData {
    MaterialData {
        name: Some(name.into()),
        base_color_factor: colour,
        metallic_factor: 0.0,
        roughness_factor: roughness,
        // A shell is one surface thick: seen from inside a hem it must still be there.
        double_sided: true,
        alpha_mode: AlphaMode::Opaque,
        ..Default::default()
    }
}

/// A t-shirt and trousers: one shell from the shoulders to the ankles, with the sleeves
/// stopping above the elbow.
fn casual(base: &HumanBase) -> Outfit {
    let keep = |p: Vec3| p.y >= 0.115 && p.y <= 1.425 && !(p.y < 1.240 && p.x.abs() > 0.155);
    let thickness = |p: Vec3| if p.y > 1.000 { 0.0085 } else { 0.0105 };
    let mut outfit = from_shell(
        base,
        "casual",
        "T-shirt and trousers",
        cloth_material("Casual", [0.235, 0.290, 0.360, 1.0], 0.82),
        &keep,
        &thickness,
    );
    bind(base, &mut outfit);
    outfit
}

/// The piece of the dress that hangs, which is the piece that simulates.
pub const SKIRT: &str = "skirt";

/// A sleeveless dress: a bodice shell pinned to the skin, and a skirt that leaves the body at
/// the hip and hangs.
///
/// The two are separate pieces because only the skirt moves. Sewn into one mesh the garment is
/// some thousands of particles, nearly all of them the bodice's, and is over what a CPU-stepped
/// garment carries; on its own the skirt is a few hundred and simulates everywhere.
fn dress(base: &HumanBase, options: OutfitOptions) -> Outfit {
    let keep = |p: Vec3| p.y >= 0.955 && p.y <= 1.400 && p.x.abs() < 0.160;
    let thickness = |_: Vec3| 0.0075;
    let mut outfit = from_shell(
        base,
        "dress",
        "Dress",
        cloth_material("Dress", [0.360, 0.150, 0.215, 1.0], 0.70),
        &keep,
        &thickness,
    );
    let mut mesh = skirt(options);
    // Pinned where it meets the bodice and freer the further down it falls.
    mesh.cloth = mesh
        .positions
        .iter()
        .map(|p| smoothstep(0.980, 0.640, p[1]))
        .collect();
    outfit.pieces.push(OutfitPiece {
        name: SKIRT.into(),
        mesh,
        cloth: Some(ClothRegion {
            stiffness: 0.85,
            bending: 0.12,
            damping: 0.03,
            max_distance: 0.22,
            wind: 1.0,
            ..ClothRegion::new(SKIRT)
        }),
        binding: ProxyBinding::default(),
    });
    bind(base, &mut outfit);
    outfit
}

/// A jacket: a thicker shell over the trunk and the whole of both arms, ending at the hip.
fn jacket(base: &HumanBase) -> Outfit {
    let keep = |p: Vec3| p.y >= 0.870 && p.y <= 1.430 && !(p.y < 0.930 && p.x.abs() > 0.190);
    let thickness = |p: Vec3| if p.x.abs() > 0.155 { 0.0130 } else { 0.0165 };
    let mut outfit = from_shell(
        base,
        "jacket",
        "Jacket",
        cloth_material("Jacket", [0.145, 0.135, 0.130, 1.0], 0.66),
        &keep,
        &thickness,
    );
    bind(base, &mut outfit);
    outfit
}

/// The body's own triangles over a region, pushed out along their normals.
fn from_shell(
    base: &HumanBase,
    name: &str,
    label: &str,
    material: MaterialData,
    keep: &dyn Fn(Vec3) -> bool,
    thickness: &dyn Fn(Vec3) -> f32,
) -> Outfit {
    let body = &base.model.primitives[base.body_primitive()].mesh;
    let inside: Vec<bool> = body
        .positions
        .iter()
        .map(|p| keep(Vec3::from(*p)))
        .collect();
    let mut remap = vec![u32::MAX; body.positions.len()];
    let mut mesh = MeshData::default();
    let mut sources: Vec<u32> = Vec::new();
    for triangle in body.indices.chunks(3) {
        if !triangle.iter().all(|&i| inside[i as usize]) {
            continue;
        }
        for &corner in triangle {
            if remap[corner as usize] == u32::MAX {
                remap[corner as usize] = mesh.positions.len() as u32;
                let p = Vec3::from(body.positions[corner as usize]);
                let normal = Vec3::from(body.normals[corner as usize]);
                mesh.positions.push((p + normal * thickness(p)).to_array());
                mesh.normals.push(normal.to_array());
                mesh.uvs.push(body.uvs[corner as usize]);
                sources.push(corner);
            }
            mesh.indices.push(remap[corner as usize]);
        }
    }
    Outfit {
        name: name.into(),
        label: label.into(),
        hides: Vec::new(),
        pieces: vec![OutfitPiece {
            name: name.into(),
            mesh,
            cloth: None,
            binding: ProxyBinding::default(),
        }],
        material,
    }
}

/// How far a garment may stand off the skin and still count as covering it.
const COVERED: f32 = 0.030;

/// How far *inside* the skin a garment may sit and still count, which is what a tight fit and a
/// millimetre of numerical slack come to between them.
const COVERED_INSIDE: f32 = 0.004;

/// The cloth as a surface a ray can be fired at, in cells of [`COVERED`].
///
/// A triangle goes into every cell its bounding box touches, so a ray no longer than a cell
/// meets only the handful of triangles in the cells its own box spans. Without this the test
/// below is fourteen thousand rays against four thousand triangles.
struct ClothSurface {
    triangles: Vec<[Vec3; 3]>,
    cells: BTreeMap<[i32; 3], Vec<u32>>,
}

impl ClothSurface {
    fn build(pieces: &[&MeshData]) -> Self {
        let mut triangles = Vec::new();
        for mesh in pieces {
            for triangle in mesh.indices.chunks(3) {
                if triangle.len() < 3 {
                    continue;
                }
                triangles.push([
                    Vec3::from(mesh.positions[triangle[0] as usize]),
                    Vec3::from(mesh.positions[triangle[1] as usize]),
                    Vec3::from(mesh.positions[triangle[2] as usize]),
                ]);
            }
        }
        let mut cells: BTreeMap<[i32; 3], Vec<u32>> = BTreeMap::new();
        for (index, corners) in triangles.iter().enumerate() {
            let low = corners[0].min(corners[1]).min(corners[2]);
            let high = corners[0].max(corners[1]).max(corners[2]);
            for cell in span(low, high) {
                cells.entry(cell).or_default().push(index as u32);
            }
        }
        Self { triangles, cells }
    }

    /// Whether the segment from `from` along `direction` for `length` meets any triangle.
    ///
    /// Möller and Trumbore's test, taking both facings: which way a garment's triangles wind is
    /// the author's business and not this question's.
    fn hit(&self, from: Vec3, direction: Vec3, length: f32) -> bool {
        let end = from + direction * length;
        let low = from.min(end) - Vec3::splat(COVERED_INSIDE);
        let high = from.max(end) + Vec3::splat(COVERED_INSIDE);
        let mut seen: Option<&Vec<u32>> = None;
        for cell in span(low, high) {
            let Some(bucket) = self.cells.get(&cell) else {
                continue;
            };
            // Cheap guard against testing the same bucket twice for a ray inside one cell.
            if seen.is_some_and(|last| std::ptr::eq(last, bucket)) {
                continue;
            }
            seen = Some(bucket);
            for &index in bucket {
                let [a, b, c] = self.triangles[index as usize];
                let edge1 = b - a;
                let edge2 = c - a;
                let h = direction.cross(edge2);
                let determinant = edge1.dot(h);
                if determinant.abs() < 1e-9 {
                    continue;
                }
                let inverse = 1.0 / determinant;
                let s = from - a;
                let u = inverse * s.dot(h);
                if !(-1e-5..=1.000_01).contains(&u) {
                    continue;
                }
                let q = s.cross(edge1);
                let v = inverse * direction.dot(q);
                if v < -1e-5 || u + v > 1.000_01 {
                    continue;
                }
                let t = inverse * edge2.dot(q);
                if (-COVERED_INSIDE..=length).contains(&t) {
                    return true;
                }
            }
        }
        false
    }
}

/// Every cell of the [`COVERED`] grid a box touches.
fn span(low: Vec3, high: Vec3) -> impl Iterator<Item = [i32; 3]> {
    let cell = |v: f32| (v / COVERED).floor() as i32;
    let (x0, y0, z0) = (cell(low.x), cell(low.y), cell(low.z));
    let (x1, y1, z1) = (cell(high.x), cell(high.y), cell(high.z));
    (z0..=z1).flat_map(move |z| (y0..=y1).flat_map(move |y| (x0..=x1).map(move |x| [x, y, z])))
}

/// The body vertices an opaque outfit covers, with two rings taken off the edge of what it
/// covers.
///
/// Measured rather than remembered, and measured **outwards**: a vertex is covered when a ray
/// fired along its own normal meets the cloth within [`COVERED`]. That is the question a
/// garment actually answers — is there cloth between this patch of skin and whoever is looking
/// at it — and it is the question the first version of this got wrong. Asking instead whether
/// *any* cloth vertex was within three centimetres hid the throat above an open collar, whose
/// nearest cloth is the collar's own rim a centimetre below it, and the bake then deleted the
/// chest the opening exists to show. A ray from the throat goes forward into the room and meets
/// nothing, so the throat stays; a ray from the chest under the bodice meets the bodice, so the
/// chest goes.
///
/// Eroding twice on top of that keeps the body alive right up to a hem, so dropping these
/// triangles never opens a hole where the cloth ends.
fn covered(body: &MeshData, cloth: &ClothSurface) -> Vec<u32> {
    let mut hidden: Vec<bool> = body
        .positions
        .iter()
        .enumerate()
        .map(|(vertex, p)| {
            let point = Vec3::from(*p);
            let normal = body
                .normals
                .get(vertex)
                .map(|n| Vec3::from(*n))
                .filter(|n| n.length_squared() > 1e-8)
                .map(Vec3::normalize);
            match normal {
                Some(normal) => cloth.hit(point, normal, COVERED),
                // A body with no normals is not a body this can measure; fall back to asking
                // whether the cloth is anywhere near, which is what it used to ask of everything.
                None => cloth.triangles.iter().any(|t| {
                    t.iter()
                        .any(|q| point.distance_squared(*q) <= COVERED * COVERED)
                }),
            }
        })
        .collect();
    let mut neighbours: Vec<Vec<u32>> = vec![Vec::new(); body.positions.len()];
    for triangle in body.indices.chunks(3) {
        for &corner in triangle {
            for &other in triangle {
                if other != corner {
                    neighbours[corner as usize].push(other);
                }
            }
        }
    }
    for _ in 0..2 {
        let previous = hidden.clone();
        for vertex in 0..hidden.len() {
            if previous[vertex] && !neighbours[vertex].iter().all(|&n| previous[n as usize]) {
                hidden[vertex] = false;
            }
        }
    }
    hidden
        .iter()
        .enumerate()
        .filter(|&(_, &hidden)| hidden)
        .map(|(vertex, _)| vertex as u32)
        .collect()
}

/// A skirt: rings from the waist to above the knee, flaring as they fall.
fn skirt(options: OutfitOptions) -> MeshData {
    let sides = options.skirt_sides.max(8);
    let steps = options.skirt_rings.max(3);
    let rings: Vec<Vec<Vec3>> = (0..=steps)
        .map(|i| {
            let t = i as f32 / steps as f32;
            let y = 1.000 - t * 0.360;
            let flare = t * t;
            let rx = 0.148 + 0.105 * flare;
            let rz = 0.112 + 0.098 * flare;
            ring(Vec3::new(0.0, y, 0.004), Vec3::X, Vec3::Z, sides, |angle| {
                superellipse(angle, rx, rz, 2.4)
            })
        })
        .collect();
    let mut build = Build::default();
    build.add_grid(&rings, Chart::new(0.0, 0.0, 1.0, 1.0), 0);
    build.into_mesh()
}

/// Ties every piece of an outfit to the base body it was authored around, and works out what
/// the whole of it covers.
fn bind(base: &HumanBase, outfit: &mut Outfit) {
    let body = &base.model.primitives[base.body_primitive()].mesh;
    for piece in &mut outfit.pieces {
        let points: Vec<Vec3> = piece
            .mesh
            .positions
            .iter()
            .map(|p| Vec3::from(*p))
            .collect();
        piece.binding = proxy::bind(&points, &body.positions);
        crate::surface::finish(&mut piece.mesh);
    }
    // What is hidden is what the garment hides between all of its pieces: a bodice and a skirt
    // cover the trunk together, and neither covers it alone.
    let pieces: Vec<&MeshData> = outfit.pieces.iter().map(|piece| &piece.mesh).collect();
    outfit.hides = covered(body, &ClothSurface::build(&pieces));
}

/// Ties an outfit read back from a file to a base. It is the same nearest-surface search that
/// authored it, which is why an outfit needs no file of its own beyond its mesh: the binding
/// is a function of the two meshes and is rebuilt rather than stored.
pub fn rebind(base: &HumanBase, outfit: &mut Outfit) {
    bind(base, outfit);
}

/// The cloth paint of each of an outfit's vertices.
pub fn cloth_weights(mesh: &MeshData) -> Vec<f32> {
    mesh.cloth.clone()
}

/// The outfits of a library by name, for a recipe to be checked against.
pub fn names(outfits: &[Outfit]) -> Vec<String> {
    outfits.iter().map(|outfit| outfit.name.clone()).collect()
}

/// Which body vertices every worn outfit hides between them.
pub fn hidden(outfits: &[&Outfit]) -> BTreeSet<u32> {
    outfits
        .iter()
        .flat_map(|outfit| outfit.hides.iter().copied())
        .collect()
}

/// A body with the triangles whose three corners are all hidden taken out, so that no skin
/// pokes through an opaque outfit. Vertices are left where they are: the morph targets and the
/// levels of detail are indexed by them.
pub fn strip_hidden(mesh: &mut MeshData, hidden: &BTreeSet<u32>) -> usize {
    let before = mesh.indices.len() / 3;
    let kept: Vec<u32> = mesh
        .indices
        .chunks(3)
        .filter(|triangle| !triangle.iter().all(|corner| hidden.contains(corner)))
        .flatten()
        .copied()
        .collect();
    mesh.indices = kept;
    before - mesh.indices.len() / 3
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::base::BaseOptions;
    use crate::figure::Detail;
    use crate::morph;
    use std::collections::BTreeMap;

    fn base() -> HumanBase {
        HumanBase::generate(&BaseOptions {
            name: "test".into(),
            detail: Detail::coarse(),
        })
    }

    #[test]
    fn three_outfits_are_built_around_the_base_and_one_of_them_simulates() {
        let base = base();
        let outfits = library(&base, OutfitOptions::coarse());
        assert_eq!(names(&outfits), ["casual", "dress", "jacket"]);
        for outfit in &outfits {
            assert!(!outfit.pieces.is_empty(), "{} has no pieces", outfit.name);
            assert_eq!(outfit.pieces[0].name, outfit.name);
            for piece in &outfit.pieces {
                assert!(!piece.mesh.positions.is_empty(), "{} is empty", piece.name);
                assert_eq!(piece.binding.len(), piece.mesh.positions.len());
                // Only what simulates is painted: a mesh with no `_CLOTH` attribute does not
                // simulate, whatever the side-car says, so an unpainted shirt costs no bytes.
                assert_eq!(
                    piece.mesh.cloth.len(),
                    match piece.cloth.is_some() {
                        true => piece.mesh.positions.len(),
                        false => 0,
                    }
                );
            }
            assert!(!outfit.hides.is_empty(), "{} hides nothing", outfit.name);
            assert!(outfit.hides.windows(2).all(|pair| pair[0] < pair[1]));
        }
        let cloth: Vec<&str> = outfits
            .iter()
            .filter(|o| o.has_cloth())
            .map(|o| o.name.as_str())
            .collect();
        assert_eq!(cloth, ["dress"]);
        let dress = &outfits[1];
        // The bodice is a piece that only follows the skin; the skirt is the one that hangs.
        let names: Vec<&str> = dress.pieces.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["dress", SKIRT]);
        assert!(
            dress.pieces[0].mesh.cloth.is_empty(),
            "the bodice is skinned"
        );
        let skirt = dress.piece(SKIRT).expect("the dress hangs");
        let weights = cloth_weights(&skirt.mesh);
        assert!(weights.iter().any(|&w| w > 0.9), "the hem is free");
        assert!(weights.contains(&0.0), "the waist is pinned");
        assert_eq!(dress.cloth_regions().len(), 1);
        assert_eq!(dress.cloth_regions()[0].mesh, SKIRT);
    }

    #[test]
    fn an_outfit_fitted_to_a_heavier_body_still_covers_it() {
        let base = base();
        let outfits = library(&base, OutfitOptions::coarse());
        let casual = &outfits[0];
        let shell = &casual.pieces[0];
        let body_index = base.body_primitive();
        let values = BTreeMap::from([("weight".to_owned(), 1.0f32)]);
        let morphed = morph::apply(&base, &values);
        let (before, after) = morphed.body(body_index);
        let fitted = shell.fit(&morphed.model.primitives[body_index].mesh, before, after);
        assert_eq!(fitted.positions.len(), shell.mesh.positions.len());
        assert!(fitted.is_skinned());
        for vertex in 0..fitted.positions.len() {
            let sum: f32 = fitted.weights[vertex].iter().sum::<f32>()
                + fitted.weights1.get(vertex).map_or(0.0, |w| w.iter().sum());
            assert!((sum - 1.0).abs() < 1e-4, "vertex {vertex} weighs {sum}");
        }
        // Every body vertex the outfit hides is inside the cloth: the nearest cloth vertex is
        // further from the body's axis than the body vertex is, give or take the tolerance a
        // shell of a centimetre allows.
        let body = &morphed.model.primitives[body_index].mesh;
        let mut furthest = 0.0f32;
        let mut total = 0.0f32;
        for &vertex in &casual.hides {
            let skin = Vec3::from(after[vertex as usize]);
            let nearest = fitted
                .positions
                .iter()
                .map(|p| Vec3::from(*p).distance(skin))
                .fold(f32::MAX, f32::min);
            furthest = furthest.max(nearest);
            total += nearest;
        }
        let mean = total / casual.hides.len() as f32;
        assert!(
            mean < 0.020,
            "the cloth sits {mean} m off the skin on average"
        );
        assert!(
            furthest < 0.045,
            "a covered vertex is {furthest} m from the nearest cloth"
        );
        assert_eq!(body.positions.len(), after.len());
    }

    #[test]
    fn fitting_repeats_and_binding_is_rebuilt_the_same_way() {
        let base = base();
        let mut outfits = library(&base, OutfitOptions::coarse());
        let first = outfits[2].pieces[0].binding.clone();
        rebind(&base, &mut outfits[2]);
        assert_eq!(outfits[2].pieces[0].binding, first);
        let cloth = ClothSidecar {
            regions: vec![ClothRegion::new("Dress")],
        };
        let text = cloth.to_ron();
        assert!(text.contains("stiffness"), "{text}");
        assert_eq!(ron::from_str::<ClothSidecar>(&text).unwrap(), cloth);
    }
}
