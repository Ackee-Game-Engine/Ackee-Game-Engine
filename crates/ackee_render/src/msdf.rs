//! Multi-channel signed distance fields for glyphs (Phase 70c), generated in pure Rust.
//!
//! A coverage atlas (`ui.rs`) rasterizes each glyph at the pixel size it is drawn, so text
//! scaled up on a world canvas or zoomed is soft and blocky. A distance field stores, for each
//! texel, how far it is from the glyph's edge, so the edge can be found again at any scale with
//! one texture fetch; storing it in three channels, each the distance to a different set of the
//! outline's edges, keeps corners sharp where a single field would round them (Chlumsky's
//! *Shape Decomposition for Multi-channel Distance Fields*, 2015, which `msdfgen` implements).
//!
//! This is a port of the parts of that method a UI needs, written for the engine rather than
//! taken from a crate: the pure-Rust ports checked (`fdsm`, `msdfgen`'s bindings) bring
//! `nalgebra` and `image` or C++ with them. Here:
//!
//! - **Edges** come from the font's outline (`ttf-parser`, through rustybuzz), split at the
//!   contour's **corners** (where the direction turns by more than about 172 degrees' worth
//!   of cross product, msdfgen's threshold of 3 radians) and **coloured** as msdfgen's simple
//!   colouring does: edges between two corners share a colour of two channels, the colour
//!   changes at every corner, and a contour with no corners is white.
//! - **Distances** are measured to the edges flattened into short line segments, each channel
//!   to the nearest segment of its colour, as a *pseudo-distance* past the ends of an edge (to
//!   its tangent), which is what keeps corners sharp.
//! - **Signs** come from the outline's orientation (TrueType's clockwise outer contours and
//!   CFF's counter-clockwise ones alike), and where the three channels' median disagrees with
//!   the true inside or outside (found by winding number) the texel takes the true distance in
//!   every channel, msdfgen's simplest error correction.
//! - The **alpha** channel holds the true signed distance, which soft shadows read.
//!
//! A field is [`FIELD_EM`] texels to the em with a range of [`FIELD_RANGE`] texels: 0.5 is
//! the edge, 1 is `FIELD_RANGE / 2` texels inside and 0 as far outside. The renderer draws it
//! with a screen-space range from the texture coordinates' derivatives, so the edge is a
//! pixel wide at any size.

use rustybuzz::ttf_parser;

/// Texels per em in a glyph's field.
pub const FIELD_EM: f32 = 48.0;
/// The distances a field holds, in texels, from fully outside (0) to fully inside (1).
pub const FIELD_RANGE: f32 = 8.0;
/// Texels of margin round the glyph's outline, so its outline and shadow have room.
const PAD: i32 = (FIELD_RANGE / 2.0) as i32 + 1;

/// A glyph's distance field.
#[derive(Debug, Clone, PartialEq)]
pub struct GlyphField {
    pub width: u32,
    pub height: u32,
    /// RGBA, rows from the top: the three channels' distances and the true distance.
    pub rgba: Vec<u8>,
    /// Where the field's edges lie, in ems from the pen on the baseline: left, bottom, right,
    /// top (up is positive).
    pub plane: [f32; 4],
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct V {
    x: f64,
    y: f64,
}

impl V {
    fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
    fn sub(self, o: V) -> V {
        V::new(self.x - o.x, self.y - o.y)
    }
    fn add(self, o: V) -> V {
        V::new(self.x + o.x, self.y + o.y)
    }
    fn mul(self, k: f64) -> V {
        V::new(self.x * k, self.y * k)
    }
    fn dot(self, o: V) -> f64 {
        self.x * o.x + self.y * o.y
    }
    fn cross(self, o: V) -> f64 {
        self.x * o.y - self.y * o.x
    }
    fn length(self) -> f64 {
        self.dot(self).sqrt()
    }
    fn normalized(self) -> V {
        let l = self.length();
        if l > 0.0 {
            self.mul(1.0 / l)
        } else {
            V::new(0.0, 0.0)
        }
    }
}

/// An edge of an outline.
#[derive(Debug, Clone, Copy)]
enum Edge {
    Line(V, V),
    Quad(V, V, V),
    Cubic(V, V, V, V),
}

impl Edge {
    fn point(&self, t: f64) -> V {
        match *self {
            Edge::Line(a, b) => a.add(b.sub(a).mul(t)),
            Edge::Quad(a, b, c) => {
                let u = 1.0 - t;
                a.mul(u * u).add(b.mul(2.0 * u * t)).add(c.mul(t * t))
            }
            Edge::Cubic(a, b, c, d) => {
                let u = 1.0 - t;
                a.mul(u * u * u)
                    .add(b.mul(3.0 * u * u * t))
                    .add(c.mul(3.0 * u * t * t))
                    .add(d.mul(t * t * t))
            }
        }
    }

