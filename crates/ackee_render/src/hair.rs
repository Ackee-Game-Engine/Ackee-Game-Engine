//! Hair: grooms, the strands grown from them, and the cards they become in the distance.
//!
//! A groom is a few hundred *guide* strands and the numbers a few thousand *child* strands are
//! grown from. The file (`.ackhair`, version 1, as
//! `docs/book/src/reference/character-sidecars.md` specifies it) holds only the guides, because
//! the children are the same hair rather than more of it: a child is an offset from its guide
//! that closes towards it down the strand and wanders a little on the way. Growing them at
//! upload rather than storing them keeps a bob at seventy kilobytes instead of a megabyte, and
//! it keeps the simulation small -- the guides move and the children ride on them.
//!
//! This module is the renderer's own reader of that format. It could have called
//! `ackee_character`'s, and deliberately does not: `ackee_character` is a tools crate that sits
//! *above* the renderer (it cooks, bakes and generates grooms), and a renderer that depended on
//! it would invert the stack. The format is sixty-four bytes of header and two arrays, its page
//! is the specification both readers are written against, and a test here decodes every file in
//! `content/humans/hair/` so the two cannot drift apart unnoticed.
//!
//! Nothing here touches the GPU; `hair_pass` takes what this produces and draws it.

use ackee_core::Handle;
use ackee_core::math::{Mat4, Vec3};
use ackee_ecs::{Component, Entity};
use bytemuck::{Pod, Zeroable};

/// Points every strand is resampled to on its way to the GPU.
///
/// The file gives a strand as many points as the groomer felt like -- seven for the generated
/// bob, three for the brows -- and a GPU wants one stride. Eight is where the two arguments
/// meet: a strand of eight points bends convincingly over a shoulder, and the expansion,
/// the simulation and the ribbon all index by `strand * 8 + k` with no indirection at all.
pub const HAIR_POINTS: usize = 8;

/// Segments one strand draws, which is one fewer than its points.
pub const HAIR_SEGMENTS: usize = HAIR_POINTS - 1;

/// The most children one guide may be asked for.
///
/// A file is content and content is sometimes wrong; a groom asking for four billion children
/// per guide is a groom that would take the process down. It is clamped and said once.
pub const MAX_CHILDREN: u32 = 64;

/// The eight bytes a groom's file starts with.
const MAGIC: [u8; 8] = *b"ACKHAIR\0";
/// The only version this reads.
const VERSION: u32 = 1;
/// The header's length, and the offset of `first_point`.
const HEADER: usize = 64;

/// A groom as its file holds it: guide strands in the character's space, and the parameters the
/// children are grown from.
///
/// The character's space, not the joint's: `docs/book/src/reference/character-sidecars.md` has
/// every side-car's positions in the armature's own space, the space the skin is in. What puts
/// a groom on a head is therefore the head joint's *skinning* matrix rather than its global
/// transform -- see [`HairRoot`].
///
/// The `.ackhair` file carries no name (its file name does), so [`GroomData::decode`] leaves it
/// empty and [`GroomData::named`] fills it in. The name is only ever used in a warning.
#[derive(Debug, Clone, PartialEq)]
pub struct GroomData {
    pub name: String,
    /// Where each guide strand's points begin, strictly increasing from zero.
    pub first_point: Vec<u32>,
    /// Every guide's points end to end, root first, in the character's space, in metres.
    pub positions: Vec<[f32; 3]>,
    /// The strand's width where it leaves the scalp and at its tip, in metres.
    pub root_width: f32,
    pub tip_width: f32,
    /// How far a child closes on its guide between root and tip, 0 to 1.
    pub clump: f32,
    /// How far a child wanders off the line between the two, 0 to 1.
    pub frizz: f32,
    /// Children grown around each guide at upload.
    pub children: u32,
    pub root_colour: [f32; 3],
    pub tip_colour: [f32; 3],
    /// A card mesh an artist made, which replaces the one [`build_groom`] would generate.
    pub cards: Option<HairCardMesh>,
}

impl Default for GroomData {
    /// The specification's defaults, and no strands.
    fn default() -> Self {
        Self {
            name: String::new(),
            first_point: Vec::new(),
            positions: Vec::new(),
            root_width: 0.000_08,
            tip_width: 0.000_02,
            clump: 0.4,
            frizz: 0.1,
            children: 16,
            root_colour: [0.09, 0.05, 0.03],
            tip_colour: [0.20, 0.12, 0.07],
            cards: None,
        }
    }
}

