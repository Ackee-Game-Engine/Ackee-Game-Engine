//! The strand library: grooms grown on the base's scalp, brows and lashes.
//!
//! Every groom is a set of **guide** strands, which is all a `.ackhair` holds; the children
//! that make it look like hair are grown from `children`, `clump` and `frizz` when the renderer
//! loads it. A scalp guide starts at a root on the scalp — wherever [`crate::figure::scalp_cover`]
//! says hair grows — **lifts off the skin** over its first couple of centimetres, then **follows
//! the scalp** round to the side or the back of the head before it leaves it and hangs. A
//! ponytail is the same thing with somewhere to be gathered first.
//!
//! Following the scalp is the whole of what keeps hair off a face. A strand that leaves its root
//! along the normal and then turns straight down does what the first library did: the normal at
//! the hairline points out of the forehead, so every front strand was thrown clear of the brow
//! and then fell across the eyes, the nose and the mouth. Here a strand's path over the scalp is
//! written in the head's own longitude and latitude, and a front strand's longitude is carried
//! away from the face — to the left of the parting or to the right of it — before its latitude is
//! allowed to descend. It reaches the air at the temple, beside the face rather than over it.
//!
//! **The lift is what makes it hair rather than paint.** The second library lay on the skull: the
//! path hugged the surface, so a clump of children — which the renderer spreads in a disc across
//! the guide's own root direction — put half of itself *inside* the head, where the depth buffer
//! threw it away. Half the hair was never drawn, the scalp showed between what was left, and the
//! silhouette was the skull's own. A strand now leaves at an angle and arcs over, and by the time
//! it is travelling it is riding on [`Shape::lift`] of hair beneath it — a couple of centimetres
//! at the crown. Every child is then outside the skin, the head of hair is twice as dense for
//! nothing, and the outline stands off the bone the way hair does.
//!
//! What breaks the remaining evenness is written down in [`Wisp`]: a ragged cut, a broad wave, a
//! drift of its own and, for a few strands in twenty, a flyaway that leaves the mass. Locks pull
//! their tips together on top of that ([`locks`]), so the silhouette is a handful of tapering
//! hanks rather than one curtain. The hairline is ragged by a fine noise and carries a fringe of
//! **baby hairs** — short wisps rooted a few millimetres below where the hairline proper stops.
//!
//! Nothing is random. The roots are a lattice, the shaping is arithmetic, and the only thing
//! that stands in for randomness is value noise from a fixed seed, so a groom is the same
//! groom on every machine.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use glam::Vec3;

use crate::ackhair::Groom;
use crate::figure::{self, head_direction, head_normal, head_surface, scalp_cover};
use crate::noise::noise2;
use crate::proxy;
use crate::surface::smoothstep;

/// The styles the pack ships.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    /// A short crop that follows the skull.
    ShortCrop,
    /// A bob to the jaw.
    Bob,
    /// Long and straight, to the shoulder blades.
    LongStraight,
    /// Gathered behind the head and hanging from there.
    Ponytail,
    /// Eyebrows.
    Brows,
    /// Upper lashes.
    Lashes,
}

/// Every style with the name its file carries, in the order the pack writes them.
pub const STYLES: [(&str, Style); 6] = [
    ("short_crop", Style::ShortCrop),
    ("bob", Style::Bob),
    ("long_straight", Style::LongStraight),
    ("ponytail", Style::Ponytail),
    ("brows", Style::Brows),
    ("lashes", Style::Lashes),
];

/// The style of that name.
pub fn style(name: &str) -> Option<Style> {
    STYLES
        .iter()
        .find(|(known, _)| *known == name)
        .map(|(_, style)| *style)
}

/// How many guides a groom is grown with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroomOptions {
    /// Rows of roots from the crown to the shed ring. Each row carries as many roots as its
    /// own circumference asks for, so the crown is not denser than the sides; a row's roots
    /// are kept where hair grows.
    pub resolution: usize,
    /// Points along a scalp strand. Brows and lashes always use three.
    pub points: usize,
}

impl Default for GroomOptions {
    fn default() -> Self {
        Self {
            resolution: 22,
            points: 12,
        }
    }
}

impl GroomOptions {
    /// Few enough strands for a test.
    pub fn coarse() -> Self {
        Self {
            resolution: 6,
            points: 5,
        }
    }
}

// ----- The scalp ----------------------------------------------------------------------------

/// How many cells around and down a mesh scalp is measured into. Sixty-four by thirty-two is
/// about a centimetre a cell on a human head, which is finer than a hairline is sharp.
const SCALP_AROUND: usize = 64;
const SCALP_DOWN: usize = 32;

/// The head a mesh scalp was last measured from, for [`scalp_coverage`].
///
/// The skin baker wants to know where the hair is so it can darken the scalp under it, and it
/// asks with a point and nothing else — it has a vertex of the head and no groom. Whether hair
/// grows at a point is a statement about the *generated* figure's head (see [`MeshScalp::cover`]),
/// so answering for a head that arrived as a mesh needs that head's own alignment, which only
/// [`Scalp::head`] ever works out. It is kept here the first time a head is measured. A pack
/// builds one base before it bakes anything off it, so by the time anybody asks, this is that
/// base; with nothing measured at all the answer falls back to the generated figure's own.
static MEASURED: OnceLock<MeshScalp> = OnceLock::new();

/// The surface a groom is grown on.
///
/// The generated figure's head is a function — [`crate::figure::head_surface`] — and the
/// library was written against it. A base that arrived as a mesh has no such function, so the
/// mesh is measured into the same two things the generator ever asks of a head: **how far the
/// surface is** in a direction from the head's centre, and **whether hair grows there**. Every
/// style, every path over the scalp and every "do not go through the skull" clamp then works
/// the same on either.
#[derive(Debug, Clone, PartialEq)]
pub enum Scalp {
    /// The generated figure's analytic head.
    Figure,
    /// A head that arrived as a mesh, measured.
    Mesh(MeshScalp),
}

/// A head mesh, as far as growing hair on it needs one.
#[derive(Debug, Clone, PartialEq)]
pub struct MeshScalp {
    centre: Vec3,
    /// Half the head's own bounds, and where its eyes are. Between them they carry a point of
    /// this head into the generated one's space -- the same place on a head of that size, lined
    /// up at the eyes -- which is how a hairline drawn for one lands on the other.
    radii: Vec3,
    eyes: Vec3,
    /// How far the surface is from the centre, over a longitude-latitude lattice.
    radius: Vec<f32>,
}

impl Scalp {
    /// Measures a head from the vertices of the head itself — the skull, the face and the ears,
    /// down to about the jaw.
    ///
    /// Two things come out of it. The **radius** in a direction is measured, so a strand lies on
    /// this head's own surface. The **hairline** is not: [`crate::figure::scalp_cover`] is a
    /// statement about where hair grows on a human head, written in the head's own space, and
    /// there is nothing in a mesh of a bald head that says where its owner's hairline is. So the
    /// point is carried into the generated head's space — the same place on a head of that size
    /// — and asked there.
    ///
    /// The two heads are lined up at the **eyes** rather than at their middles, because that is
    /// the landmark the hairline is a fixed distance above and the one a head's proportions are
    /// drawn from. Lining them up at their bounding boxes instead put this base's hairline two
    /// fingers below its own brow.
    pub fn head(points: &[[f32; 3]], eyes: Vec3) -> Self {
        let measured = MeshScalp::measure(points, eyes);
        let _ = MEASURED.set(measured.clone());
        Self::Mesh(measured)
    }

    /// Where the head's middle is: the origin every direction is taken from, every cut line is
    /// measured down from and a ponytail is gathered behind.
    pub fn centre(&self) -> Vec3 {
        match self {
            Self::Figure => figure::HEAD_CENTRE,
            Self::Mesh(mesh) => mesh.centre,
        }
    }

    /// The surface in a direction from the centre.
    pub fn surface(&self, direction: Vec3) -> Vec3 {
        match self {
            Self::Figure => head_surface(direction),
            Self::Mesh(mesh) => mesh.centre + direction * mesh.radius_towards(direction),
        }
    }

    /// The surface and its outward normal at a longitude and latitude.
    fn at(&self, u: f32, v: f32) -> (Vec3, Vec3) {
        match self {
            Self::Figure => (head_surface(head_direction(u, v)), head_normal(u, v)),
            Self::Mesh(mesh) => {
                let point = self.surface(head_direction(u, v));
                // A difference of two neighbours a hundredth of the lattice apart, which is a
                // normal of the measured surface rather than of the sphere under it.
                const STEP: f32 = 0.004;
                let du = self.surface(head_direction(u + STEP, v)) - point;
                let dv = self.surface(head_direction(u, v + STEP)) - point;
                let normal = du.cross(dv).normalize_or_zero();
                let outward = (point - mesh.centre).normalize_or(Vec3::Y);
                let normal = match normal.dot(outward) < 0.0 {
                    true => -normal,
                    false => normal,
                };
                (point, normal.normalize_or(outward))
            }
        }
    }