    /// The direction it leaves its start in.
    fn start_direction(&self) -> V {
        let candidates: Vec<V> = match *self {
            Edge::Line(a, b) => vec![b.sub(a)],
            Edge::Quad(a, b, c) => vec![b.sub(a), c.sub(a)],
            Edge::Cubic(a, b, c, d) => vec![b.sub(a), c.sub(a), d.sub(a)],
        };
        candidates
            .into_iter()
            .find(|v| v.length() > 1e-9)
            .unwrap_or(V::new(0.0, 0.0))
    }

    /// The direction it arrives at its end in.
    fn end_direction(&self) -> V {
        let candidates: Vec<V> = match *self {
            Edge::Line(a, b) => vec![b.sub(a)],
            Edge::Quad(a, b, c) => vec![c.sub(b), c.sub(a)],
            Edge::Cubic(a, b, c, d) => vec![d.sub(c), d.sub(b), d.sub(a)],
        };
        candidates
            .into_iter()
            .find(|v| v.length() > 1e-9)
            .unwrap_or(V::new(0.0, 0.0))
    }

    /// The edge as line segments about a texel long, start to end.
    fn flatten(&self) -> Vec<V> {
        let pieces = match self {
            Edge::Line(..) => 1,
            _ => {
                // The control polygon's length bounds the curve's.
                let points: Vec<V> = match *self {
                    Edge::Quad(a, b, c) => vec![a, b, c],
                    Edge::Cubic(a, b, c, d) => vec![a, b, c, d],
                    Edge::Line(..) => unreachable!(),
                };
                let length: f64 = points.windows(2).map(|w| w[1].sub(w[0]).length()).sum();
                // A piece about two texels long: its chord is within a tenth of a texel of the
                // curve wherever the curve's radius is five texels or more.
                ((length * 0.5).ceil() as usize).clamp(2, 32)
            }
        };
        (0..=pieces)
            .map(|i| self.point(i as f64 / pieces as f64))
            .collect()
    }
}

/// Collects a glyph's contours, scaled to texels.
struct Outline {
    scale: f64,
    contours: Vec<Vec<Edge>>,
    at: V,
    start: V,
}

impl Outline {
    fn p(&self, x: f32, y: f32) -> V {
        V::new(f64::from(x) * self.scale, f64::from(y) * self.scale)
    }
    fn push(&mut self, edge: Edge, to: V) {
        if let Some(contour) = self.contours.last_mut() {
            contour.push(edge);
        }
        self.at = to;
    }
}

impl ttf_parser::OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        let p = self.p(x, y);
        self.contours.push(Vec::new());
        self.at = p;
        self.start = p;
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let p = self.p(x, y);
        if p != self.at {
            self.push(Edge::Line(self.at, p), p);
        }
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (c, p) = (self.p(x1, y1), self.p(x, y));
        self.push(Edge::Quad(self.at, c, p), p);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (c1, c2, p) = (self.p(x1, y1), self.p(x2, y2), self.p(x, y));
        self.push(Edge::Cubic(self.at, c1, c2, p), p);
    }
    fn close(&mut self) {
        if self.at != self.start {
            let (at, start) = (self.at, self.start);
            self.push(Edge::Line(at, start), start);
        }
    }
}

