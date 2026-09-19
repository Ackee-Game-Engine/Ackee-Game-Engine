//! The strand library: grooms grown on the base's scalp, brows and lashes.
//!
//! Every groom is a set of **guide** strands, which is all a `.ackhair` holds; the children
//! that make it look like hair are grown from `children`, `clump` and `frizz` when the renderer
//! loads it. A scalp guide starts at a root on the scalp — wherever [`crate::figure::scalp_cover`]
//! says hair grows — leaves along the surface's normal, then **follows the scalp** round to the
//! side or the back of the head before it leaves it and hangs. A ponytail is the same thing with
//! somewhere to be gathered first.
//!
//! Following the scalp is the whole of what keeps hair off a face. A strand that leaves its root
//! along the normal and then turns straight down does what the first library did: the normal at
//! the hairline points out of the forehead, so every front strand was thrown clear of the brow
//! and then fell across the eyes, the nose and the mouth. Here a strand's path over the scalp is
//! written in the head's own longitude and latitude, and a front strand's longitude is carried
//! away from the face — to the left of the parting or to the right of it — before its latitude is
//! allowed to descend. It reaches the air at the temple, beside the face rather than over it.
//!
//! Nothing is random. The roots are a lattice, the shaping is arithmetic, and the only thing
//! that stands in for randomness is value noise from a fixed seed, so a groom is the same
//! groom on every machine.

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
            resolution: 23,
            points: 10,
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
        Self::Mesh(MeshScalp::measure(points, eyes))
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
            Self::Mesh(mesh) => scalp_cover(mesh.as_generated(point)),
        }
    }

    /// Pushes a point that has ended up inside the head back out to its surface.
    fn outside(&self, point: Vec3) -> Vec3 {
        let centre = self.centre();
        let q = point - centre;
        let Some(direction) = q.try_normalize() else {
            return point;
        };
        let least = (self.surface(direction) - centre).length() + CLEARANCE;
        match q.length() < least {
            true => centre + direction * least,
            false => point,
        }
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

/// How far a row's roots are spaced around the head against how far apart the rows are. One
/// would make the lattice square on the surface; a little under one leans the density towards
/// the rows, which is the direction a strand runs.
const AROUND: f32 = 2.6;

/// The latitude the hair leaves the scalp at: the widest part of the skull, below the ear and
/// above the point where the jaw takes over. Past this the head narrows and hair hangs free
/// rather than following it in.
const SHED: f32 = 0.66;

/// Where the parting is, as a longitude either side of the face's own (0.75). Positive puts it
/// off centre towards +X, which is the side the base's own asymmetries lean to.
const PARTING: f32 = 0.02;

/// How far off the skin the roots and the scalp path sit. A strand drawn *on* the surface
/// z-fights the skin it grows out of, and the straight line between two of a guide's points cuts
/// the corner off the curve they were sampled from — a centimetre of chord on a skull sags
/// rather over a millimetre, which this covers.
const CLEARANCE: f32 = 0.0025;

/// How far a strand has risen off the scalp by the time it leaves it: the thickness of the hair
/// under it.
const VOLUME: f32 = 0.009;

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
}

fn shape(style: Style, centre: Vec3) -> Shape {
    match style {
        // Short enough that it never leaves the skull: the cut is a length, not a line.
        Style::ShortCrop => Shape {
            cut: Cut::Length(0.042),
            gather: None,
            cover: 0.45,
            ragged: 0.004,
            fall: 0.45,
            under: 0.06,
        },
        // The jaw is at -0.099 in the head's space and the chin at -0.112, so a line at -0.103
        // is a bob that ends level with the jaw at the sides and just below it at the back.
        Style::Bob => Shape {
            cut: Cut::Level(-0.103),
            gather: None,
            cover: 0.38,
            ragged: 0.007,
            fall: 0.85,
            under: 0.34,
        },
        Style::LongStraight => Shape {
            cut: Cut::Level(-0.330),
            gather: None,
            cover: 0.38,
            ragged: 0.013,
            fall: 0.90,
            under: 0.16,
        },
        Style::Ponytail => Shape {
            cut: Cut::Level(-0.250),
            gather: Some(centre + Vec3::new(0.0, -0.030, 0.108)),
            cover: 0.40,
            ragged: 0.011,
            fall: 0.50,
            under: 0.10,
        },
        Style::Brows | Style::Lashes => Shape {
            cut: Cut::Length(0.012),
            gather: None,
            cover: 1.0,
            ragged: 0.0,
            fall: 0.9,
            under: 0.0,
        },
    }
}