    /// Whether hair grows at a point on the surface.
    fn cover(&self, point: Vec3) -> f32 {
        match self {
            Self::Figure => scalp_cover(point),
            Self::Mesh(mesh) => mesh.cover(point),
        }
    }

    /// Pushes a point that has ended up inside the head back out to its surface.
    fn outside(&self, point: Vec3) -> Vec3 {
        self.outside_by(point, CLEARANCE)
    }

    /// The same, kept `margin` off the skin rather than against it.
    ///
    /// Everything but a strand's own root wants the second: a guide pinned to the surface
    /// carries its children into the skull, so a path that has to be pushed back out is pushed
    /// out as far as the hair it is riding on would have held it.
    fn outside_by(&self, point: Vec3, margin: f32) -> Vec3 {
        let centre = self.centre();
        let q = point - centre;
        let Some(direction) = q.try_normalize() else {
            return point;
        };
        let least = (self.surface(direction) - centre).length() + margin;
        match q.length() < least {
            true => centre + direction * least,
            false => point,
        }
    }
}

/// How much hair covers a point of a head, 0 where the skin is bare and 1 where it is under
/// the groom.
///
/// The skin baker's question, answered with the hairline the library roots its grooms along, so
/// a darkened scalp and the hair standing on it are the same hairline rather than two drawings
/// of one. The point is in the **character's own space** — the armature's, the space the skin
/// and the `.ackhair` positions are both in — and the answer is carried into the generated
/// figure's head space first where a mesh head has been measured (see [`MEASURED`]).
///
/// It is the hairline and not one style's roots: every scalp style of the library roots itself
/// along the same curve and differs only in where it is cut, so there is one answer rather than
/// four. A caller that wants a particular style's threshold can compare against it.
pub fn scalp_coverage(point_in_character_space: [f32; 3]) -> f32 {
    let point = Vec3::from(point_in_character_space);
    match MEASURED.get() {
        Some(mesh) => mesh.cover(point),
        None => scalp_cover(point),
    }
}

impl MeshScalp {
    fn measure(points: &[[f32; 3]], eyes: Vec3) -> Self {
        // The middle of the head's own bounds, with the left and right halves assumed to
        // balance: a centroid would follow wherever the mesh happens to be finely divided.
        let mut low = Vec3::splat(f32::MAX);
        let mut high = Vec3::splat(f32::MIN);
        for point in points {
            low = low.min(Vec3::from(*point));
            high = high.max(Vec3::from(*point));
        }
        let centre = Vec3::new(0.0, (low.y + high.y) * 0.5, (low.z + high.z) * 0.5);
        // Across and front to back, half the head's own bounds. Up, the distance from the eyes
        // to the crown, which is what the generated head's own half-height is -- its centre is
        // its eye line. Measuring the height off the bounds instead counts whatever of the jaw
        // was included and carries the hairline two fingers down the forehead.
        let radii = Vec3::new(
            (high.x - low.x) * 0.5,
            high.y - eyes.y,
            (high.z - low.z) * 0.5,
        )
        .max(Vec3::splat(0.001));
        let measured = Self {
            centre,
            radii,
            eyes,
            radius: Vec::new(),
        };

        // Every vertex of the head is measured, the face included. Measuring only the scalp and
        // filling the rest in from it was tried and is worse in a way that is worth writing
        // down: what fills in is the crown's radius, so the head the hair wraps becomes a
        // sphere a third wider than the head that is there, and the groom stands off it like a
        // wig on a stand.
        let cells = SCALP_AROUND * SCALP_DOWN;
        let mut radius = vec![0.0f32; cells];
        for point in points {
            let point = Vec3::from(*point);
            let q = point - centre;
            let Some(direction) = q.try_normalize() else {
                continue;
            };
            let cell = Self::cell(direction);
            radius[cell] = radius[cell].max(q.length());
        }
        // A cell no scalp vertex landed in takes its neighbours' mean, which both fills the
        // gaps a mesh coarser than the lattice leaves and continues the skull downwards past
        // the hairline. It runs until nothing is left empty -- a cell still at zero is a
        // direction in which the head is at its own centre, and a strand asked to keep out of a
        // head like that folds in on itself.
        while radius.iter().any(|value| *value <= 0.0) {
            let before = radius.iter().filter(|value| **value > 0.0).count();
            let previous = radius.clone();
            for index in 0..cells {
                if previous[index] > 0.0 {
                    continue;
                }
                let (mut total, mut count) = (0.0f32, 0.0f32);
                for neighbour in Self::neighbours(index) {
                    if previous[neighbour] > 0.0 {
                        total += previous[neighbour];
                        count += 1.0;
                    }
                }
                if count > 0.0 {
                    radius[index] = total / count;
                }
            }
            if radius.iter().filter(|value| **value > 0.0).count() == before {
                break;
            }
        }
        Self { radius, ..measured }
    }

    /// Whether hair grows at a point of *this* head, asked of the generated figure's hairline.
    fn cover(&self, point: Vec3) -> f32 {
        scalp_cover(self.as_generated(point))
    }

    /// The same place on the generated figure's head: lined up at the eyes and scaled by the
    /// ratio of the two heads' bounds.
    fn as_generated(&self, point: Vec3) -> Vec3 {
        let anchor = figure::HEAD_CENTRE + figure::EYE.with_x(0.0);
        anchor + (point - self.eyes) * (figure::HEAD_RADII / self.radii)
    }

    /// The cell a direction falls in: longitude around Y, latitude from the crown.
    fn cell(direction: Vec3) -> usize {
        let (u, v) = Self::coordinates(direction);
        let iu = ((u * SCALP_AROUND as f32) as usize).min(SCALP_AROUND - 1);
        let iv = ((v * SCALP_DOWN as f32) as usize).min(SCALP_DOWN - 1);
        iv * SCALP_AROUND + iu
    }

    fn coordinates(direction: Vec3) -> (f32, f32) {
        let longitude = direction.z.atan2(direction.x);
        let u = (longitude / std::f32::consts::TAU).rem_euclid(1.0);
        let v = direction.y.clamp(-1.0, 1.0).acos() / std::f32::consts::PI;
        (u, v.clamp(0.0, 1.0))
    }

    fn neighbours(index: usize) -> [usize; 4] {
        let (iu, iv) = (index % SCALP_AROUND, index / SCALP_AROUND);
        let left = (iu + SCALP_AROUND - 1) % SCALP_AROUND;
        let right = (iu + 1) % SCALP_AROUND;
        let up = iv.saturating_sub(1);
        let down = (iv + 1).min(SCALP_DOWN - 1);
        [
            iv * SCALP_AROUND + left,
            iv * SCALP_AROUND + right,
            up * SCALP_AROUND + iu,
            down * SCALP_AROUND + iu,
        ]
    }

    /// A lattice read smoothly: bilinear over the four cells around the direction, wrapping the
    /// way round and clamping at the poles.
    fn sample(lattice: &[f32], direction: Vec3) -> f32 {
        let (u, v) = Self::coordinates(direction);
        let fu = u * SCALP_AROUND as f32 - 0.5;
        let fv = (v * SCALP_DOWN as f32 - 0.5).clamp(0.0, SCALP_DOWN as f32 - 1.0);
        let (u0, v0) = (fu.floor(), fv.floor());
        let (tu, tv) = (fu - u0, fv - v0);
        let iu = |offset: i32| {
            ((u0 as i32 + offset).rem_euclid(SCALP_AROUND as i32)) as usize % SCALP_AROUND
        };
        let iv = |offset: i32| ((v0 as i32 + offset).max(0) as usize).min(SCALP_DOWN - 1);
        let at = |du: i32, dv: i32| lattice[iv(dv) * SCALP_AROUND + iu(du)];
        let top = at(0, 0) * (1.0 - tu) + at(1, 0) * tu;
        let bottom = at(0, 1) * (1.0 - tu) + at(1, 1) * tu;
        top * (1.0 - tv) + bottom * tv
    }

    fn radius_towards(&self, direction: Vec3) -> f32 {
        Self::sample(&self.radius, direction)
    }
}

/// The latitude the hair leaves the scalp at: the widest part of the skull, below the ear and
/// above the point where the jaw takes over. Past this the head narrows and hair hangs free
/// rather than following it in.
const SHED: f32 = 0.66;

/// How far down the head the root lattice reaches. Past [`SHED`], because a head of hair has
/// roots at the nape and behind the ears and a groom that stops where the skull stops holding
/// hair up is bald there; [`crate::figure::scalp_cover`] is what keeps them off the neck.
const ROOT_SHED: f32 = 0.78;