const RED: u8 = 1;
const GREEN: u8 = 2;
const BLUE: u8 = 4;
const CYAN: u8 = GREEN | BLUE;
const MAGENTA: u8 = RED | BLUE;
const YELLOW: u8 = RED | GREEN;
const WHITE: u8 = RED | GREEN | BLUE;

/// Whether the turn from direction `a` to `b` is a corner: msdfgen's test with its default
/// angle threshold of 3 radians.
fn is_corner(a: V, b: V) -> bool {
    let (a, b) = (a.normalized(), b.normalized());
    a.dot(b) <= 0.0 || a.cross(b).abs() > 3.0f64.sin()
}

/// The next colour after `color` at a corner, never `banned` where that leaves a choice
/// (msdfgen's `switchColor` with seed 0).
fn switch_color(color: u8, banned: u8) -> u8 {
    let combined = color & banned;
    if combined == RED || combined == GREEN || combined == BLUE {
        return combined ^ WHITE;
    }
    if color == 0 || color == WHITE {
        return CYAN;
    }
    let shifted = color << 1;
    (shifted | (shifted >> 3)) & WHITE
}

/// Each edge's colour, as msdfgen's simple edge colouring gives it.
fn colour_contour(contour: &[Edge]) -> Vec<u8> {
    let n = contour.len();
    let corners: Vec<usize> = (0..n)
        .filter(|&i| {
            let previous = contour[(i + n - 1) % n];
            is_corner(previous.end_direction(), contour[i].start_direction())
        })
        .collect();
    let mut colours = vec![WHITE; n];
    match corners.len() {
        0 => {}
        1 => {
            // A teardrop: three colours round the contour from its one corner.
            let trio = [MAGENTA, WHITE, YELLOW];
            for i in 0..n {
                let index = (corners[0] + i) % n;
                colours[index] = match n {
                    1 => WHITE,
                    2 => [MAGENTA, YELLOW][i],
                    _ => {
                        let third =
                            (3.0 + 2.875 * i as f64 / (n - 1) as f64 - 1.4375 + 0.5) as i32 - 3;
                        trio[(third + 1).clamp(0, 2) as usize]
                    }
                };
            }
        }
        count => {
            let start = corners[0];
            let initial = CYAN;
            let mut colour = initial;
            let mut spline = 0;
            for i in 0..n {
                let index = (start + i) % n;
                if i > 0 && corners.contains(&index) {
                    spline += 1;
                    let banned = if spline == count - 1 { initial } else { 0 };
                    colour = switch_color(colour, banned);
                }
                colours[index] = colour;
            }
        }
    }
    colours
}

/// A short straight piece of an edge, with the edge's colour, and whether the piece is the
/// edge's first or last (where its distance extends past the end, to the tangent).
#[derive(Debug, Clone, Copy)]
struct Piece {
    a: V,
    b: V,
    colour: u8,
    first: bool,
    last: bool,
}

impl Piece {
    /// The parameter of the point nearest `p` along the infinite line, and the distance to the
    /// nearest point of the piece itself.
    fn nearest(&self, p: V) -> (f64, f64, V) {
        let (t, squared, q) = self.nearest_squared(p);
        (t, squared.sqrt(), q)
    }

    /// [`Piece::nearest`] with the distance squared, which is all a comparison needs.
    fn nearest_squared(&self, p: V) -> (f64, f64, V) {
        let ab = self.b.sub(self.a);
        let length2 = ab.dot(ab).max(1e-18);
        let t = p.sub(self.a).dot(ab) / length2;
        let q = self.a.add(ab.mul(t.clamp(0.0, 1.0)));
        let d = p.sub(q);
        (t, d.dot(d), q)
    }