impl GroomData {
    /// Reads a groom, checking the magic, the version and the length before it trusts a count.
    ///
    /// The error is a sentence rather than a code: a groom that will not load is something
    /// somebody has to fix in a file, and the renderer degrades around it rather than failing.
    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() < HEADER || bytes[..8] != MAGIC {
            return Err("not an `.ackhair` file: the magic is wrong".into());
        }
        let u32_at = |offset: usize| {
            u32::from_le_bytes(
                bytes[offset..offset + 4]
                    .try_into()
                    .expect("four bytes inside a checked range"),
            )
        };
        let f32_at = |offset: usize| f32::from_bits(u32_at(offset));
        let version = u32_at(8);
        if version != VERSION {
            return Err(format!(
                "`.ackhair` version {version}; this reads version 1"
            ));
        }
        let strands = u32_at(12) as usize;
        let points = u32_at(16) as usize;
        // Checked before anything is reserved: the counts are a file's word for how long it is,
        // and a file that lies about them would otherwise reserve whatever it claimed.
        let expected = HEADER
            .checked_add(4 * strands)
            .and_then(|at| at.checked_add(12 * points))
            .ok_or_else(|| {
                format!(
                    "an `.ackhair` of {strands} strands and {points} points \
                 is longer than any file can be"
                )
            })?;
        if bytes.len() != expected {
            return Err(format!(
                "an `.ackhair` of these counts is {expected} bytes long, and this one is {}",
                bytes.len()
            ));
        }
        let mut groom = Self {
            root_width: f32_at(20),
            tip_width: f32_at(24),
            clump: f32_at(28),
            frizz: f32_at(32),
            children: u32_at(36),
            root_colour: [f32_at(40), f32_at(44), f32_at(48)],
            tip_colour: [f32_at(52), f32_at(56), f32_at(60)],
            first_point: Vec::with_capacity(strands),
            positions: Vec::with_capacity(points),
            ..Default::default()
        };
        for strand in 0..strands {
            groom.first_point.push(u32_at(HEADER + strand * 4));
        }
        let base = HEADER + 4 * strands;
        for point in 0..points {
            let at = base + point * 12;
            groom
                .positions
                .push([f32_at(at), f32_at(at + 4), f32_at(at + 8)]);
        }
        groom.check_strands()?;
        Ok(groom)
    }

    /// [`GroomData::decode`], with the name the file was found under.
    pub fn named(bytes: &[u8], name: impl Into<String>) -> Result<Self, String> {
        let mut groom = Self::decode(bytes)?;
        groom.name = name.into();
        Ok(groom)
    }

    /// Whether the strand table is one: starting at zero, running one after another, and never
    /// leaving a strand with a single point, which has no direction and so no ribbon.
    fn check_strands(&self) -> Result<(), String> {
        let bad = || {
            Err(concat!(
                "a groom's strands must start at point zero, begin one after another and have ",
                "at least two points each",
            )
            .to_owned())
        };
        if self.first_point.is_empty() {
            return match self.positions.is_empty() {
                true => Ok(()),
                false => bad(),
            };
        }
        if self.first_point[0] != 0 {
            return bad();
        }
        for strand in 0..self.first_point.len() {
            let first = self.first_point[strand] as usize;
            let end = self
                .first_point
                .get(strand + 1)
                .map_or(self.positions.len(), |&next| next as usize);
            if end <= first + 1 || end > self.positions.len() {
                return bad();
            }
        }
        Ok(())
    }

    pub fn strand_count(&self) -> usize {
        self.first_point.len()
    }

    /// One guide's points.
    pub fn strand(&self, index: usize) -> &[[f32; 3]] {
        let first = self.first_point[index] as usize;
        let end = self
            .first_point
            .get(index + 1)
            .map_or(self.positions.len(), |&next| next as usize);
        &self.positions[first..end]
    }
}

/// A groom on the GPU. Handed out by
/// [`Renderer::upload_groom`](crate::Renderer::upload_groom) and named by a
/// [`HairRenderer`].
#[derive(Debug)]
pub struct GpuGroom {
    pub(crate) name: String,
    /// The guides, resampled to [`HAIR_POINTS`] and in the root's space.
    pub(crate) rest: wgpu::Buffer,
    /// Every strand's offset from its guide, point by point. Zero for the guides themselves.
    pub(crate) offsets: wgpu::Buffer,
    /// Which guide each strand rides on, and what varies between strands.
    pub(crate) strands: wgpu::Buffer,
    /// The generated (or authored) card mesh, its ribbon centre lines in the root's space.
    pub(crate) cards: wgpu::Buffer,
    pub(crate) card_indices: wgpu::Buffer,
    pub(crate) card_index_count: u32,
    pub(crate) guide_count: u32,
    /// Guides plus children: what a Full-tier frame draws one ribbon each of.
    pub(crate) strand_count: u32,
    /// Half the mean spacing between neighbouring guide roots: how wide a clump is, and the
    /// scale everything about a child is measured in.
    pub(crate) spacing: f32,
    /// How wide one generated card has to be to stand for the guides it replaced: the clump
    /// spacing times the number of guides between one card and the next.
    pub(crate) card_spacing: f32,
    /// How much of a clump is hair rather than air: the fibres in it, times their mean width,
    /// over the clump width. What the deep opacity maps record where a guide stands for the
    /// children around it.
    pub(crate) clump_coverage: f32,
    /// The widest a strand of this groom reaches from its root, for the bounds it is culled by.
    pub(crate) radius: f32,
    pub(crate) centre: Vec3,
    pub(crate) root_width: f32,
    pub(crate) tip_width: f32,
    pub(crate) root_colour: [f32; 3],
    pub(crate) tip_colour: [f32; 3],
    /// The rest guides kept on the CPU, so a card mesh can follow guides an engine hands in and
    /// so a test can ask what was uploaded.
    pub(crate) rest_points: Vec<Vec3>,
    /// The child offsets as they were uploaded, which is what a test compares two uploads by.
    pub(crate) child_offsets: Vec<Vec3>,
    /// The card ribbons' centre lines, in the same order as `cards`, for the same reason.
    pub(crate) card_points: Vec<HairCardVertex>,
    /// Which guide each card was built over, so a card follows the guide the engine moved.
    pub(crate) card_guides: Vec<u32>,
}

impl GpuGroom {
    /// What the groom was uploaded as, which is what a warning about it names.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Guide strands, and guides and children together.
    pub fn counts(&self) -> (u32, u32) {
        (self.guide_count, self.strand_count)
    }

    /// Half the mean spacing between neighbouring guide roots: how wide one clump is, and the
    /// scale a card is drawn at.
    pub fn clump_spacing(&self) -> f32 {
        self.spacing
    }
}