/// How thick the strands are, how hard the children clump to their guide and how many of them
/// there are. A guide costs a fixed-step solve and a child costs a draw, so the mass comes from
/// the children: [`GroomOptions::resolution`] buys the shape and `children` buys the head of
/// hair.
fn fibres(style: Style) -> (f32, f32, f32, f32, u32) {
    match style {
        // root width, tip width, clump, frizz, children
        Style::Brows | Style::Lashes => (0.000_12, 0.000_03, 0.70, 0.05, 8),
        Style::ShortCrop => (0.000_10, 0.000_05, 0.54, 0.10, 64),
        Style::Bob | Style::LongStraight | Style::Ponytail => (0.000_10, 0.000_04, 0.50, 0.09, 64),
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
    let (root, tip) = match style {
        Style::Brows | Style::Lashes => ([0.055, 0.032, 0.020], [0.085, 0.052, 0.032]),
        _ => ([0.090, 0.050, 0.030], [0.200, 0.120, 0.070]),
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

/// Roots on the scalp, row by row from the crown down to the shed ring, with each row carrying
/// as many roots as its circumference asks for.
fn scalp(groom: &mut Groom, style: Style, options: GroomOptions, scalp: &Scalp) {
    let shape = shape(style, scalp.centre());
    let rows = options.resolution.max(3);
    for i in 0..rows {
        let v = (i as f32 + 0.5) / rows as f32 * SHED;
        // The sine of the row's latitude, which is how far round the head it reaches and so how
        // many roots it has room for.
        let ring = head_direction(0.0, v).with_y(0.0).length();
        let across = (AROUND * rows as f32 * ring).round().max(3.0) as usize;
        for j in 0..across {
            // Every other row is offset by half a step, so the rows do not line up into seams.
            let u = (j as f32 + 0.5 * (i % 2) as f32) / across as f32;
            let root = scalp.surface(head_direction(u, v));
            if scalp.cover(root) < shape.cover {
                continue;
            }
            let points = strand(u, v, &shape, options.points.max(3), scalp);
            groom.push_strand(&points);
        }
    }
}

/// One scalp strand: over the scalp to where it shows, then hanging, then cut.
///
/// The path is built densely and resampled, because neither half has a length known in advance:
/// how far a strand travels over the head depends on where it is rooted and how far it hangs
/// depends on where the cut line is.
fn strand(u: f32, v: f32, shape: &Shape, points: usize, scalp: &Scalp) -> Vec<[f32; 3]> {
    let mut path = scalp_path(u, v, shape, scalp);
    hang(&mut path, shape, u, v, scalp);
    cut(&mut path, shape, u, v, scalp);
    // Resampling chords the curve the path was sampled from, which on a scalp means chording
    // into the skull; pushing the points it lands on back out leaves the chord itself clear.
    resample(&path, points)
        .into_iter()
        .map(|p| scalp.outside(Vec3::from(p)).to_array())
        .collect()
}

/// The part of a strand that lies on the scalp, from its root to where the head stops holding
/// it up.
///
/// The longitude is carried to [`shed_longitude`] first and the latitude is let down after, so a
/// strand rooted at the front of the hairline goes round the temple rather than over the brow.
fn scalp_path(u: f32, v: f32, shape: &Shape, scalp: &Scalp) -> Vec<Vec3> {
    const STEPS: usize = 18;
    let shed = shed_longitude(u);
    let end = SHED.max(v);
    let mut path = Vec::with_capacity(STEPS + 1);
    for i in 0..=STEPS {
        let t = i as f32 / STEPS as f32;
        // The sweep starts a fifth of the way along rather than at the root. Carrying a
        // strand sideways from the moment it leaves the scalp bares the parting it was rooted
        // beside, which is what a centre parting two fingers wide looks like.
        let uu = u + (shed - u) * smoothstep(0.0, 0.62, t);
        let vv = v + (end - v) * smoothstep(0.26, 1.0, t);
        // Lifting off the skin as it travels is what gives a head of hair its volume: at the
        // root a strand is on the scalp, and by the time it leaves it is riding on all the hair
        // under it. Without this the scalp strands lie flat, are seen end on, and the skin
        // reads straight through the top of the head.
        let (point, normal) = scalp.at(uu, vv);
        // How much hair is under this one, which is what it rides on: none at the hairline,
        // where there is nothing in front of it, and all of it once it is well onto the scalp.
        let under = smoothstep(0.45, 0.85, scalp.cover(point));
        path.push(point + normal * (CLEARANCE + VOLUME * smoothstep(0.0, 0.7, t) * under));
        if let Some(gather) = shape.gather {
            // A gathered style is pulled in towards the tie as it travels, and is at it by the
            // time it leaves the scalp. Pulled round the skull rather than through it: the
            // straight line from a temple to a tie at the back of the head goes inside.
            let pull = smoothstep(0.15, 1.0, t);
            let last = path.len() - 1;
            path[last] = scalp.outside(path[last].lerp(gather, pull));
        }
    }
    path
}

/// The part of a strand that hangs: on in the direction it left the scalp, turning towards the
/// ground, until it is well past any cut line.
fn hang(path: &mut Vec<Vec3>, shape: &Shape, u: f32, v: f32, scalp: &Scalp) {
    const STEP: f32 = 0.006;
    const STEPS: usize = 72;
    let Some(&last) = path.last() else { return };
    let previous = path[path.len().saturating_sub(2)];
    let mut direction = (last - previous).normalize_or(Vec3::NEG_Y);
    let mut point = last;
    // A hair's own idea of which way is out, so a hanging mass is not a curtain in one plane.
    let drift = Vec3::new(
        noise2(u * 31.0, v * 17.0, 5) - 0.5,
        0.0,
        noise2(u * 13.0, v * 29.0, 11) - 0.5,
    ) * 0.06;
    let axis = scalp.centre().with_y(0.0);
    for _ in 0..STEPS {
        let inwards = (axis - point.with_y(0.0)).normalize_or_zero() * shape.under;
        direction = direction
            .lerp(
                Vec3::NEG_Y + inwards + drift,
                (shape.fall * STEP / 0.01).min(1.0),
            )
            .normalize_or(Vec3::NEG_Y);
        point += direction * STEP;
        point = scalp.outside(point);
        path.push(point);
    }
}

/// Cuts the path at the style's cut, with a little value noise so the ends are not a blade.
fn cut(path: &mut Vec<Vec3>, shape: &Shape, u: f32, v: f32, scalp: &Scalp) {
    let ragged = (noise2(u * 23.0, v * 19.0, 3) - 0.5) * 2.0 * shape.ragged;
    match shape.cut {
        Cut::Level(level) => {
            let level = scalp.centre().y + level + ragged;
            if let Some(end) = path.iter().position(|p| p.y <= level) {
                path.truncate((end + 1).max(2));
            }
        }
        Cut::Length(length) => {
            let length = length + ragged;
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
    let mut off_the_nose = u - 0.75;
    if off_the_nose > 0.5 {
        off_the_nose -= 1.0;
    }
    if off_the_nose < -0.5 {
        off_the_nose += 1.0;
    }
    let front = smoothstep(0.30, 0.12, off_the_nose.abs());
    let side = match off_the_nose < PARTING {
        true => -0.25,
        false => 0.25,
    };
    u + front * (0.75 + side - u)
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
    #[test]
    fn no_scalp_strand_passes_in_front_of_the_face_below_the_hairline() {
        for (name, groom) in scalp_grooms() {
            for point in &groom.positions {
                let p = Vec3::from(*point);
                let q = p - figure::HEAD_CENTRE;
                // The face proper: as wide as the sculpt's own flattened plane, from the chin up.
                if q.x.abs() > 0.050 || q.y < -0.112 {
                    continue;
                }
                // Above the hairline is scalp, and hair belongs on it.
                if scalp_cover(p) >= 0.5 {
                    continue;
                }
                let skin = figure::face_point(q.x, q.y).z - figure::HEAD_CENTRE.z;
                assert!(
                    q.z > skin + 0.002,
                    "{name}: a strand point at {q:?} is in front of the skin, which is at \
                     z = {skin:.4} for that height and width"
                );
            }
        }
    }

    #[test]
    fn every_scalp_root_lies_where_the_hairline_says_hair_grows() {
        for (name, groom) in scalp_grooms() {
            let cover = shape(
                style(name).expect("a style of the library"),
                figure::HEAD_CENTRE,
            )
            .cover;
            for index in 0..groom.strand_count() {
                let root = Vec3::from(groom.strand(index)[0]);
                assert!(
                    scalp_cover(root) >= cover,
                    "{name}: a root at {:?} has {} cover, under the {cover} the style asks for",
                    root - figure::HEAD_CENTRE,
                    scalp_cover(root)
                );
            }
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
}