/// Where the parting is, as a longitude either side of the face's own (0.75). Positive puts it
/// off centre towards +X, which is the side the base's own asymmetries lean to.
const PARTING: f32 = 0.02;

/// How far either side of the parting the roots are drawn towards it, as a longitude, and how
/// far in they are drawn.
///
/// A parting is as wide as the gap between the last root on one side and the first on the
/// other, and a lattice laid down without knowing where the parting is leaves that gap a whole
/// cell across — a centimetre of bare skin, which is the pale stripe the groom was rewritten
/// for. Squeezing the rows either side of it halves the gap and doubles the density beside it,
/// which is the same two things a comb does.
const PARTING_REACH: f32 = 0.085;
const PARTING_SQUEEZE: f32 = 0.55;

/// How far off the skin the roots and the scalp path sit. A strand drawn *on* the surface
/// z-fights the skin it grows out of, and the straight line between two of a guide's points cuts
/// the corner off the curve they were sampled from — a centimetre of chord on a skull sags
/// rather over a millimetre, which this covers.
const CLEARANCE: f32 = 0.0025;

/// How far a root is moved off its lattice cell, as a fraction of the cell.
///
/// A lattice drawn exactly is a lattice that shows: the rows read as combed furrows with the
/// skin between them. It is a quarter of a cell and not more because of what the renderer does
/// with the roots — a clump is as wide as *half the mean distance from a root to its nearest
/// neighbour*, so jitter that brings any pair close narrows every clump on the head and opens
/// the gaps it was meant to hide.
const JITTER: f32 = 0.24;

/// How much the hairline wanders, in the units [`crate::figure::scalp_cover`] answers in. Its
/// noise is fine — a few roots' worth of wavelength — so the edge is serrated rather than
/// scalloped, which is what a hairline is.
const HAIRLINE_EDGE: f32 = 0.09;

/// How close to the hairline a root has to be to be given a second one beside it, in the same
/// units: the band the hairline's own extra row is laid in.
const HAIRLINE_ROW: f32 = 0.34;

/// How far below the hairline the fringe of baby hairs is rooted, in the same units. A
/// hairline that stops dead is a wig's; a real one frays downwards for a few millimetres.
const BABY_BAND: f32 = 0.20;

/// How long a baby hair is, at most, and how far off the skin it arches on the way.
const BABY_LENGTH: f32 = 0.009;
const BABY_ARCH: f32 = 0.0035;

/// How many locks the head is divided into, around and from the crown down. Six or so strands
/// to a lock, which is what a hank of hair is.
const LOCK_AROUND: f32 = 26.0;
const LOCK_DOWN: f32 = 6.0;

/// Where a strand stops.
#[derive(Debug, Clone, Copy)]
enum Cut {
    /// A cut line at this height in the head's own space, which is how a bob and a long cut are
    /// cut: every strand ends level with the others whatever length it took to get there.
    Level(f32),
    /// A length in metres, which is how a crop is cut: it follows the skull and stops.
    Length(f32),
}

/// What a style looks like: where it is cut, where its roots may sit, and where it is gathered
/// on the way if it is gathered at all.
struct Shape {
    cut: Cut,
    /// Where the strands are pulled through before they fall.
    gather: Option<Vec3>,
    /// The lowest a strand's root may sit on the scalp, as a cover threshold.
    cover: f32,
    /// How much of the cut line value noise moves, in metres, so the ends are not a blade.
    ragged: f32,
    /// How hard a hanging strand turns towards the ground, per centimetre of strand.
    fall: f32,
    /// How far a hanging strand draws in towards the head's centre line as it falls. Hair
    /// leaves the skull at its widest and the head narrows below that, so a strand that fell
    /// straight would stand off the jaw by the difference and read as a pair of wings; a cut
    /// that comes in under the jaw is what a bob is.
    under: f32,
    /// How far off the skin a strand is riding by the time it is travelling: the hair beneath
    /// it. This is the groom's volume, and the reason a clump of children is outside the head
    /// rather than half inside it.
    lift: f32,
    /// How hard a lock pulls its members' tips together, 0 to 1.
    lock: f32,
    /// How far the broad wave carries a tip sideways, in metres. One wave over the hanging
    /// length, because the renderer resamples a guide to eight points and anything finer than
    /// a seventh of the strand is chorded away.
    wave: f32,
    /// The share of strands that leave the mass, 0 to 1.
    flyaways: f32,
}

fn shape(style: Style, centre: Vec3) -> Shape {
    match style {
        // Short enough that it never leaves the skull: the cut is a length, not a line.
        Style::ShortCrop => Shape {
            cut: Cut::Length(0.052),
            gather: None,
            cover: 0.45,
            ragged: 0.009,
            fall: 0.45,
            under: 0.06,
            lift: 0.013,
            lock: 0.26,
            wave: 0.003,
            flyaways: 0.08,
        },
        // The jaw is at -0.099 in the head's space and the chin at -0.112, so a line at -0.103
        // is a bob that ends level with the jaw at the sides and just below it at the back.
        Style::Bob => Shape {
            cut: Cut::Level(-0.103),
            gather: None,
            cover: 0.38,
            ragged: 0.016,
            fall: 0.85,
            under: 0.34,
            lift: 0.021,
            lock: 0.48,
            wave: 0.009,
            flyaways: 0.05,
        },
        Style::LongStraight => Shape {
            cut: Cut::Level(-0.330),
            gather: None,
            cover: 0.38,
            ragged: 0.028,
            fall: 0.90,
            under: 0.16,
            lift: 0.021,
            lock: 0.52,
            wave: 0.018,
            flyaways: 0.05,
        },
        Style::Ponytail => Shape {
            cut: Cut::Level(-0.250),
            gather: Some(centre + Vec3::new(0.0, -0.030, 0.108)),
            cover: 0.40,
            ragged: 0.022,
            fall: 0.50,
            under: 0.10,
            lift: 0.016,
            lock: 0.56,
            wave: 0.012,
            flyaways: 0.04,
        },
        Style::Brows | Style::Lashes => Shape {
            cut: Cut::Length(0.012),
            gather: None,
            cover: 1.0,
            ragged: 0.0,
            fall: 0.9,
            under: 0.0,
            lift: 0.0,
            lock: 0.0,
            wave: 0.0,
            flyaways: 0.0,
        },
    }
}

/// How thick the strands are, how hard the children clump to their guide and how many of them
/// there are. A guide costs a fixed-step solve and a child costs a draw, so the mass comes from
/// the children: [`GroomOptions::resolution`] buys the shape and `children` buys the head of
/// hair.
///
/// The widths are **a render's and not a micrometer's**. A fibre is sixty to a hundred microns
/// across and a pixel on a portrait is three hundred, so the renderer draws every strand one
/// pixel wide and takes its coverage from the width it was asked for: what a groom's widths
/// really set is how opaque a head of hair is, and a hundred microns times sixty-five strands
/// across six millimetres of clump comes out at a third. A third is a head of hair you can see
/// the scalp through, which is what the second library looked like. Two hundred and twenty is
/// the number that closes it — a clump of the density hair actually has, spent on a fifteenth
/// of the fibres.
///
/// The **clump is low**, and that is the other half of the same argument. A child's offset from
/// its guide is scaled by `1 - clump * t`, so a clump of four fifths is a clump a fifth of its
/// width by the tip: over the scalp, where every strand is running beside its neighbours, that
/// is a comb of separated streaks with the skin showing between them, which is exactly what the
/// last groom's crown looked like. The tips of a head of hair do gather — but they gather into
/// *locks*, which [`locks`] does to the guides themselves, and a lock of six guides that each
/// keep their own width is a hank rather than six wires.
fn fibres(style: Style) -> (f32, f32, f32, f32, u32) {
    match style {
        // root width, tip width, clump, frizz, children
        Style::Brows | Style::Lashes => (0.000_12, 0.000_03, 0.70, 0.05, 8),
        Style::ShortCrop => (0.000_25, 0.000_10, 0.40, 0.26, 64),
        Style::Bob | Style::LongStraight | Style::Ponytail => (0.000_24, 0.000_07, 0.46, 0.32, 64),
    }
}

/// Grows a groom on the generated figure's head.
pub fn generate(name: &str, style: Style, options: GroomOptions) -> Groom {
    generate_on(name, style, options, &Scalp::Figure)
}