    /// How squarely `p` faces the piece: 1 straight across from it, 0 along its line.
    fn squareness(&self, p: V) -> f64 {
        let (_, _, q) = self.nearest_squared(p);
        self.b
            .sub(self.a)
            .normalized()
            .cross(p.sub(q).normalized())
            .abs()
    }
}

/// The signed pseudo-distance from `p` to `piece` (positive on the piece's left): past the
/// end of an edge, the distance to its tangent where that is nearer.
fn pseudo_distance(piece: &Piece, p: V) -> f64 {
    let (t, distance, _) = piece.nearest(p);
    let direction = piece.b.sub(piece.a).normalized();
    let side = direction.cross(p.sub(piece.a));
    let signed = if side >= 0.0 { distance } else { -distance };
    if (t < 0.0 && piece.first) || (t > 1.0 && piece.last) {
        let from = if t < 0.0 { piece.a } else { piece.b };
        let along = direction.cross(p.sub(from));
        if along.abs() <= distance {
            return along;
        }
    }
    signed
}

/// Where the flattened contours cross the line at height `y`, left to right, each with +1 for
/// a piece going up and -1 for one going down: the winding number at a point of the line is
/// the sum over the crossings to its right.
fn crossings(pieces: &[Piece], y: f64) -> Vec<(f64, i32)> {
    let mut out: Vec<(f64, i32)> = pieces
        .iter()
        .filter_map(|piece| {
            let (a, b) = (piece.a, piece.b);
            let direction = if a.y <= y && b.y > y {
                1
            } else if b.y <= y && a.y > y {
                -1
            } else {
                return None;
            };
            let t = (y - a.y) / (b.y - a.y);
            Some((a.x + (b.x - a.x) * t, direction))
        })
        .collect();
    out.sort_by(|l, r| l.0.total_cmp(&r.0));
    out
}

fn median(a: f64, b: f64, c: f64) -> f64 {
    a.max(b).min(a.min(b).max(c))
}