/// One point of a card ribbon's centre line, in the groom root's space.
///
/// A card is expanded in the vertex shader exactly as a strand is -- around the centre line,
/// across the view -- so the two agree on the silhouette rather than only on the colour. What
/// makes it a card is that it is wide enough to cover a whole clump and that its coverage comes
/// from a strand-alpha texture rather than from one strand's width.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Pod, Zeroable)]
pub struct HairCardVertex {
    pub position: [f32; 3],
    /// How far along the card this point is, 0 at the root and 1 at the tip.
    pub along: f32,
    pub tangent: [f32; 3],
    /// Which edge of the ribbon this vertex is, -1 or 1.
    pub side: f32,
}

/// A card mesh: ribbons over a subset of the guides, or an artist's own.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct HairCardMesh {
    pub vertices: Vec<HairCardVertex>,
    pub indices: Vec<u32>,
}

/// One strand as the expansion reads it: which guide it rides on, and what varies about it.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, Pod, Zeroable)]
pub struct StrandRecord {
    /// The guide this strand rides on.
    pub guide: u32,
    /// A deterministic per-strand number, for the colour and width variation a groom of
    /// identical strands has none of.
    pub seed: u32,
    /// What this strand's width is multiplied by.
    pub width: f32,
    pub _pad: f32,
}

/// What [`build_groom`] came to, before any of it is on a GPU.
///
/// Kept as its own type so the whole of child generation can be checked without a device: the
/// test that two uploads give the same buffers calls this twice and compares.
#[derive(Debug, Clone, PartialEq)]
pub struct BuiltGroom {
    /// Guides resampled to [`HAIR_POINTS`], `guide * HAIR_POINTS + k`.
    pub guides: Vec<Vec3>,
    /// Every strand's offset from its guide, `strand * HAIR_POINTS + k`.
    pub offsets: Vec<Vec3>,
    pub strands: Vec<StrandRecord>,
    pub guide_count: u32,
    pub spacing: f32,
    pub radius: f32,
    pub centre: Vec3,
    pub cards: HairCardMesh,
    pub card_guides: Vec<u32>,
    /// Guides between one card and the next, which is how many clumps a card stands for.
    pub card_stride: u32,
    /// How much of one clump is hair, 0 to 1.
    pub clump_coverage: f32,
}

impl PartialEq for StrandRecord {
    fn eq(&self, other: &Self) -> bool {
        (self.guide, self.seed, self.width.to_bits())
            == (other.guide, other.seed, other.width.to_bits())
    }
}

/// An integer hash, so child generation is a function of the indices rather than of a random
/// number generator's history.
///
/// Thomas Wang's 32-bit mix, which is a handful of instructions and has no state at all. That
/// is the point: the same groom uploaded twice, on two machines, in two runs of a replay, grows
/// exactly the same children, and a test can say so by comparing buffers.
pub(crate) fn hash_u32(mut x: u32) -> u32 {
    x = (x ^ 61) ^ (x >> 16);
    x = x.wrapping_mul(9);
    x ^= x >> 4;
    x = x.wrapping_mul(0x27d4_eb2d);
    x ^= x >> 15;
    x
}

/// The hash as a number in `[0, 1)`.
fn hash_unit(x: u32) -> f32 {
    (hash_u32(x) >> 8) as f32 / 16_777_216.0
}

/// Resamples a strand to [`HAIR_POINTS`] points evenly spaced along its own length.
///
/// By arc length rather than by index: a groomer's points crowd where a strand curves, and a
/// simulation whose segments are all different lengths is a simulation whose stiffness varies
/// along the strand for no reason anybody chose.
fn resample(points: &[[f32; 3]]) -> [Vec3; HAIR_POINTS] {
    let mut out = [Vec3::ZERO; HAIR_POINTS];
    if points.is_empty() {
        return out;
    }
    let points: Vec<Vec3> = points.iter().map(|p| Vec3::from(*p)).collect();
    // Cumulative length at each source point.
    let mut lengths = Vec::with_capacity(points.len());
    let mut total = 0.0f32;
    lengths.push(0.0f32);
    for pair in points.windows(2) {
        total += pair[0].distance(pair[1]);
        lengths.push(total);
    }
    if total.is_nan() || total <= 0.0 {
        return [points[0]; HAIR_POINTS];
    }
    let mut at = 0usize;
    for (k, slot) in out.iter_mut().enumerate() {
        let want = total * k as f32 / HAIR_SEGMENTS as f32;
        while at + 2 < points.len() && lengths[at + 1] < want {
            at += 1;
        }
        let span = lengths[at + 1] - lengths[at];
        let t = match span > 0.0 {
            true => ((want - lengths[at]) / span).clamp(0.0, 1.0),
            false => 0.0,
        };
        *slot = points[at].lerp(points[at + 1], t);
    }
    out
}

/// Half the mean distance from a guide root to its nearest neighbour: how wide a clump of
/// children around one guide should be.
///
/// It is measured rather than given because a groom does not say: a scalp of eight hundred
/// guides and a pair of eyebrows of a hundred and thirty have children of wildly different
/// sizes, and the only thing that knows which is which is how far apart the roots are. The
/// search is quadratic and is capped at a sample, because a groom of ten thousand guides would
/// otherwise spend a second on a number that is the same to three figures either way.
fn guide_spacing(roots: &[Vec3]) -> f32 {
    if roots.len() < 2 {
        return 0.01;
    }
    const SAMPLE: usize = 512;
    let stride = roots.len().div_ceil(SAMPLE).max(1);
    let mut total = 0.0f64;
    let mut count = 0u32;
    let mut index = 0;
    while index < roots.len() {
        let mut nearest = f32::INFINITY;
        for (other, position) in roots.iter().enumerate() {
            if other != index {
                nearest = nearest.min(roots[index].distance_squared(*position));
            }
        }
        if nearest.is_finite() {
            total += f64::from(nearest.sqrt());
            count += 1;
        }
        index += stride;
    }
    if count == 0 {
        return 0.01;
    }
    ((total / f64::from(count)) as f32 * 0.5).max(1e-5)
}