/// Grows a groom on a head.
///
/// Brows and lashes are grown against the generated figure's own face whatever the scalp says,
/// because they are placed off its eye sockets and its brow ridge rather than off a surface. A
/// base whose head arrived as a mesh does not grow them at all: it brings its own, as geometry
/// its library already fitted to the face.
pub fn generate_on(name: &str, style: Style, options: GroomOptions, scalp: &Scalp) -> Groom {
    let mut groom = Groom::new(name);
    match style {
        Style::Brows => brows(&mut groom, options),
        Style::Lashes => lashes(&mut groom, options),
        _ => self::scalp(&mut groom, style, options, scalp),
    }
    // Dark brown rather than black, and warm: a black groom has nothing for the three specular
    // lobes to be brighter than, so the strand structure the shading model draws is thrown away
    // by the eye as a flat silhouette. The tip is lighter than the root because a hair that has
    // been out in the world for two years is.
    let (root, tip) = match style {
        Style::Brows | Style::Lashes => ([0.055, 0.032, 0.020], [0.085, 0.052, 0.032]),
        _ => ([0.072, 0.039, 0.022], [0.178, 0.104, 0.058]),
    };
    groom.root_colour = root;
    groom.tip_colour = tip;
    let (root_width, tip_width, clump, frizz, children) = fibres(style);
    groom.root_width = root_width;
    groom.tip_width = tip_width;
    groom.clump = clump;
    groom.frizz = frizz;
    groom.children = children;
    groom
}

/// One root of the lattice.
#[derive(Debug, Clone, Copy)]
struct Root {
    u: f32,
    v: f32,
    /// A wisp of the fringe below the hairline rather than a strand of the groom.
    baby: bool,
}

/// One row of the lattice, measured on the scalp it will be laid on.
///
/// The head's longitude is *warped* — [`crate::figure::head_direction`] compresses it towards the
/// face by a third and stretches it behind the ears by the same, which is what makes an
/// ellipsoid a skull — so a row of roots laid down at equal steps of `u` is a row that is half
/// as dense at the back of the head as at the front. That was the bald wedge down the back of
/// the second groom's bob, and no amount of width fixes it, because there is simply no hair
/// there to widen.
///
/// So a row is measured: the ring is walked, its length on this scalp added up, and the roots
/// are put down at equal distances along it. The ring is the same shape whichever head it is,
/// so the same arithmetic evens out a measured mesh's own bulges too.
struct Ring {
    /// Cumulative distance along the ring at each of `SAMPLES + 1` longitudes.
    lengths: Vec<f32>,
    /// How far apart the roots of this row are, and how many of them there are.
    across: usize,
}

impl Ring {
    /// How finely a ring is walked. A hundred and ninety-two is under a millimetre a step on a
    /// human head, which is a tenth of the spacing it is used to work out.
    const SAMPLES: usize = 192;

    /// Measures the row at latitude `row`, whose neighbours are `dv` away.
    fn at(row: f32, dv: f32, scalp: &Scalp) -> Self {
        let mut lengths = Vec::with_capacity(Self::SAMPLES + 1);
        let mut total = 0.0f32;
        let mut previous = scalp.surface(head_direction(0.0, row));
        lengths.push(0.0);
        for step in 1..=Self::SAMPLES {
            let point = scalp.surface(head_direction(step as f32 / Self::SAMPLES as f32, row));
            total += point.distance(previous);
            previous = point;
            lengths.push(total);
        }
        // How far this row is from the next, averaged round the head: the other side of the
        // cell. A triangular lattice wants its rows `sin 60°` of a step apart, so the step
        // along the row is the row spacing times its reciprocal.
        let mut down = 0.0f32;
        const OVER: usize = 8;
        for step in 0..OVER {
            let u = step as f32 / OVER as f32;
            down += scalp
                .surface(head_direction(u, row))
                .distance(scalp.surface(head_direction(u, row + dv)));
        }
        down /= OVER as f32;
        let pitch = (down * 1.154_7).max(1e-4);
        let across = ((total / pitch).round() as usize).max(3);
        Self { lengths, across }
    }

    /// The longitude `along` of the way round the ring, by distance rather than by angle.
    fn longitude(&self, along: f32) -> f32 {
        let total = self.lengths[Self::SAMPLES];
        let want = (along.rem_euclid(1.0)) * total;
        let at = self.lengths.partition_point(|&l| l < want).max(1) - 1;
        let (from, to) = (self.lengths[at], self.lengths[(at + 1).min(Self::SAMPLES)]);
        let t = match to > from {
            true => (want - from) / (to - from),
            false => 0.0,
        };
        (at as f32 + t) / Self::SAMPLES as f32
    }
}

/// Roots on the scalp, row by row from the crown down past the shed ring, with each row carrying
/// as many roots as its own measured circumference asks for.
///
/// A root is kept where the hairline says hair grows, with a fine noise added to the threshold
/// so the edge is serrated; a root that misses by less than [`BABY_BAND`] is kept anyway, as a
/// baby hair. The lattice itself is jittered, because rows drawn exactly read as furrows.
fn roots(shape: &Shape, options: GroomOptions, scalp: &Scalp) -> Vec<Root> {
    let rows = options.resolution.max(3);
    let dv = ROOT_SHED / rows as f32;
    let mut roots = Vec::new();
    for i in 0..rows {
        let row = (i as f32 + 0.5) * dv;
        let ring = Ring::at(row, dv, scalp);
        let across = ring.across;
        for j in 0..across {
            // Every other row is offset by half a step, so the rows do not line up into seams.
            let column = (j as f32 + 0.5 * (i % 2) as f32) / across as f32;
            let jitter_u = (noise2(column * 97.0, row * 61.0, 17) - 0.5) * JITTER / across as f32;
            let jitter_v = (noise2(column * 53.0, row * 89.0, 23) - 0.5) * JITTER * dv;
            let u = combed(ring.longitude(column + jitter_u));
            let v = (row + jitter_v).clamp(0.002, 0.995);
            let point = scalp.surface(head_direction(u, v));
            let cover = scalp.cover(point);
            // The hairline's own serration. It is added to the cover rather than to a height,
            // because cover is the only thing either head agrees on.
            let edge = (noise2(u * 173.0, v * 211.0, 29) - 0.5) * 2.0 * HAIRLINE_EDGE;
            let measured = cover + edge;
            if measured >= shape.cover {
                roots.push(Root { u, v, baby: false });
                // The hairline carries a second row, half a cell in and half a cell across.
                //
                // The edge of a head of hair is where the eye goes, and one row of roots along
                // it is one row of clumps with skin between them however wide they are drawn —
                // the bristled arc across the forehead that this pass kept coming back to.
                // Which way "in" is, is asked of the hairline itself rather than assumed,
                // because it is above the roots at the forehead and below them at the nape.
                if measured < shape.cover + HAIRLINE_ROW {
                    let step = dv * 0.5;
                    let cover_at = |v: f32| scalp.cover(scalp.surface(head_direction(u, v)));
                    let inwards =
                        match cover_at((v + step).min(0.995)) < cover_at((v - step).max(0.002)) {
                            true => -step,
                            false => step,
                        };
                    let vv = (v + inwards).clamp(0.002, 0.995);
                    let uu = combed(ring.longitude(column + jitter_u + 0.5 / across as f32));
                    let second = scalp.cover(scalp.surface(head_direction(uu, vv)));
                    if second >= shape.cover - HAIRLINE_EDGE {
                        roots.push(Root {
                            u: uu,
                            v: vv,
                            baby: false,
                        });
                    }
                }
            } else if measured >= shape.cover - BABY_BAND && shape.cover < 1.0 {
                roots.push(Root { u, v, baby: true });
            }
        }
    }
    roots
}

/// Grows a scalp groom: the roots, a strand on each, and the locks that pull their tips
/// together.
fn scalp(groom: &mut Groom, style: Style, options: GroomOptions, scalp: &Scalp) {
    let shape = shape(style, scalp.centre());
    let roots = roots(&shape, options, scalp);
    let points = options.points.max(3);
    let mut strands: Vec<Vec<[f32; 3]>> = roots
        .iter()
        .map(|root| strand(*root, &shape, points, scalp))
        .collect();
    locks(&mut strands, &roots, &shape, scalp);
    for strand in &strands {
        groom.push_strand(strand);
    }
}

/// What tells one strand from the next.
///
/// All of it is value noise of the root's own longitude and latitude, so it is the same strand
/// on every machine and neighbouring roots agree where they should (the cut wanders slowly) and
/// differ where they should (the flyaways are a fine noise, so they are scattered rather than
/// in a patch).
#[derive(Debug, Clone, Copy)]
struct Wisp {
    /// Where this strand's cut line sits against the style's, in metres.
    ragged: f32,
    /// A hair's own idea of which way is out, so a hanging mass is not a curtain in one plane.
    drift: Vec3,
    /// The broad wave: a horizontal direction and where in the wave the strand starts.
    sway: Vec3,
    phase: f32,
    /// 0 for a strand in the mass, 1 for one that has left it.
    flyaway: f32,
    /// What this strand's share of the style's lift is: no two hairs ride at the same height.
    lift: f32,
}