/// The distance field of glyph `glyph` of the font in `font` (a TrueType or OpenType file):
/// `None` for a glyph with no outline (a space) or a font that can't be read.
pub fn glyph_field(font: &[u8], glyph: u16) -> Option<GlyphField> {
    let face = ttf_parser::Face::parse(font, 0).ok()?;
    let scale = f64::from(FIELD_EM) / f64::from(face.units_per_em().max(1));
    let mut outline = Outline {
        scale,
        contours: Vec::new(),
        at: V::new(0.0, 0.0),
        start: V::new(0.0, 0.0),
    };
    let bounds = face.outline_glyph(ttf_parser::GlyphId(glyph), &mut outline)?;
    outline.contours.retain(|c| !c.is_empty());
    if outline.contours.is_empty() {
        return None;
    }
    // The pieces, each with its edge's colour.
    let mut pieces = Vec::new();
    let mut area = 0.0;
    for contour in &outline.contours {
        let colours = colour_contour(contour);
        for (edge, colour) in contour.iter().zip(colours) {
            let points = edge.flatten();
            let count = points.len() - 1;
            for i in 0..count {
                let (a, b) = (points[i], points[i + 1]);
                area += a.cross(b);
                pieces.push(Piece {
                    a,
                    b,
                    colour,
                    first: i == 0,
                    last: i + 1 == count,
                });
            }
        }
    }
    // Inside is on the left of a counter-clockwise outer contour (CFF's way); TrueType's outer
    // contours run clockwise, with inside on the right.
    let inside_left = area > 0.0;
    let left = (f64::from(bounds.x_min) * scale).floor() as i32 - PAD;
    let bottom = (f64::from(bounds.y_min) * scale).floor() as i32 - PAD;
    let right = (f64::from(bounds.x_max) * scale).ceil() as i32 + PAD;
    let top = (f64::from(bounds.y_max) * scale).ceil() as i32 + PAD;
    let (width, height) = ((right - left) as u32, (top - bottom) as u32);
    let range = f64::from(FIELD_RANGE);
    let encode = |d: f64| ((0.5 + d / range).clamp(0.0, 1.0) * 255.0).round() as u8;
    let mut rgba = vec![0u8; (width * height * 4) as usize];
    for row in 0..height {
        let y = f64::from(top) - f64::from(row) - 0.5;
        let row_crossings = crossings(&pieces, y);
        // The winding number left of every crossing, swept right to left.
        let total: i32 = row_crossings.iter().map(|c| c.1).sum();
        let mut next = 0;
        let mut winding = total;
        for column in 0..width {
            let p = V::new(f64::from(left) + f64::from(column) + 0.5, y);
            while next < row_crossings.len() && row_crossings[next].0 <= p.x {
                winding -= row_crossings[next].1;
                next += 1;
            }
            // For each channel, the nearest piece of its colour: by distance, then by how
            // squarely `p` faces it (so a corner's two edges are told apart). Distances are
            // compared squared; how squarely only where two tie.
            let mut nearest: [Option<(f64, usize)>; 3] = [None; 3];
            let mut true_squared = f64::MAX;
            for (index, piece) in pieces.iter().enumerate() {
                let (_, squared, _) = piece.nearest_squared(p);
                true_squared = true_squared.min(squared);
                for (channel, bit) in [RED, GREEN, BLUE].into_iter().enumerate() {
                    if piece.colour & bit == 0 {
                        continue;
                    }
                    let better = match nearest[channel] {
                        None => true,
                        Some((d, best)) => {
                            squared < d - 1e-9
                                || ((squared - d).abs() <= 1e-9
                                    && piece.squareness(p) > pieces[best].squareness(p))
                        }
                    };
                    if better {
                        nearest[channel] = Some((squared, index));
                    }
                }
            }
            let true_distance = true_squared.sqrt();
            let inside = winding != 0;
            let true_signed = if inside {
                true_distance
            } else {
                -true_distance
            };
            let channel = |c: usize| match nearest[c] {
                Some((_, index)) => {
                    let d = pseudo_distance(&pieces[index], p);
                    if inside_left { d } else { -d }
                }
                None => true_signed,
            };
            let (mut r, mut g, mut b) = (channel(0), channel(1), channel(2));
            // Where the channels' median says the wrong side, the texel takes the truth.
            if (median(r, g, b) > 0.0) != inside {
                (r, g, b) = (true_signed, true_signed, true_signed);
            }
            let at = ((row * width + column) * 4) as usize;
            rgba[at] = encode(r);
            rgba[at + 1] = encode(g);
            rgba[at + 2] = encode(b);
            rgba[at + 3] = encode(true_signed);
        }
    }
    let em = f64::from(FIELD_EM);
    Some(GlyphField {
        width,
        height,
        rgba,
        plane: [
            (f64::from(left) / em) as f32,
            (f64::from(bottom) / em) as f32,
            (f64::from(right) / em) as f32,
            (f64::from(top) / em) as f32,
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const HACK: &[u8] = crate::text::DEFAULT_FONT_BYTES;

    fn glyph(character: char) -> u16 {
        ttf_parser::Face::parse(HACK, 0)
            .unwrap()
            .glyph_index(character)
            .unwrap()
            .0
    }

    /// The field's median at a texel, as the shader finds it, in 0 to 1.
    fn median_at(field: &GlyphField, column: u32, row: u32) -> f32 {
        let at = ((row * field.width + column) * 4) as usize;
        let [r, g, b] = [0, 1, 2].map(|c| f64::from(field.rgba[at + c]));
        median(r, g, b) as f32 / 255.0
    }

    #[test]
    fn a_field_is_inside_where_the_glyph_is_and_outside_round_it() {
        // Hack's "I" is a bar with serifs: its middle column is inside, its margin outside.
        let field = glyph_field(HACK, glyph('I')).unwrap();
        let (w, h) = (field.width, field.height);
        assert!(
            median_at(&field, w / 2, h / 2) > 0.6,
            "the middle is inside"
        );
        assert!(
            median_at(&field, 0, 0) < 0.1,
            "the corner of the margin is outside"
        );
        assert!(median_at(&field, 1, h / 2) < 0.4);
        // The plane spans the margin: a few texels past the glyph on every side.
        let [left, bottom, right, top] = field.plane;
        assert!(
            left < 0.2 && right > 0.3 && bottom < 0.0 && top > 0.7,
            "{:?}",
            field.plane
        );
        assert_eq!(
            ((right - left) * FIELD_EM).round() as u32,
            w,
            "a texel a field texel"
        );
    }

    #[test]
    fn the_median_finds_the_edge_where_the_outline_is() {
        // Along the middle row of an "L"'s upright, the median crosses one half within a
        // texel of where the coverage atlas finds the edge (half covered).
        let index = glyph('L');
        let field = glyph_field(HACK, index).unwrap();
        let font = fontdue::Font::from_bytes(HACK, Default::default()).unwrap();
        let (metrics, coverage) = font.rasterize_indexed(index, FIELD_EM);
        // The row of the field at the glyph's middle height, and of the bitmap.
        let middle = metrics.ymin as f32 + metrics.height as f32 * 0.5;
        let field_row = ((field.plane[3] * FIELD_EM - middle) as u32).min(field.height - 1);
        let bitmap_row = (metrics.height as f32 - (middle - metrics.ymin as f32)) as usize;
        let edge_in_bitmap = (0..metrics.width)
            .find(|&x| coverage[bitmap_row * metrics.width + x] >= 128)
            .unwrap() as f32
            + metrics.xmin as f32;
        let edge_in_field = (0..field.width)
            .find(|&x| median_at(&field, x, field_row) >= 0.5)
            .unwrap() as f32
            + field.plane[0] * FIELD_EM;
        assert!(
            (edge_in_bitmap - edge_in_field).abs() <= 1.5,
            "{edge_in_bitmap} {edge_in_field}"
        );
    }

    #[test]
    fn corners_split_the_colours_and_a_circle_is_white() {
        // A square: four corners, so its edges change colour at each, and the last edge is
        // not the first's colour.
        let square = [
            Edge::Line(V::new(0.0, 0.0), V::new(10.0, 0.0)),
            Edge::Line(V::new(10.0, 0.0), V::new(10.0, 10.0)),
            Edge::Line(V::new(10.0, 10.0), V::new(0.0, 10.0)),
            Edge::Line(V::new(0.0, 10.0), V::new(0.0, 0.0)),
        ];
        let colours = colour_contour(&square);
        for i in 0..4 {
            assert_ne!(colours[i], colours[(i + 1) % 4], "{colours:?}");
            assert_eq!(colours[i].count_ones(), 2);
        }
        // A round loop of four quadratic quarters, each leaving as the last arrived: no
        // corners, all white.
        let p = V::new;
        let round = [
            Edge::Quad(p(1.0, 0.0), p(1.0, 1.0), p(0.0, 1.0)),
            Edge::Quad(p(0.0, 1.0), p(-1.0, 1.0), p(-1.0, 0.0)),
            Edge::Quad(p(-1.0, 0.0), p(-1.0, -1.0), p(0.0, -1.0)),
            Edge::Quad(p(0.0, -1.0), p(1.0, -1.0), p(1.0, 0.0)),
        ];
        assert_eq!(colour_contour(&round), [WHITE; 4]);
        // A straight cut across one quarter makes two corners, and two colours.
        let mut cut = round;
        cut[0] = Edge::Line(p(1.0, 0.0), p(0.0, 1.0));
        let colours = colour_contour(&cut);
        assert_ne!(colours[0], colours[1], "{colours:?}");
        assert!(colours.iter().all(|c| c.count_ones() == 2), "{colours:?}");
    }

    #[test]
    fn a_space_has_no_field() {
        assert!(glyph_field(HACK, glyph(' ')).is_none());
    }
}