/// Grows a groom: guides resampled, children generated around them, cards built over a subset.
///
/// A child is a disc of offsets around its guide that tapers towards it by `clump` and wanders
/// by `frizz`, everything drawn from [`hash_u32`] of the indices. Guides come first in the
/// strand list, so a pass that wants only the guides -- the deep opacity maps do -- draws a
/// prefix of it rather than a filtered copy.
pub fn build_groom(groom: &GroomData) -> BuiltGroom {
    let guide_count = groom.strand_count();
    let mut guides: Vec<Vec3> = Vec::with_capacity(guide_count * HAIR_POINTS);
    for strand in 0..guide_count {
        guides.extend_from_slice(&resample(groom.strand(strand)));
    }
    let roots: Vec<Vec3> = (0..guide_count)
        .map(|guide| guides[guide * HAIR_POINTS])
        .collect();
    let spacing = guide_spacing(&roots);
    let children = groom.children.min(MAX_CHILDREN);
    let clump = groom.clump.clamp(0.0, 1.0);
    let frizz = groom.frizz.clamp(0.0, 1.0);

    let strand_count = guide_count * (1 + children as usize);
    let mut strands: Vec<StrandRecord> = Vec::with_capacity(strand_count);
    let mut offsets: Vec<Vec3> = vec![Vec3::ZERO; strand_count * HAIR_POINTS];
    // The guides themselves: no offset, no width variation, so a groom with no children draws
    // exactly its file.
    for guide in 0..guide_count {
        strands.push(StrandRecord {
            guide: guide as u32,
            seed: hash_u32(guide as u32),
            width: 1.0,
            _pad: 0.0,
        });
    }
    for guide in 0..guide_count {
        // The plane a child is displaced in: across the guide's own root direction, so a
        // clump around a strand lying along the scalp is a disc around *it* rather than a
        // disc in world Y.
        let first = guide * HAIR_POINTS;
        let along = (guides[first + 1] - guides[first])
            .try_normalize()
            .unwrap_or(Vec3::Y);
        let (u, v) = basis(along);
        for child in 0..children {
            let seed = hash_u32((guide as u32).wrapping_mul(0x9e37_79b9) ^ (child + 1));
            let angle = hash_unit(seed) * std::f32::consts::TAU;
            // The square root spreads children evenly over the disc rather than crowding them
            // at its centre, which is what a uniform radius would do.
            let radius = spacing * hash_unit(seed ^ 0x51ed_2701).sqrt();
            let direction = u * angle.cos() + v * angle.sin();
            let strand = strands.len();
            strands.push(StrandRecord {
                guide: guide as u32,
                seed,
                // A tenth either way, so a clump is not a hundred copies of one strand.
                width: 0.9 + 0.2 * hash_unit(seed ^ 0x2545_f491),
                _pad: 0.0,
            });
            for k in 0..HAIR_POINTS {
                let t = k as f32 / HAIR_SEGMENTS as f32;
                let taper = 1.0 - clump * t;
                let wander = Vec3::new(
                    hash_unit(seed ^ (k as u32 * 3 + 1)) - 0.5,
                    hash_unit(seed ^ (k as u32 * 3 + 2)) - 0.5,
                    hash_unit(seed ^ (k as u32 * 3 + 3)) - 0.5,
                );
                offsets[strand * HAIR_POINTS + k] =
                    direction * radius * taper + wander * (frizz * spacing * 2.0 * t);
            }
        }
    }

    let (centre, radius) = bounds(&guides, spacing * (1.0 + frizz * 2.0));
    let (cards, card_guides, card_stride) = match &groom.cards {
        // An authored mesh says how wide its cards are by being that wide.
        Some(cards) => (cards.clone(), Vec::new(), 1),
        None => build_cards(&guides, guide_count),
    };
    BuiltGroom {
        guides,
        offsets,
        strands,
        guide_count: guide_count as u32,
        spacing,
        radius,
        centre,
        cards,
        card_guides,
        card_stride,
        // The fibres of one clump, laid side by side, against how wide the clump is. A groom
        // whose file gives silly widths is clamped rather than trusted: a clump is never more
        // than solid and never less than a wisp.
        clump_coverage: (f32::from(u16::try_from(children + 1).unwrap_or(u16::MAX))
            * (groom.root_width + groom.tip_width).max(0.0)
            * 0.5
            / (spacing * 2.0))
            .clamp(0.05, 1.0),
    }
}

/// A sphere containing every point, grown by how far a child may stray from its guide.
fn bounds(points: &[Vec3], margin: f32) -> (Vec3, f32) {
    if points.is_empty() {
        return (Vec3::ZERO, 0.0);
    }
    let (mut min, mut max) = (points[0], points[0]);
    for point in points {
        min = min.min(*point);
        max = max.max(*point);
    }
    let centre = (min + max) * 0.5;
    (centre, (max - centre).length() + margin)
}