impl Wisp {
    fn of(u: f32, v: f32, shape: &Shape) -> Self {
        // Two scales of cut: a broad one, so a lock ends where its neighbours do, and a fine
        // one, so no two hairs in it end together. A blade of a cut is the single thing that
        // says "polygon" loudest about a head of hair.
        let broad = noise2(u * 7.0, v * 9.0, 41) - 0.5;
        let fine = noise2(u * 131.0, v * 97.0, 3) - 0.5;
        let flyaway = smoothstep(
            1.0 - shape.flyaways * 2.0,
            1.0,
            noise2(u * 233.0, v * 199.0, 7),
        );
        Self {
            ragged: shape.ragged * 2.0 * (0.62 * broad + 0.38 * fine)
                + shape.ragged * 1.6 * flyaway,
            drift: Vec3::new(
                noise2(u * 31.0, v * 17.0, 5) - 0.5,
                0.0,
                noise2(u * 13.0, v * 29.0, 11) - 0.5,
            ) * (0.06 + 0.22 * flyaway),
            sway: Vec3::new(
                noise2(u * 19.0, v * 23.0, 13) - 0.5,
                0.0,
                noise2(u * 29.0, v * 11.0, 19) - 0.5,
            )
            .normalize_or(Vec3::X),
            phase: noise2(u * 41.0, v * 37.0, 31) * std::f32::consts::TAU,
            flyaway,
            lift: 0.78 + 0.44 * noise2(u * 61.0, v * 71.0, 43),
        }
    }
}

/// One scalp strand: off the skin, over the scalp to where it shows, then hanging, then cut.
///
/// The path is built densely and resampled, because neither half has a length known in advance:
/// how far a strand travels over the head depends on where it is rooted and how far it hangs
/// depends on where the cut line is.
fn strand(root: Root, shape: &Shape, points: usize, scalp: &Scalp) -> Vec<[f32; 3]> {
    if root.baby {
        return baby_hair(root, points, scalp);
    }
    let wisp = Wisp::of(root.u, root.v, shape);
    let standoff = standoff(shape, &wisp);
    let mut path = scalp_path(root.u, root.v, shape, &wisp, scalp);
    let hung = path.len();
    hang(&mut path, shape, &wisp, scalp);
    wave(&mut path, hung, shape, &wisp);
    cut(&mut path, shape, &wisp, scalp);
    // Resampling chords the curve the path was sampled from, which on a scalp means chording
    // into the skull; pushing the points it lands on back out leaves the chord itself clear.
    // The root is the one point left on the skin, because that is where hair comes out of.
    resample(&path, points)
        .into_iter()
        .enumerate()
        .map(|(k, p)| match k {
            0 => scalp.outside(Vec3::from(p)).to_array(),
            _ => scalp.outside_by(Vec3::from(p), standoff).to_array(),
        })
        .collect()
}

/// How far off the skin everything but a strand's root is held.
///
/// Three quarters of the style's lift: a strand pressed against the head by the fall, by a
/// gather or by its lock is still riding on the hair beneath it, and a path pushed back out to
/// the skin itself is a path whose children are half inside the skull.
fn standoff(shape: &Shape, wisp: &Wisp) -> f32 {
    CLEARANCE + shape.lift * wisp.lift * 0.75
}

/// The part of a strand that lies over the scalp, from its root to where the head stops holding
/// it up.
///
/// Three things happen at once along it. The **height** rises from the skin to [`Shape::lift`]
/// inside the first fifth, which is the root lift: a strand leaves the scalp at an angle and
/// arcs over rather than lying on the bone. The **longitude** is carried to [`shed_longitude`],
/// so a strand rooted at the front of the hairline goes round the temple rather than over the
/// brow. The **latitude** is let down last, after the other two, so the parting is a line and
/// not a bald strip.
fn scalp_path(u: f32, v: f32, shape: &Shape, wisp: &Wisp, scalp: &Scalp) -> Vec<Vec3> {
    const STEPS: usize = 22;
    let shed = shed_longitude(u);
    let end = SHED.max(v);
    let mut path = Vec::with_capacity(STEPS + 1);
    for i in 0..=STEPS {
        let t = i as f32 / STEPS as f32;
        // The sweep starts a little way along rather than at the root. Carrying a strand
        // sideways from the moment it leaves the scalp bares the parting it was rooted beside,
        // which is what a centre parting two fingers wide looks like.
        let uu = u + (shed - u) * smoothstep(0.10, 0.70, t);
        let vv = v + (end - v) * smoothstep(0.30, 1.0, t);
        let (point, normal) = scalp.at(uu, vv);
        // How much hair is under this one, which is what it rides on: none at the hairline,
        // where there is nothing in front of it, and all of it once it is well onto the scalp.
        let under = smoothstep(0.40, 0.88, scalp.cover(point));
        // The lift itself. It is nearly all spent by a fifth of the way along -- about two
        // centimetres of path -- so the strand's first drawn segment points away from the skin
        // and the disc of children the renderer spreads across that segment lies flat on the
        // scalp instead of standing on edge with half of itself inside the skull.
        let rise = smoothstep(0.0, 0.20, t);
        // Less than half at the hairline, where there is no hair in front of it to ride on,
        // and all of it once the strand is well onto the scalp. Not *nothing* at the hairline:
        // a guide flat against the skin is a guide whose children are half inside the skull,
        // and a hairline drawn that way is a row of separated bristles with forehead between
        // them.
        // A flyaway rides higher — but only where there is hair under it to ride on. One that
        // stood off the hairline instead would be a spike out of the forehead, which is the
        // one place on a head where a hair standing up is read as a fault rather than as hair.
        let height = CLEARANCE
            + shape.lift
                * wisp.lift
                * rise
                * (0.40 + 0.60 * under)
                * (1.0 + 0.9 * wisp.flyaway * under);
        path.push(point + normal * height);
        if let Some(gather) = shape.gather {
            // A gathered style is pulled in towards the tie as it travels, and is at it by the
            // time it leaves the scalp. Pulled round the skull rather than through it: the
            // straight line from a temple to a tie at the back of the head goes inside.
            let pull = smoothstep(0.15, 1.0, t);
            let last = path.len() - 1;
            path[last] = scalp.outside_by(path[last].lerp(gather, pull), standoff(shape, wisp));
        }
    }
    path
}

/// The part of a strand that hangs: on in the direction it left the scalp, turning towards the
/// ground, until it is well past any cut line.
fn hang(path: &mut Vec<Vec3>, shape: &Shape, wisp: &Wisp, scalp: &Scalp) {
    const STEP: f32 = 0.006;
    const STEPS: usize = 84;
    let Some(&last) = path.last() else { return };
    let previous = path[path.len().saturating_sub(2)];
    let mut direction = (last - previous).normalize_or(Vec3::NEG_Y);
    let mut point = last;
    let axis = scalp.centre().with_y(0.0);
    let standoff = standoff(shape, wisp);
    // A flyaway keeps standing off the head instead of being drawn in under the jaw.
    let under = shape.under * (1.0 - 0.85 * wisp.flyaway);
    for _ in 0..STEPS {
        let inwards = (axis - point.with_y(0.0)).normalize_or_zero() * under;
        direction = direction
            .lerp(
                Vec3::NEG_Y + inwards + wisp.drift,
                (shape.fall * STEP / 0.01).min(1.0),
            )
            .normalize_or(Vec3::NEG_Y);
        point += direction * STEP;
        point = scalp.outside_by(point, standoff);
        path.push(point);
    }
}

/// One broad wave over the hanging length, sideways.
///
/// Broad because the renderer resamples every guide to eight points by arc length: a wave whose
/// half-period is shorter than a seventh of the strand is a wave the resampling turns into a
/// straight line, so a curl here would cost the file and show nothing. What this is for is the
/// silhouette — a hanging mass whose every strand is a plumb line reads as a curtain.
fn wave(path: &mut [Vec3], from: usize, shape: &Shape, wisp: &Wisp) {
    if shape.wave <= 0.0 || path.len() <= from + 1 {
        return;
    }
    let hanging = (path.len() - from) as f32;
    for (i, point) in path.iter_mut().enumerate().skip(from) {
        let t = (i - from) as f32 / hanging;
        let swing = (wisp.phase + t * std::f32::consts::TAU * 0.8).sin() - wisp.phase.sin();
        *point += wisp.sway * (shape.wave * (1.0 + 2.0 * wisp.flyaway) * t * swing);
    }
}

/// Cuts the path at the style's cut, moved by this strand's own raggedness.
fn cut(path: &mut Vec<Vec3>, shape: &Shape, wisp: &Wisp, scalp: &Scalp) {
    match shape.cut {
        Cut::Level(level) => {
            let level = scalp.centre().y + level + wisp.ragged;
            if let Some(end) = path.iter().position(|p| p.y <= level) {
                path.truncate((end + 1).max(2));
            }
        }
        Cut::Length(length) => {
            let length = (length + wisp.ragged).max(0.004);
            let mut travelled = 0.0;
            for i in 1..path.len() {
                travelled += path[i].distance(path[i - 1]);
                if travelled >= length {
                    path.truncate(i + 1);
                    break;
                }
            }
        }
    }
}

/// A wisp of the fringe: short, rooted below the hairline proper, leaving along the normal and
/// falling away at once.
///
/// This is what a hairline looks like from a foot away. A groom whose roots stop dead on a
/// contour has an edge a razor could have cut, and the eye reads it as the boundary of a piece
/// of geometry rather than as the place hair runs out.
fn baby_hair(root: Root, points: usize, scalp: &Scalp) -> Vec<[f32; 3]> {
    let (point, normal) = scalp.at(root.u, root.v);
    // Down the skin rather than out of it: the way a hairline frays is along the forehead and
    // the nape, and a wisp that leaves along the normal is a spike seen end on from the front,
    // which is what the first fringe looked like.
    let down = (Vec3::NEG_Y - normal * Vec3::NEG_Y.dot(normal)).normalize_or(Vec3::NEG_Y);
    let sideways = Vec3::new(
        noise2(root.u * 73.0, root.v * 59.0, 47) - 0.5,
        0.0,
        noise2(root.u * 67.0, root.v * 83.0, 53) - 0.5,
    ) * 0.5;
    let length = BABY_LENGTH * (0.45 + 1.0 * noise2(root.u * 101.0, root.v * 79.0, 59));
    let segments = points.max(3) - 1;
    let step = length / segments as f32;
    let mut heading = (down + normal * 0.35 + sideways).normalize_or(down);
    let mut position = point + normal * CLEARANCE;
    let mut strand = vec![position.to_array()];
    for segment in 0..segments {
        let t = (segment as f32 + 0.5) / segments as f32;
        // It leans off the skin as it leaves and settles back against it, which is the little
        // hook a short hair at a hairline has.
        heading = heading
            .lerp(down - normal * 0.25 + sideways, smoothstep(0.0, 0.7, t))
            .normalize_or(down);
        // A wisp arches a couple of millimetres off the skin in the middle, which is enough to
        // keep the children the renderer grows around it out of the head and is what a short
        // hair does anyway.
        let arch = CLEARANCE + BABY_ARCH * (t * std::f32::consts::PI).sin();
        position = scalp.outside_by(position + heading * step, arch);
        strand.push(position.to_array());
    }
    strand
}

/// Pulls each lock's tips together.
///
/// Hair does not hang strand by strand: it dries and sets in hanks, and a hank is what gives a
/// head of hair its silhouette — a few dozen tapering points rather than one even hem. The
/// renderer already clumps *children* onto their guide; this is the clump above that one, and
/// it is the difference between a bob and a bell.
///
/// Sideways only. Pulling the whole point towards the lock's mean would average the lengths
/// too, and the ragged cut each strand was given is the other half of what breaks the hem.
fn locks(strands: &mut [Vec<[f32; 3]>], roots: &[Root], shape: &Shape, scalp: &Scalp) {
    if shape.lock <= 0.0 {
        return;
    }
    let key = |root: &Root| -> (i32, i32) {
        (
            (root.u * LOCK_AROUND).floor() as i32,
            (root.v * LOCK_DOWN).floor() as i32,
        )
    };
    let mut sums: BTreeMap<(i32, i32), (Vec<Vec3>, f32)> = BTreeMap::new();
    for (strand, root) in strands.iter().zip(roots) {
        if root.baby {
            continue;
        }
        let entry = sums
            .entry(key(root))
            .or_insert_with(|| (vec![Vec3::ZERO; strand.len()], 0.0));
        if entry.0.len() != strand.len() {
            continue;
        }
        for (slot, point) in entry.0.iter_mut().zip(strand) {
            *slot += Vec3::from(*point);
        }
        entry.1 += 1.0;
    }
    for (strand, root) in strands.iter_mut().zip(roots) {
        if root.baby {
            continue;
        }
        let Some((sum, count)) = sums.get(&key(root)) else {
            continue;
        };
        if *count < 2.0 || sum.len() != strand.len() {
            continue;
        }
        let last = (strand.len() - 1).max(1) as f32;
        for (k, point) in strand.iter_mut().enumerate().skip(1) {
            let t = k as f32 / last;
            let pull = shape.lock * t * t * t.sqrt();
            let mean = sum[k] / *count;
            let here = Vec3::from(*point);
            let pulled = Vec3::new(
                here.x + (mean.x - here.x) * pull,
                here.y,
                here.z + (mean.z - here.z) * pull,
            );
            *point = scalp
                .outside_by(pulled, CLEARANCE + shape.lift * 0.75)
                .to_array();
        }
    }
}

/// Resamples a polyline to `points` points spaced evenly along its length.
fn resample(path: &[Vec3], points: usize) -> Vec<[f32; 3]> {
    let lengths: Vec<f32> = path
        .windows(2)
        .scan(0.0, |total, pair| {
            *total += pair[1].distance(pair[0]);
            Some(*total)
        })
        .collect();
    let total = lengths.last().copied().unwrap_or(0.0);
    if total <= 1e-6 {
        return vec![path[0].to_array(); points.max(2)];
    }
    (0..points)
        .map(|i| {
            let want = total * i as f32 / (points - 1) as f32;
            let segment = lengths.partition_point(|&l| l < want).min(path.len() - 2);
            let (from, to) = (
                if segment == 0 {
                    0.0
                } else {
                    lengths[segment - 1]
                },
                lengths[segment],
            );
            let t = match to > from {
                true => (want - from) / (to - from),
                false => 0.0,
            };
            path[segment].lerp(path[segment + 1], t).to_array()
        })
        .collect()
}

/// The longitude a strand leaves the scalp at: its own at the back and the sides, and one of the
/// two temples at the front.
///
/// The face runs from about longitude 0.60 to 0.90, with 0.75 straight down the nose. A strand
/// rooted over it is carried to 0.50 or 1.00 — the widest part of the skull, beside the ear —
/// depending on which side of the parting its root is. Nothing crosses the parting, which is
/// what makes it one.
fn shed_longitude(u: f32) -> f32 {
    let off_the_nose = off_the_nose(u);
    let front = smoothstep(0.30, 0.12, off_the_nose.abs());
    let side = match off_the_nose < PARTING {
        true => -0.25,
        false => 0.25,
    };
    u + front * (0.75 + side - u)
}

/// How far round the head a longitude is from the face's own, in `[-0.5, 0.5)`.
fn off_the_nose(u: f32) -> f32 {
    let mut off = u - 0.75;
    if off > 0.5 {
        off -= 1.0;
    }
    if off < -0.5 {
        off += 1.0;
    }
    off
}

/// A longitude with the rows either side of the parting combed towards it.
///
/// Nothing but this decides how wide the parting is. The lattice knows the head and not the
/// style, so the two rows the parting falls between are a whole cell apart wherever it happens
/// to land; squeezing them in leaves the roots dense right up to a line a few millimetres wide,
/// which is what a parting is and what the pale stripe down the middle of the last groom was
/// not.
fn combed(u: f32) -> f32 {
    let off = off_the_nose(u);
    let beside = off - PARTING;
    let squeeze = PARTING_SQUEEZE * smoothstep(PARTING_REACH, 0.0, beside.abs());
    u - beside * squeeze
}

/// A strand that grows straight out and turns towards the ground: a brow hair or a lash, which
/// are short enough that nothing else is worth saying about their path.
fn bristle(root: Vec3, direction: Vec3, shape: &Shape, points: usize) -> Vec<[f32; 3]> {
    let length = match shape.cut {
        Cut::Length(length) => length,
        Cut::Level(_) => 0.012,
    };
    let segments = points.max(2) - 1;
    let step = length / segments as f32;
    let mut position = root + direction * CLEARANCE;
    let mut strand = vec![position.to_array()];
    for segment in 0..segments {
        let t = (segment as f32 + 0.5) / segments as f32;
        let fall = smoothstep(0.0, shape.fall, t);
        let heading = direction.lerp(Vec3::NEG_Y, fall).normalize_or(Vec3::NEG_Y);
        position += heading * step;
        strand.push(position.to_array());
    }
    strand
}

/// Two arcs over the eyes, each strand short and swept outward.
fn brows(groom: &mut Groom, options: GroomOptions) {
    let across = options.resolution.max(4) * 6;
    for left in [true, false] {
        let side = if left { -1.0f32 } else { 1.0 };
        for i in 0..across {
            let t = i as f32 / (across - 1) as f32;
            // From the inner end of the brow to the outer, rising and then falling.
            let x = side * (0.012 + 0.042 * t);
            let y = 0.0255 + 0.0075 * (t * std::f32::consts::PI).sin() - 0.010 * t * t;
            let root = figure::face_point(x.abs(), y);
            let root = Vec3::new(root.x.copysign(side), root.y, root.z);
            let outward = Vec3::new(side * 0.55, -0.12, -0.82).normalize();
            let shape = shape(Style::Brows, figure::HEAD_CENTRE);
            groom.push_strand(&bristle(root, outward, &shape, 3));
        }
    }
}