/// Two unit vectors across `along`, chosen without a branch that flips as `along` turns.
///
/// Duff's method (Duff et al., "Building an Orthonormal Basis, Revisited", JCGT 2017): the
/// sign trick keeps it continuous, which matters because a discontinuity here would be a clump
/// that jumps to the other side of its guide as the head turns.
fn basis(along: Vec3) -> (Vec3, Vec3) {
    let sign = 1.0f32.copysign(along.z);
    let a = -1.0 / (sign + along.z);
    let b = along.x * along.y * a;
    (
        Vec3::new(
            1.0 + sign * along.x * along.x * a,
            sign * b,
            -sign * along.x,
        ),
        Vec3::new(b, sign + along.y * along.y * a, -along.y),
    )
}

/// Cards a groom is given when nobody authored any: a ribbon over every few guides, wide enough
/// to cover the clump of children that guide carries.
///
/// This is what makes hair work on the Downlevel tier and in the distance without an artist
/// having done anything: the far level of detail is the same curves, drawn a few dozen times
/// instead of a few thousand, with the coverage that would have come from separate strands
/// coming from a texture instead.
fn build_cards(guides: &[Vec3], guide_count: usize) -> (HairCardMesh, Vec<u32>, u32) {
    /// Cards a generated set aims for.
    ///
    /// Enough that a head reads as hair rather than as a handful of ribbons -- and enough that
    /// what the cards show and what the strands show are the same head, which is the whole
    /// point of a far level of detail. A groom of under this many guides gets a card each.
    /// Even so it is a few thousand triangles against a few hundred thousand, which is what
    /// the Downlevel tier and the distance both want.
    const TARGET: usize = 320;
    let mut mesh = HairCardMesh::default();
    let mut used = Vec::new();
    if guide_count == 0 {
        return (mesh, used, 1);
    }
    let stride = guide_count.div_ceil(TARGET).max(1);
    let mut guide = 0;
    while guide < guide_count {
        let base = mesh.vertices.len() as u32;
        let points = &guides[guide * HAIR_POINTS..(guide + 1) * HAIR_POINTS];
        for (k, point) in points.iter().enumerate() {
            let tangent = tangent_at(points, k);
            for side in [-1.0f32, 1.0] {
                mesh.vertices.push(HairCardVertex {
                    position: point.to_array(),
                    along: k as f32 / HAIR_SEGMENTS as f32,
                    tangent: tangent.to_array(),
                    side,
                });
            }
        }
        for segment in 0..HAIR_SEGMENTS as u32 {
            let a = base + segment * 2;
            mesh.indices
                .extend_from_slice(&[a, a + 1, a + 2, a + 1, a + 3, a + 2]);
        }
        used.push(guide as u32);
        guide += stride;
    }
    (mesh, used, stride as u32)
}

/// The direction a strand runs at point `k`: the segment either side of it, averaged.
pub(crate) fn tangent_at(points: &[Vec3], k: usize) -> Vec3 {
    let before = points[k.saturating_sub(1)];
    let after = points[(k + 1).min(points.len() - 1)];
    (after - before).try_normalize().unwrap_or(Vec3::Y)
}

/// Where a groom's root is: what moves it, every frame.
///
/// Hair rides on a joint of a character that is being animated, and the renderer has that
/// character's *palette* -- skinning matrices, which are the joint's global transform times its
/// inverse bind. A skinning matrix is exactly the thing a groom wants: it carries a point from
/// where the character was bound to where the joint has taken it, which is what a scalp does to
/// the hair growing out of it. So [`HairRoot::Joint`] is `palette[index] * bind_global`, where
/// `bind_global` is whatever takes the groom's own points into the character's bind space.
///
/// That second matrix is the identity for every groom that comes out of a side-car, because
/// `docs/book/src/reference/character-sidecars.md` has `.ackhair` positions in the *character's*
/// space -- the armature's own, the space the skin is in -- and not in the joint's. A groom
/// authored around a joint's origin instead passes that joint's bind-space global, and the two
/// meet in the same posed model space. Handing in the joint's *bind global* while the points are
/// already in the character's space adds the joint's position and rotation a second time, which
/// puts a bob a joint's height above the head it belongs to.
///
/// [`HairRoot::Transform`] is there for hair on something that is not skinned at all, and for an
/// engine that would rather say; it is the same matrix by the same rule, worked out by the
/// caller. [`HairRoot::JointOf`] is [`HairRoot::Joint`] for a joint of *another* entity, which is
/// what a character wearing several grooms on child entities of its own needs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HairRoot {
    /// A transform in the entity's model space, which the caller sets: what carries the groom's
    /// own points to where they are now, before the entity's model matrix.
    Transform(Mat4),
    /// A joint of the entity's own [`SkinnedMeshRenderer`](crate::SkinnedMeshRenderer):
    /// `palette[index] * bind_global`, with `bind_global` taking the groom's points into the
    /// character's bind space (the identity for a side-car groom).
    Joint { index: u32, bind_global: Mat4 },
    /// A joint of *another* entity's palette, and that entity's model matrix rather than this
    /// one's.
    ///
    /// A character wears several grooms, and a groom is a component: several of them means
    /// several entities. The renderer resolves this against `entity`'s render-interpolated
    /// transform and the palette it was skinned by this frame, so a groom on a child entity
    /// rides its character's head with nothing rewritten per tick. An `entity` with no palette
    /// this frame leaves the groom where it was groomed.
    JointOf {
        entity: Entity,
        index: u32,
        bind_global: Mat4,
    },
}

impl Default for HairRoot {
    fn default() -> Self {
        Self::Transform(Mat4::IDENTITY)
    }
}

/// What hair collides with: the ragdoll's capsules, in the entity's model space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HairCapsule {
    pub a: Vec3,
    pub b: Vec3,
    pub radius: f32,
}