/// A row of lashes along each upper lid's margin, curving up and out.
fn lashes(groom: &mut Groom, options: GroomOptions) {
    let across = options.resolution.max(4) * 6;
    for left in [true, false] {
        for i in 0..across {
            // Only the front of the eye, between the two corners, carries lashes.
            let t = i as f32 / (across - 1) as f32;
            let angle = std::f32::consts::PI * (1.06 + 0.88 * t);
            let root = figure::lash_root(left, angle);
            let out = (root - (figure::HEAD_CENTRE + eye_of(left))).normalize_or(Vec3::NEG_Z);
            let direction = (out + Vec3::new(0.0, 0.55, -0.35)).normalize();
            let shape = shape(Style::Lashes, figure::HEAD_CENTRE);
            groom.push_strand(&bristle(root, direction, &shape, 3));
        }
    }
}

fn eye_of(left: bool) -> Vec3 {
    if left {
        figure::EYE
    } else {
        figure::mirror(figure::EYE)
    }
}

/// Re-roots a groom onto a morphed body.
///
/// Every strand moves rigidly by the displacement of its **root**, found by binding the root to
/// the surface it grew on. Moving each point by its own nearest vertex would stretch a
/// ponytail towards whatever part of the head happened to be closest to its tip; moving the
/// whole strand by its root keeps the cut and puts it where the head now is.
pub fn refit(groom: &mut Groom, before: &[[f32; 3]], after: &[[f32; 3]]) {
    if groom.strand_count() == 0 {
        return;
    }
    let roots: Vec<Vec3> = (0..groom.strand_count())
        .map(|strand| Vec3::from(groom.strand(strand)[0]))
        .collect();
    let binding = proxy::bind(&roots, before);
    let deltas = proxy::displacement(&binding, before, after);
    let spans: Vec<(usize, usize)> = (0..groom.strand_count())
        .map(|strand| {
            let first = groom.first_point[strand] as usize;
            let end = groom
                .first_point
                .get(strand + 1)
                .map_or(groom.positions.len(), |&next| next as usize);
            (first, end)
        })
        .collect();
    for (&(first, end), delta) in spans.iter().zip(&deltas) {
        for point in &mut groom.positions[first..end] {
            for k in 0..3 {
                point[k] += delta[k];
            }
        }
    }
}

/// Every groom of the library, in the order the pack writes them.
pub fn library(options: GroomOptions) -> Vec<Groom> {
    library_on(options, &Scalp::Figure)
}

/// The same, on a head that arrived as a mesh: the four scalp styles only, since brows and
/// lashes come with such a head as geometry rather than as strands.
pub fn library_on(options: GroomOptions, scalp: &Scalp) -> Vec<Groom> {
    STYLES
        .iter()
        .filter(|(_, style)| matches!(scalp, Scalp::Figure) || swings(*style))
        .map(|&(name, style)| generate_on(name, style, options, scalp))
        .collect()
}

/// The two grooms a character always wears, whatever its recipe says about the hair on its
/// head.
pub const ALWAYS: [&str; 2] = ["brows", "lashes"];

/// The joint a groom rides on. Everything the library grows is on the head.
pub fn joint_of(_style: Style) -> &'static str {
    "head"
}

/// Whether a groom of this style is hair that moves.
///
/// Brows and lashes are grooms like any other and are the two that must not swing: a hundred
/// strands a centimetre long, pinned to the skin, read as an insect if they do. The engine
/// works this out from the groom's file name where the character file says nothing; a bake
/// knows which style it is writing, so it writes the answer down instead of leaving it to a
/// name that a renamed file would change the meaning of.
pub fn swings(style: Style) -> bool {
    !matches!(style, Style::Brows | Style::Lashes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ackhair;

    /// Every scalp style at the density the pack ships, because a coarse lattice can miss the
    /// one root whose strand goes somewhere it should not.
    fn scalp_grooms() -> Vec<(&'static str, Groom)> {
        STYLES
            .iter()
            .filter(|(_, style)| !matches!(style, Style::Brows | Style::Lashes))
            .map(|&(name, style)| (name, generate(name, style, GroomOptions::default())))
            .collect()
    }

    #[test]
    fn every_style_grows_strands_that_start_on_the_head_and_hang_below_their_roots() {
        let options = GroomOptions::coarse();
        for (name, style) in STYLES {
            let groom = generate(name, style, options);
            assert!(groom.strand_count() > 0, "{name} grew nothing");
            for strand in 0..groom.strand_count() {
                let points = groom.strand(strand);
                assert!(points.len() >= 2, "{name}: a strand of one point");
                let root = Vec3::from(points[0]);
                assert!(
                    root.distance(figure::HEAD_CENTRE) < 0.20,
                    "{name}: a root at {root:?} is not on the head"
                );
                for point in points {
                    assert!(point.iter().all(|c| c.is_finite()), "{name}: {point:?}");
                }
            }
            // The library is what it says it is: what comes out encodes and reads back.
            let bytes = ackhair::encode(&groom);
            assert_eq!(ackhair::decode(&bytes, name).unwrap(), groom);
        }
    }

    #[test]
    fn long_hair_reaches_further_down_than_short_hair() {
        let options = GroomOptions::coarse();
        let lowest = |style| {
            generate("g", style, options)
                .positions
                .iter()
                .map(|p| p[1])
                .fold(f32::MAX, f32::min)
        };
        assert!(lowest(Style::LongStraight) < lowest(Style::Bob));
        assert!(lowest(Style::Bob) < lowest(Style::ShortCrop));
    }

    /// The fault the library was rewritten for: a groom whose strands hang over the face.
    ///
    /// The face is taken from the figure's own landmarks rather than written down here —
    /// [`figure::face_point`] is where the skin is at a height and a width, and
    /// [`figure::scalp_cover`] is the hairline — so a change to the sculpt moves the region this
    /// checks and not the answer.
    ///
    /// The one thing forgiven is a **baby hair**: the fringe the hairline frays into is rooted
    /// below the hairline on purpose and falls a centimetre further, and a hairline that stops
    /// dead on a contour is the thing the fringe was added to stop looking like. A wisp is
    /// recognised by being one — rooted under the hairline and shorter than
    /// [`BABY_LENGTH`] — rather than by where it ends up, so a strand that merely happens to
    /// be short does not get a licence to cross the face. A fringe over the eyes is a strand of
    /// the groom, is twenty times as long, and is still caught.
    #[test]
    fn no_scalp_strand_passes_in_front_of_the_face_below_the_hairline() {
        for (name, groom) in scalp_grooms() {
            let shape = shape(
                style(name).expect("a style of the library"),
                figure::HEAD_CENTRE,
            );
            for index in 0..groom.strand_count() {
                let points = groom.strand(index);
                if is_fringe(points, &shape) {
                    continue;
                }
                for point in points {
                    let p = Vec3::from(*point);
                    let q = p - figure::HEAD_CENTRE;
                    // The face proper: as wide as the sculpt's own flattened plane, from the
                    // chin up.
                    if q.x.abs() > 0.050 || q.y < -0.112 {
                        continue;
                    }
                    // Above the hairline is scalp, and hair belongs on it. The cover is asked
                    // of the scalp *under* the point rather than of the point itself, because
                    // a point held a centimetre off the forehead by the root lift is a point
                    // a centimetre further forward, and the hairline runs higher the further
                    // forward you ask: measured where it floats, hair sitting on the hairline
                    // reads as hair below it.
                    let under = head_surface((p - figure::HEAD_CENTRE).normalize_or(Vec3::Y));
                    let cover = scalp_cover(under);
                    if cover >= 0.5 {
                        continue;
                    }
                    // In the last few millimetres of the hairline, hair is allowed to stand
                    // off the forehead by the body it has: that is the root lift, it is what
                    // keeps a groom's children out of the skull, and a hairline pressed flat
                    // to the bone is the bristled edge this pass was for. Below the hairline
                    // proper there is no such allowance, so a strand over a brow or an eye —
                    // four centimetres further down, where the cover is nothing — is caught as
                    // it always was.
                    let body = match cover >= 0.5 - BABY_BAND {
                        true => shape.lift * 1.3 + CLEARANCE * 2.0,
                        false => 0.0,
                    };
                    let skin = figure::face_point(q.x, q.y).z - figure::HEAD_CENTRE.z;
                    assert!(
                        q.z > skin + 0.002 - body,
                        "{name}: a strand point at {q:?} is in front of the skin, which is at \
                         z = {skin:.4} for that height and width, with {body:.4} m of body \
                         allowed at a cover of {cover:.3}"
                    );
                }
            }
        }
    }

    /// Every root is where the hairline says hair grows, give or take the serration the
    /// hairline is drawn with and the fringe of baby hairs below it — and the fringe is a
    /// fringe rather than the groom.
    #[test]
    fn every_scalp_root_lies_where_the_hairline_says_hair_grows() {
        for (name, groom) in scalp_grooms() {
            let shape = shape(
                style(name).expect("a style of the library"),
                figure::HEAD_CENTRE,
            );
            let floor = shape.cover - HAIRLINE_EDGE - BABY_BAND;
            let mut fringe = 0usize;
            for index in 0..groom.strand_count() {
                let root = Vec3::from(groom.strand(index)[0]);
                let cover = scalp_cover(root);
                assert!(
                    cover >= floor,
                    "{name}: a root at {:?} has {cover} cover, under the {floor} a baby hair \
                     at the very edge of the hairline would have",
                    root - figure::HEAD_CENTRE,
                );
                if cover < shape.cover - HAIRLINE_EDGE {
                    fringe += 1;
                }
            }
            assert!(
                fringe * 4 < groom.strand_count(),
                "{name}: {fringe} of {} strands are below the hairline, which is a fringe that \
                 has become the groom",
                groom.strand_count()
            );
        }
    }

    /// The head's narrowest horizontal half-width at a height, by sampling the sculpt: how far
    /// from the head's centre line a point has to be not to be inside it.
    fn inscribed(heights: usize) -> (Vec<f32>, f32, f32) {
        let (low, high) = (
            head_surface(Vec3::NEG_Y).y - figure::HEAD_CENTRE.y,
            head_surface(Vec3::Y).y - figure::HEAD_CENTRE.y,
        );
        let mut least = vec![f32::MAX; heights];
        for i in 0..=192 {
            let u = i as f32 / 192.0;
            for j in 0..=192 {
                let v = j as f32 / 192.0;
                let q = head_surface(head_direction(u, v)) - figure::HEAD_CENTRE;
                let bin = ((q.y - low) / (high - low) * heights as f32) as usize;
                let Some(slot) = least.get_mut(bin.min(heights - 1)) else {
                    continue;
                };
                *slot = slot.min(q.with_y(0.0).length());
            }
        }
        (least, low, high)
    }

    #[test]
    fn no_scalp_strand_passes_through_the_head() {
        const HEIGHTS: usize = 48;
        let (least, low, high) = inscribed(HEIGHTS);
        for (name, groom) in scalp_grooms() {
            for point in &groom.positions {
                let q = Vec3::from(*point) - figure::HEAD_CENTRE;
                if q.y <= low || q.y >= high {
                    continue;
                }
                let bin = ((q.y - low) / (high - low) * HEIGHTS as f32) as usize;
                let radius = least[bin.min(HEIGHTS - 1)];
                assert!(
                    q.with_y(0.0).length() >= radius - 0.004,
                    "{name}: a strand point at {q:?} is {:.4} m from the head's centre line, \
                     inside the {radius:.4} m the skull fills at that height",
                    q.with_y(0.0).length()
                );
            }
        }
    }

    /// How long a strand is.
    fn length(points: &[[f32; 3]]) -> f32 {
        points
            .windows(2)
            .map(|pair| Vec3::from(pair[0]).distance(Vec3::from(pair[1])))
            .sum()
    }

    /// Whether a strand is one of the fringe's wisps rather than a strand of the groom.
    ///
    /// Short, and rooted where the hairline runs out. The hairline is serrated by
    /// [`HAIRLINE_EDGE`], so a wisp's own cover can be anywhere below the style's threshold
    /// plus that; what tells it apart from a strand of the groom is the length. The bound is
    /// its straight length plus the arch it takes on the way, and it is still under a third of
    /// the shortest a strand of the shortest style is ever cut to.
    fn is_fringe(points: &[[f32; 3]], shape: &Shape) -> bool {
        scalp_cover(Vec3::from(points[0])) < shape.cover + HAIRLINE_EDGE
            && length(points) <= BABY_LENGTH + 2.0 * BABY_ARCH + CLEARANCE
    }

    /// The point `want` metres along a strand, by arc length.
    fn along(points: &[[f32; 3]], want: f32) -> Vec3 {
        let points: Vec<Vec3> = points.iter().map(|p| Vec3::from(*p)).collect();
        let mut travelled = 0.0;
        for pair in points.windows(2) {
            let step = pair[0].distance(pair[1]);
            if travelled + step >= want {
                let t = match step > 0.0 {
                    true => (want - travelled) / step,
                    false => 0.0,
                };
                return pair[0].lerp(pair[1], t);
            }
            travelled += step;
        }
        *points.last().unwrap_or(&Vec3::ZERO)
    }

    /// How far a child of a guide reaches from it: `ackee_render::hair` spreads them over a
    /// disc of half the mean spacing between neighbouring roots, and the library's lattice is
    /// about nine millimetres across.
    const CHILD_REACH: f32 = 0.0045;

    /// The root lift is what the pass was for, and it is the one thing a picture would show and
    /// a test would otherwise not.
    ///
    /// The renderer spreads a guide's children over a disc across the guide's own direction, and
    /// where a guide lies *on* the scalp that disc stands on edge with half of itself inside the
    /// skull: half the head of hair is never drawn and the skin shows between what is left.
    /// Tilting the guide up does not fix it — a disc across a direction only ten degrees off the
    /// surface still reaches a whole radius into the bone. **Height** fixes it, and that is what
    /// this measures: a guide at every point the renderer draws, bar the root it grows out of,
    /// stands off the skin by more than a child reaches from it.
    #[test]
    fn a_strand_rides_far_enough_above_the_scalp_to_carry_its_children_clear_of_it() {
        for (name, groom) in scalp_grooms() {
            let shape = shape(
                style(name).expect("a style of the library"),
                figure::HEAD_CENTRE,
            );
            let mut clear = 0usize;
            let mut counted = 0usize;
            for index in 0..groom.strand_count() {
                let points = groom.strand(index);
                // The fringe lies against the skin on purpose; it is not part of this.
                if is_fringe(points, &shape) {
                    continue;
                }
                counted += 1;
                let above = |p: Vec3| {
                    let direction = (p - figure::HEAD_CENTRE).normalize_or(Vec3::Y);
                    (p - figure::HEAD_CENTRE).length()
                        - (head_surface(direction) - figure::HEAD_CENTRE).length()
                };
                // The eight points the renderer resamples a guide to, evenly by arc length.
                let total: f32 = points
                    .windows(2)
                    .map(|pair| Vec3::from(pair[0]).distance(Vec3::from(pair[1])))
                    .sum();
                if (1..8)
                    .map(|k| along(points, total * k as f32 / 7.0))
                    .all(|point| above(point) > CHILD_REACH)
                {
                    clear += 1;
                }
            }
            assert!(counted > 100, "{name}: only {counted} strands to measure");
            assert!(
                clear * 100 > counted * 85,
                "{name}: only {clear} of {counted} strands carry their children clear of the \
                 skin at every point the renderer draws"
            );
        }
    }

    #[test]
    fn a_groom_moves_with_the_scalp_it_was_grown_on() {
        let mut groom = generate("bob", Style::Bob, GroomOptions::coarse());
        let figure = figure::build(crate::figure::Detail::coarse());
        let before: Vec<[f32; 3]> = figure.head.positions.iter().map(Vec3::to_array).collect();
        let after: Vec<[f32; 3]> = before.iter().map(|p| [p[0], p[1] + 0.05, p[2]]).collect();
        let was = groom.positions.clone();
        refit(&mut groom, &before, &after);
        for (moved, original) in groom.positions.iter().zip(&was) {
            assert!((moved[1] - original[1] - 0.05).abs() < 1e-4);
            assert_eq!(moved[0], original[0]);
        }
    }

    /// The skin baker's question is answered by the same hairline the roots are grown along.
    #[test]
    fn the_scalp_coverage_the_skin_is_darkened_by_is_the_hairline_the_hair_grows_on() {
        let crown = head_surface(Vec3::Y);
        let chin = figure::HEAD_CENTRE + Vec3::new(0.0, -0.105, -0.060);
        assert!(scalp_coverage(crown.to_array()) > 0.95, "the crown is hair");
        assert!(scalp_coverage(chin.to_array()) < 0.05, "the chin is not");
        let groom = generate("bob", Style::Bob, GroomOptions::default());
        let shape = shape(Style::Bob, figure::HEAD_CENTRE);
        let roots = (0..groom.strand_count())
            .map(|index| scalp_coverage(groom.strand(index)[0]))
            .filter(|cover| *cover >= shape.cover)
            .count();
        assert!(
            roots * 4 > groom.strand_count() * 3,
            "{roots} of {} roots are where the coverage says hair is",
            groom.strand_count()
        );
    }
}