impl Default for HairCapsule {
    fn default() -> Self {
        Self {
            a: Vec3::ZERO,
            b: Vec3::Y * 0.1,
            radius: 0.09,
        }
    }
}

/// Capsules one groom may collide against in a frame.
///
/// A head, a neck, two shoulders and a chest is five, and a groom that collided with a whole
/// skeleton would be a groom whose simulation cost grew with the rig rather than with the hair.
pub const MAX_HAIR_CAPSULES: usize = 8;

/// How a groom is shaded.
///
/// The defaults are dark brown hair with the cuticle tilt the measurements give
/// (Marschner et al., "Light Scattering from Human Hair Fibers", SIGGRAPH 2003, §4: a scale
/// tilt of five to ten degrees, and a longitudinal roughness around five to ten). A groom that
/// sets none of this is still shaded with three lobes and a scattering term, which is the
/// difference between hair and dark plastic wire.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HairMaterial {
    /// The colour at the root and at the tip, linear. `None` takes the groom's own.
    pub root_colour: Option<[f32; 3]>,
    pub tip_colour: Option<[f32; 3]>,
    /// The cuticle tilt in degrees, as Marschner measures it: negative, five to ten. The R
    /// lobe is shifted by it, TT by minus half of it and TRT by minus three halves, which is
    /// what separates the primary highlight from the secondary one.
    pub cuticle_tilt: f32,
    /// The longitudinal roughness in degrees: the width of the R lobe's Gaussian. TT is half
    /// as wide and TRT twice as wide, again as the paper has them.
    pub longitudinal_roughness: f32,
    /// The azimuthal roughness, 0 to 1: how far round the fibre the secondary highlight is
    /// smeared.
    pub azimuthal_roughness: f32,
    /// The index of refraction of the fibre. 1.55 is keratin's.
    pub ior: f32,
    /// How strongly the specular lobes count overall.
    pub specular: f32,
    /// How strongly the multiple-scattering term counts. A blonde groom lives on this; a black
    /// one has almost none of it.
    pub scatter: f32,
    /// How many strand widths of hair the scattering term assumes the light came through. The
    /// tint it applies is the colour raised to this, which is the dual-scattering idea reduced
    /// to one number (Zinke et al., "Dual Scattering Approximation for Fast Multiple Scattering
    /// in Hair", SIGGRAPH 2008).
    pub scatter_depth: f32,
    /// How much the strand widths in the file are multiplied by. A groom cooked in millimetres
    /// by a tool that thought they were metres is fixed here rather than in the file.
    pub width_scale: f32,
    /// How wide a generated card is, as a multiple of the guides it stands for.
    ///
    /// A card replaces a run of guides and has to cover what they covered, so the width it is
    /// measured against is the clump spacing times how many guides one card replaced. A little
    /// over one, so neighbouring cards meet rather than leaving a parting between them.
    pub card_width: f32,
    /// How opaque the hair is to the light in its own shadow, per unit of accumulated coverage.
    pub self_shadow: f32,
    /// The size on screen, in pixels of the groom's bounding sphere's diameter, at which strands
    /// give way to cards. Below `lod_cards` it is all cards, above `lod_strands` all strands, and
    /// in between the two cross-fade.
    ///
    /// Pixels rather than a fraction of the screen, because what a strand has to be worth is a
    /// number of pixels: the same head at the same distance is worth strands at 4K and cards on
    /// a phone. [`Renderer`](crate::Renderer) measures it against the height it is rendering at.
    pub lod_cards: f32,
    pub lod_strands: f32,
}

impl Default for HairMaterial {
    fn default() -> Self {
        Self {
            root_colour: None,
            tip_colour: None,
            cuticle_tilt: -7.5,
            longitudinal_roughness: 7.5,
            azimuthal_roughness: 0.3,
            ior: 1.55,
            specular: 1.0,
            scatter: 1.0,
            scatter_depth: 1.4,
            width_scale: 1.0,
            card_width: 1.15,
            self_shadow: 1.6,
            lod_cards: 140.0,
            lod_strands: 260.0,
        }
    }
}

/// How a groom's guides move.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HairPhysics {
    /// How strongly a strand returns to the shape it was groomed in, 0 to 1.
    pub shape: f32,
    /// The fraction of its velocity a point keeps per second in still air.
    pub damping: f32,
    pub gravity: Vec3,
    /// How hard the wind pulls a strand towards its own speed.
    pub wind: f32,
    pub substeps: u32,
    pub iterations: u32,
    /// Kept between a point and a capsule's surface, metres.
    pub collision_margin: f32,
    /// How much sliding a point loses where it touches a capsule, 0 to 1.
    pub friction: f32,
}

impl Default for HairPhysics {
    /// `ackee_anim::xpbd::StrandSettings`' own defaults, because the two simulations are meant
    /// to end up in the same place and a difference in the numbers would be the first reason
    /// they did not.
    fn default() -> Self {
        Self {
            shape: 0.15,
            damping: 0.4,
            gravity: Vec3::new(0.0, -9.81, 0.0),
            wind: 1.0,
            substeps: 2,
            iterations: 4,
            collision_margin: 0.004,
            friction: 0.5,
        }
    }
}

/// Hair on an entity: which groom, how it is shaded, where its root is and what it collides
/// with.
///
/// The guides move one of two ways. On the Full tier the renderer steps them itself, in a
/// compute pass mirroring `ackee_anim::xpbd::StrandSim`. Everywhere else -- and wherever the
/// engine wants a simulation it can hash into a report -- the engine steps that CPU simulation
/// and hands the world-space points in through [`HairRenderer::guides`], which the renderer
/// takes as given and never touches. Eyebrows, lashes and beards set `simulate` to false and
/// are just small grooms that hold their groomed shape.
#[derive(Debug, Clone, PartialEq)]
pub struct HairRenderer {
    pub groom: Handle<GpuGroom>,
    pub material: HairMaterial,
    pub physics: HairPhysics,
    pub root: HairRoot,
    /// Capsules in the entity's model space. Longer than [`MAX_HAIR_CAPSULES`] is truncated.
    pub capsules: Vec<HairCapsule>,
    /// Guide points in world space, `guide * HAIR_POINTS + k`, from whoever stepped them.
    /// `None` leaves the guides to the renderer.
    pub guides: Option<std::sync::Arc<[Vec3]>>,
    /// Whether the renderer's own simulation steps this groom. False for brows and lashes, and
    /// ignored entirely where `guides` is set.
    pub simulate: bool,
    /// The wind, in metres a second, in world space. Phase 21 drives it.
    pub wind: Vec3,
    /// What tells this groom apart from the one beside it, where the two are the same groom.
    ///
    /// A crowd is one bob on thirty heads, and thirty heads whose hair gusts on the same beat
    /// read as thirty copies rather than thirty people. The seed offsets the solver's gust and
    /// the noise the expansion gives each strand, so the same groom blows differently on each
    /// of them. Zero is the seed everything has had, and leaves both exactly as they were.
    pub seed: u32,
    pub visible: bool,
}

impl Default for HairRenderer {
    fn default() -> Self {
        Self {
            groom: Handle::from_bits(0),
            material: HairMaterial::default(),
            physics: HairPhysics::default(),
            root: HairRoot::default(),
            capsules: Vec::new(),
            guides: None,
            simulate: true,
            wind: Vec3::ZERO,
            seed: 0,
            visible: true,
        }
    }
}

impl Component for HairRenderer {}

/// Scene-wide hair settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HairSettings {
    /// Whether the main light's deep opacity maps are built and read. Off renders the same hair
    /// without self-shadow, which is the comparison the tests make.
    pub self_shadow: bool,
    /// The deep opacity map's resolution.
    pub shadow_size: u32,
    /// How thick one opacity layer is, in metres, behind the front-most hair.
    pub layer_depth: f32,
    /// Whether strands are drawn at all. Off leaves cards, which is what the Downlevel tier
    /// has whatever this says.
    pub strands: bool,
}

impl Default for HairSettings {
    fn default() -> Self {
        Self {
            self_shadow: true,
            shadow_size: 1024,
            layer_depth: 0.02,
            strands: true,
        }
    }
}

/// What the hair passes came to this frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HairStats {
    /// Grooms drawn.
    pub grooms: u32,
    /// Strands expanded and drawn: guides and children, over every groom.
    pub strands: u32,
    /// Points those strands came to, which is what the expansion writes and the ribbons read.
    pub points: u32,
    /// Guide strands the simulation stepped on the GPU.
    pub simulated: u32,
    /// Grooms whose guides the engine handed in rather than the renderer stepping them.
    pub cpu_guides: u32,
    /// Card ribbons drawn, over every groom.
    pub cards: u32,
    /// Whether the frame built deep opacity maps.
    pub deep_opacity: bool,
    /// Whether a compute pass expanded the strands, which is the Full tier's path and no
    /// other. A Downlevel frame draws cards and this stays false.
    pub compute: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A groom's bytes, written the way the specification says, for the tests that do not want
    /// a file.
    fn encode(groom: &GroomData) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&MAGIC);
        bytes.extend_from_slice(&VERSION.to_le_bytes());
        bytes.extend_from_slice(&(groom.strand_count() as u32).to_le_bytes());
        bytes.extend_from_slice(&(groom.positions.len() as u32).to_le_bytes());
        for value in [groom.root_width, groom.tip_width, groom.clump, groom.frizz] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        bytes.extend_from_slice(&groom.children.to_le_bytes());
        for colour in [groom.root_colour, groom.tip_colour] {
            for channel in colour {
                bytes.extend_from_slice(&channel.to_le_bytes());
            }
        }
        for &first in &groom.first_point {
            bytes.extend_from_slice(&first.to_le_bytes());
        }
        for point in &groom.positions {
            for coordinate in point {
                bytes.extend_from_slice(&coordinate.to_le_bytes());
            }
        }
        bytes
    }

    fn sample() -> GroomData {
        let mut groom = GroomData {
            children: 4,
            ..Default::default()
        };
        for strand in 0..6 {
            let angle = strand as f32 / 6.0 * std::f32::consts::TAU;
            groom.first_point.push(groom.positions.len() as u32);
            for k in 0..5 {
                let up = k as f32 * 0.04;
                groom
                    .positions
                    .push([angle.cos() * 0.09, 1.6 + up, angle.sin() * 0.09]);
            }
        }
        groom
    }

    #[test]
    fn a_groom_round_trips_through_the_bytes_the_specification_gives() {
        let groom = sample();
        let bytes = encode(&groom);
        assert_eq!(bytes.len(), 64 + 4 * 6 + 12 * 30);
        let read = GroomData::named(&bytes, "Sample").unwrap();
        assert_eq!(read.name, "Sample");
        assert_eq!(read.first_point, groom.first_point);
        assert_eq!(read.positions, groom.positions);
        assert_eq!(read.children, 4);
    }

    #[test]
    fn bad_bytes_are_refused_with_a_sentence_rather_than_trusted() {
        let bytes = encode(&sample());
        assert!(
            GroomData::decode(b"nonsense")
                .unwrap_err()
                .contains("magic")
        );
        let mut wrong = bytes.clone();
        wrong[8] = 2;
        assert!(GroomData::decode(&wrong).unwrap_err().contains("version 2"));
        let short = &bytes[..bytes.len() - 12];
        assert!(GroomData::decode(short).unwrap_err().contains("bytes long"));
        // A strand that starts somewhere other than point zero.
        let mut wrong = bytes.clone();
        wrong[64..68].copy_from_slice(&1u32.to_le_bytes());
        assert!(
            GroomData::decode(&wrong)
                .unwrap_err()
                .contains("point zero")
        );
        // Counts so large that the length they imply cannot be computed at all.
        let mut huge = bytes.clone();
        huge[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
        huge[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(GroomData::decode(&huge).is_err());
    }

    /// Every strand leaves with the same number of points however many it arrived with, and
    /// they are spread evenly along the curve rather than along its index.
    #[test]
    fn strands_are_resampled_to_one_stride_by_arc_length() {
        // Three points, crowded at the root: a half-metre segment and a two-centimetre one.
        let points = [[0.0, 0.0, 0.0], [0.5, 0.0, 0.0], [0.52, 0.0, 0.0]];
        let out = resample(&points);
        assert_eq!(out.len(), HAIR_POINTS);
        assert_eq!(out[0], Vec3::ZERO);
        assert!((out[HAIR_POINTS - 1].x - 0.52).abs() < 1e-5);
        for pair in out.windows(2) {
            assert!(
                (pair[0].distance(pair[1]) - 0.52 / HAIR_SEGMENTS as f32).abs() < 1e-4,
                "{pair:?}",
            );
        }
        // A degenerate strand is every point at once rather than a division by zero.
        assert!(
            resample(&[[1.0, 2.0, 3.0]; 3])
                .iter()
                .all(|p| *p == Vec3::new(1.0, 2.0, 3.0))
        );
    }

    #[test]
    fn children_are_a_function_of_the_indices_and_of_nothing_else() {
        let groom = sample();
        let first = build_groom(&groom);
        let second = build_groom(&groom);
        assert_eq!(first, second, "two builds of one groom are one groom");
        assert_eq!(first.guide_count, 6);
        assert_eq!(
            first.strands.len(),
            6 * 5,
            "six guides and four children each"
        );
        assert_eq!(first.offsets.len(), first.strands.len() * HAIR_POINTS);
        // The guides come first and are offset from themselves by nothing.
        for guide in 0..6 {
            assert_eq!(first.strands[guide].guide, guide as u32);
            for k in 0..HAIR_POINTS {
                assert_eq!(first.offsets[guide * HAIR_POINTS + k], Vec3::ZERO);
            }
        }
        // A child closes on its guide: it is further away at the root than at the tip.
        let child = 6 * HAIR_POINTS;
        let at_root = first.offsets[child].length();
        let at_tip = first.offsets[child + HAIR_SEGMENTS].length();
        assert!(at_root > 0.0 && at_tip < at_root, "{at_root} then {at_tip}");
        // And it is inside the clump the spacing measures, frizz and all.
        assert!(
            at_root <= first.spacing + 1e-6,
            "{at_root} of {}",
            first.spacing
        );
    }

    #[test]
    fn a_groom_without_cards_is_given_some() {
        let built = build_groom(&sample());
        assert!(!built.cards.vertices.is_empty() && !built.cards.indices.is_empty());
        assert_eq!(
            built.card_guides.len(),
            6,
            "a small groom cards every guide"
        );
        assert_eq!(built.cards.vertices.len(), 6 * HAIR_POINTS * 2);
        assert_eq!(built.cards.indices.len(), 6 * HAIR_SEGMENTS * 6);
        assert!(
            built
                .cards
                .indices
                .iter()
                .all(|&i| (i as usize) < built.cards.vertices.len())
        );
        // An authored mesh is taken as it is.
        let authored = HairCardMesh {
            vertices: vec![HairCardVertex::default(); 4],
            indices: vec![0, 1, 2],
        };
        let groom = GroomData {
            cards: Some(authored.clone()),
            ..sample()
        };
        assert_eq!(build_groom(&groom).cards, authored);
    }

    /// A groom of one strand, or of none, is content somebody will make one day; neither may
    /// panic and neither may divide by a spacing of nothing.
    #[test]
    fn a_groom_of_nothing_much_still_builds() {
        let empty = build_groom(&GroomData::default());
        assert_eq!(empty.guide_count, 0);
        assert!(empty.strands.is_empty() && empty.cards.vertices.is_empty());
        assert!(empty.spacing > 0.0);
        let mut one = GroomData::default();
        one.first_point.push(0);
        one.positions
            .extend_from_slice(&[[0.0, 0.0, 0.0], [0.0, 0.1, 0.0]]);
        let built = build_groom(&one);
        assert_eq!(built.guide_count, 1);
        assert!(built.spacing > 0.0 && built.radius > 0.0);
        assert!(built.guides.iter().all(|p| p.is_finite()));
        assert!(built.offsets.iter().all(|p| p.is_finite()));
    }

    /// The clamp is not decoration: `children` is four bytes of a file and a groom asking for
    /// all of them would be asked for a hundred billion strands.
    #[test]
    fn a_file_asking_for_impossible_children_is_clamped() {
        let groom = GroomData {
            children: u32::MAX,
            ..sample()
        };
        let built = build_groom(&groom);
        assert_eq!(built.strands.len(), 6 * (1 + MAX_CHILDREN as usize));
    }
}
