//! The editor's icons: line drawings on a 24-unit grid, written as SVG path data and drawn
//! with the painter, so they scale with the UI and take any color.
//!
//! The path syntax is the subset the icons use, with every token separated by a space:
//! `M L H V Z A C` and their relative forms.

use std::sync::OnceLock;

use egui::{Color32, Painter, Pos2, Rect, Shape, Stroke};

macro_rules! icons {
    ($($name:ident => $path:expr,)*) => {
        /// An icon, named for what it shows rather than where it is used.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Icon {
            $($name,)*
        }

        impl Icon {
            const ALL: &'static [Self] = &[$(Self::$name,)*];

            fn path(self) -> &'static str {
                match self {
                    $(Self::$name => $path,)*
                }
            }
        }
    };
}

icons! {
    Search => "M 11 4 a 7 7 0 1 0 0 14 a 7 7 0 0 0 0 -14 z M 21 21 l -4.5 -4.5",
    Spark => "M 12 3 l 2 6 l 6 2 l -6 2 l -2 6 l -2 -6 l -6 -2 l 6 -2 z",
    Move => "M 12 2 v 20 M 2 12 h 20 M 9 5 l 3 -3 l 3 3 M 9 19 l 3 3 l 3 -3 M 5 9 l -3 3 l 3 3 M 19 9 l 3 3 l -3 3",
    Rotate => "M 20 12 a 8 8 0 1 1 -3 -6.2 M 20 4 v 5 h -5",
    Scale => "M 11 20 h -7 v -7 M 4 20 L 20 4 M 13 4 h 7 v 7",
    Globe => "M 12 3 a 9 9 0 1 0 0 18 a 9 9 0 0 0 0 -18 z M 3 12 h 18 M 12 3 c 3 3 3 15 0 18 M 12 3 c -3 3 -3 15 0 18",
    Local => "M 12 12 V 3 M 12 12 l 8 5 M 12 12 l -8 5 M 9 6 l 3 -3 l 3 3",
    Magnet => "M 6 3 v 9 a 6 6 0 0 0 12 0 V 3 h -4 v 9 a 2 2 0 0 1 -4 0 V 3 z",
    Down => "M 6 9 l 6 6 l 6 -6",
    Right => "M 9 6 l 6 6 l -6 6",
    Play => "M 7 4 l 13 8 l -13 8 z",
    Pause => "M 8 5 v 14 M 16 5 v 14",
    Step => "M 6 4 l 10 8 l -10 8 z M 19 5 v 14",
    Stop => "M 6 6 h 12 v 12 h -12 z",
    Box => "M 21 8 l -9 -5 l -9 5 v 8 l 9 5 l 9 -5 z M 3 8 l 9 5 l 9 -5 M 12 13 v 8",
    Plus => "M 12 5 v 14 M 5 12 h 14",
    Close => "M 6 6 l 12 12 M 18 6 L 6 18",
    Cube => "M 12 3 l 8 4.5 v 9 L 12 21 l -8 -4.5 v -9 z M 12 12 l 8 -4.5 M 12 12 v 9 M 12 12 L 4 7.5",
    Sun => "M 12 8 a 4 4 0 1 0 0 8 a 4 4 0 0 0 0 -8 z M 12 2 v 2 M 12 20 v 2 M 4.9 4.9 l 1.4 1.4 M 17.7 17.7 l 1.4 1.4 M 2 12 h 2 M 20 12 h 2 M 4.9 19.1 l 1.4 -1.4 M 17.7 6.3 l 1.4 -1.4",
    Camera => "M 3 7 h 11 a 2 2 0 0 1 2 2 v 6 a 2 2 0 0 1 -2 2 H 3 z M 16 10 l 5 -3 v 10 l -5 -3",
    Code => "M 8 6 l -5 6 l 5 6 M 16 6 l 5 6 l -5 6",
    Folder => "M 3 6 h 6 l 2 2 h 10 v 11 H 3 z",
    Empty => "M 4 4 h 6 v 6 H 4 z M 14 14 h 6 v 6 h -6 z M 14 4 h 6 v 6 h -6 z M 4 14 h 6 v 6 H 4 z",
    Graph => "M 4 6 h 7 v 5 H 4 z M 13 13 h 7 v 5 h -7 z M 11 8.5 h 0.5 a 1.5 1.5 0 0 1 1.5 1.5 v 5.5",
    Sphere => "M 12 3 a 9 9 0 1 0 0 18 a 9 9 0 0 0 0 -18 z M 7 8 a 7 7 0 0 0 8 9",
    Grid => "M 3 3 h 18 v 18 H 3 z M 3 9 h 18 M 3 15 h 18 M 9 3 v 18 M 15 3 v 18",
    Physics => "M 12 3 c 4 0 4 18 0 18 c -4 0 -4 -18 0 -18 z M 4.2 7.5 c 2 -3.5 17.6 5.5 15.6 9 c -2 3.5 -17.6 -5.5 -15.6 -9 z",
    Capsule => "M 8 7 a 4 4 0 0 1 8 0 v 10 a 4 4 0 0 1 -8 0 z",
    Person => "M 12 4 a 2 2 0 1 0 0 4 a 2 2 0 0 0 0 -4 z M 8 21 l 1 -7 l -2 -3 l 3 -2 h 4 l 3 2 l -2 3 l 1 7",
    Axes => "M 12 12 V 3 M 12 12 l 8 5 M 12 12 l -8 5",
    Link => "M 10 14 a 4 4 0 0 0 5.7 0 l 3 -3 a 4 4 0 0 0 -5.7 -5.7 l -1 1 M 14 10 a 4 4 0 0 0 -5.7 0 l -3 3 a 4 4 0 0 0 5.7 5.7 l 1 -1",
    Undo => "M 8 5 l -4 4 l 4 4 M 4 9 h 10 a 5 5 0 0 1 0 10 h -3",
    Redo => "M 16 5 l 4 4 l -4 4 M 20 9 H 10 a 5 5 0 0 0 0 10 h 3",
    Image => "M 3 5 h 18 v 14 H 3 z M 3 16 l 5 -5 l 4 4 l 3 -3 l 6 5",
    Sound => "M 4 9 v 6 h 4 l 5 4 V 5 L 8 9 z M 16 9 a 4 4 0 0 1 0 6",
    Terminal => "M 4 5 h 16 v 14 H 4 z M 7 9 l 3 3 l -3 3 M 12 15 h 5",
    Chart => "M 4 4 v 16 h 16 M 8 16 v -5 M 12 16 V 8 M 16 16 v -3",
    Mountain => "M 3 18 l 6 -9 l 4 5 l 3 -4 l 5 8 z",
    History => "M 4 12 a 8 8 0 1 0 2 -5.3 M 4 4 v 4 h 4 M 12 8 v 4 l 3 2",
    Particles => "M 12 3 v 4 M 12 17 v 4 M 3 12 h 4 M 17 12 h 4 M 6 6 l 2.5 2.5 M 15.5 15.5 L 18 18 M 6 18 l 2.5 -2.5 M 15.5 8.5 L 18 6",
    File => "M 6 3 h 8 l 4 4 v 14 H 6 z M 14 3 v 4 h 4",
    Eye => "M 2 12 c 3 -5 7 -7 10 -7 c 3 0 7 2 10 7 c -3 5 -7 7 -10 7 c -3 0 -7 -2 -10 -7 z M 12 9 a 3 3 0 1 0 0 6 a 3 3 0 0 0 0 -6 z",
    Warning => "M 12 4 l 9 16 H 3 z M 12 10 v 5 M 12 17.5 v 0.6",
    Info => "M 12 3 a 9 9 0 1 0 0 18 a 9 9 0 0 0 0 -18 z M 12 11 v 6 M 12 7.4 v 0.6",
    Trash => "M 4 7 h 16 M 9 7 V 4 h 6 v 3 M 6 7 l 1 13 h 10 l 1 -13",
    Refresh => "M 20 12 a 8 8 0 1 1 -3 -6.2 M 20 4 v 5 h -5",
    Network => "M 12 3 a 2 2 0 1 0 0 4 a 2 2 0 0 0 0 -4 z M 5 17 a 2 2 0 1 0 0 4 a 2 2 0 0 0 0 -4 z M 19 17 a 2 2 0 1 0 0 4 a 2 2 0 0 0 0 -4 z M 12 7 v 5 M 12 12 l -6 5 M 12 12 l 6 5",
    Wrench => "M 14 6 a 4 4 0 0 0 5 5 l -10 10 l -3 -3 l 10 -10 M 14 6 l 3 -3",
    Check => "M 5 12 l 5 5 l 9 -10",
    Bell => "M 6 16 V 11 a 6 6 0 0 1 12 0 v 5 l 2 2 H 4 z M 10 21 h 4",
    Cloud => "M 7 18 a 4 4 0 0 1 0 -8 a 5 5 0 0 1 9.6 -1.4 A 3.6 3.6 0 0 1 17.5 18 z M 8 21 l -1 2 M 12 21 l -1 2 M 16 21 l -1 2",
    Wind => "M 3 8 h 10 a 3 3 0 1 0 -3 -3 M 3 12 h 14 a 3 3 0 1 1 -3 3 M 3 16 h 7 a 2.5 2.5 0 1 1 -2.5 2.5",
    EyeOff => "M 2 12 c 3 -5 7 -7 10 -7 c 3 0 7 2 10 7 c -3 5 -7 7 -10 7 c -3 0 -7 -2 -10 -7 z M 4 4 L 20 20",
    Lock => "M 6 11 h 12 v 10 H 6 z M 8 11 V 8 a 4 4 0 0 1 8 0 v 3",
    Unlock => "M 6 11 h 12 v 10 H 6 z M 8 11 V 8 a 4 4 0 0 1 7.5 -2",
    Copy => "M 8 8 h 12 v 12 H 8 z M 16 8 V 4 H 4 v 12 h 4",
    Paste => "M 8 3 h 8 v 3 H 8 z M 7 4.5 H 5 V 21 h 14 V 4.5 h -2",
    Floor => "M 12 3 v 12 M 8 11 l 4 4 l 4 -4 M 4 20 h 16",
    Bookmark => "M 6 3 h 12 v 18 l -6 -5 l -6 5 z",
    Speed => "M 4 18 a 9 9 0 1 1 16 0 M 12 14 l 4 -5",
    Ruler => "M 3 17 L 17 3 L 21 7 L 7 21 z M 7 13 l 2 2 M 10 10 l 2 2 M 13 7 l 2 2",
    Surface => "M 3 19 h 18 M 12 4 v 10 M 8 10 l 4 4 l 4 -4",
    Views => "M 3 4 h 18 v 16 H 3 z M 12 4 v 16 M 3 12 h 18",
    Kebab => "",
}

/// One stroke of an icon: points on the 24-unit grid.
#[derive(Debug, Clone)]
struct Subpath {
    points: Vec<Pos2>,
    closed: bool,
}

fn outlines(icon: Icon) -> &'static [Subpath] {
    static CACHE: OnceLock<Vec<Vec<Subpath>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Icon::ALL.iter().map(|icon| parse(icon.path())).collect());
    &cache[icon as usize]
}

/// Draws `icon` to fill `rect` (the largest centered square of it), in `color`.
pub fn paint(painter: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let side = rect.width().min(rect.height());
    let origin = rect.center() - egui::vec2(side, side) * 0.5;
    let scale = side / 24.0;
    let at = |p: Pos2| origin + p.to_vec2() * scale;
    if icon == Icon::Kebab {
        for y in [5.5, 12.0, 18.5] {
            painter.circle_filled(at(Pos2::new(12.0, y)), (1.6 * scale).max(1.0), color);
        }
        return;
    }
    let filled = matches!(icon, Icon::Play | Icon::Stop);
    let stroke = Stroke::new((side / 10.0).clamp(1.2, 2.0), color);
    for subpath in outlines(icon) {
        let points: Vec<Pos2> = subpath.points.iter().copied().map(at).collect();
        if filled && subpath.closed {
            painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
        } else if subpath.closed {
            painter.add(Shape::closed_line(points, stroke));
        } else {
            painter.add(Shape::line(points, stroke));
        }
    }
}

/// Draws the Ackee mark to fill `rect`: the two legs of the A, Rust and C++, and the seed
/// between them, as `docs/branding/ackee-engine-mark-dark.svg` has them.
pub fn paint_mark(painter: &Painter, rect: Rect) {
    let side = rect.width().min(rect.height());
    let origin = rect.center() - egui::vec2(side, side) * 0.5;
    let scale = side / 120.0;
    let at = |x: f32, y: f32| origin + egui::vec2(x, y) * scale;
    let leg = |points: [(f32, f32); 4], color: Color32| {
        let points = points.iter().map(|&(x, y)| at(x, y)).collect();
        Shape::convex_polygon(points, color, Stroke::NONE)
    };
    painter.add(leg(
        [(11.0, 108.0), (33.0, 108.0), (58.0, 22.0), (48.0, 12.0)],
        Color32::from_rgb(0xCE, 0x42, 0x2B),
    ));
    painter.add(leg(
        [(109.0, 108.0), (87.0, 108.0), (62.0, 22.0), (72.0, 12.0)],
        Color32::from_rgb(0x3C, 0x8B, 0xD4),
    ));
    painter.circle_filled(
        at(60.0, 76.0),
        15.0 * scale,
        Color32::from_rgb(0xF2, 0xD4, 0x8A),
    );
    painter.circle_filled(
        at(60.0, 76.0),
        9.5 * scale,
        Color32::from_rgb(0x17, 0x13, 0x0F),
    );
}

fn parse(path: &str) -> Vec<Subpath> {
    let mut tokens = path.split_whitespace().peekable();
    let mut subpaths: Vec<Subpath> = Vec::new();
    let mut current = Pos2::ZERO;
    let mut start = Pos2::ZERO;
    let mut command = 'M';
    let number = |tokens: &mut std::iter::Peekable<std::str::SplitWhitespace<'_>>| -> f32 {
        tokens
            .next()
            .and_then(|token| token.parse().ok())
            .expect("icon paths are written by hand and checked by the tests")
    };
    while let Some(token) = tokens.peek() {
        if token.len() == 1 && token.chars().all(|c| c.is_ascii_alphabetic()) {
            command = token.chars().next().expect("one character");
            tokens.next();
            if matches!(command, 'Z' | 'z') {
                if let Some(subpath) = subpaths.last_mut() {
                    subpath.closed = true;
                }
                current = start;
                continue;
            }
        }
        let relative = command.is_ascii_lowercase();
        let base = if relative {
            current.to_vec2()
        } else {
            egui::Vec2::ZERO
        };
        match command.to_ascii_uppercase() {
            'M' => {
                current = Pos2::new(number(&mut tokens), number(&mut tokens)) + base;
                start = current;
                subpaths.push(Subpath {
                    points: vec![current],
                    closed: false,
                });
                // Further pairs after a move are lines.
                command = if relative { 'l' } else { 'L' };
                continue;
            }
            'L' => current = Pos2::new(number(&mut tokens), number(&mut tokens)) + base,
            'H' => current.x = number(&mut tokens) + base.x,
            'V' => current.y = number(&mut tokens) + base.y,
            'C' => {
                let c1 = Pos2::new(number(&mut tokens), number(&mut tokens)) + base;
                let c2 = Pos2::new(number(&mut tokens), number(&mut tokens)) + base;
                let end = Pos2::new(number(&mut tokens), number(&mut tokens)) + base;
                let points = &mut subpaths
                    .last_mut()
                    .expect("a path starts with a move")
                    .points;
                const STEPS: u32 = 14;
                for step in 1..STEPS {
                    let t = step as f32 / STEPS as f32;
                    let u = 1.0 - t;
                    let p = current.to_vec2() * (u * u * u)
                        + c1.to_vec2() * (3.0 * u * u * t)
                        + c2.to_vec2() * (3.0 * u * t * t)
                        + end.to_vec2() * (t * t * t);
                    points.push(p.to_pos2());
                }
                current = end;
            }
            'A' => {
                let (rx, ry) = (number(&mut tokens), number(&mut tokens));
                let _rotation = number(&mut tokens);
                let large = number(&mut tokens) != 0.0;
                let sweep = number(&mut tokens) != 0.0;
                let end = Pos2::new(number(&mut tokens), number(&mut tokens)) + base;
                let points = &mut subpaths
                    .last_mut()
                    .expect("a path starts with a move")
                    .points;
                arc(points, current, rx, ry, large, sweep, end);
                current = end;
            }
            other => panic!("icon path command {other} is not supported"),
        }
        subpaths
            .last_mut()
            .expect("a path starts with a move")
            .points
            .push(current);
    }
    subpaths
}

/// Appends an unrotated elliptical arc from `from` to `to` (without `to` itself), by SVG's
/// endpoint rules.
fn arc(points: &mut Vec<Pos2>, from: Pos2, rx: f32, ry: f32, large: bool, sweep: bool, to: Pos2) {
    let (mut rx, mut ry) = (rx.abs(), ry.abs());
    if rx < 1e-4 || ry < 1e-4 {
        return;
    }
    let half = (from - to) * 0.5;
    let lambda = (half.x * half.x) / (rx * rx) + (half.y * half.y) / (ry * ry);
    if lambda > 1.0 {
        rx *= lambda.sqrt();
        ry *= lambda.sqrt();
    }
    let numerator = rx * rx * ry * ry - rx * rx * half.y * half.y - ry * ry * half.x * half.x;
    let denominator = rx * rx * half.y * half.y + ry * ry * half.x * half.x;
    let sign = if large == sweep { -1.0 } else { 1.0 };
    let factor = sign * (numerator / denominator.max(1e-6)).max(0.0).sqrt();
    let center_offset = egui::vec2(factor * rx * half.y / ry, -factor * ry * half.x / rx);
    let center = center_offset + (from.to_vec2() + to.to_vec2()) * 0.5;
    let angle = |v: egui::Vec2| (v.y / ry).atan2(v.x / rx);
    let start_angle = angle(half - center_offset);
    let mut delta = angle(-half - center_offset) - start_angle;
    if sweep && delta < 0.0 {
        delta += std::f32::consts::TAU;
    } else if !sweep && delta > 0.0 {
        delta -= std::f32::consts::TAU;
    }
    let steps = ((delta.abs() / (std::f32::consts::PI / 12.0)).ceil() as u32).max(2);
    for step in 1..steps {
        let t = start_angle + delta * step as f32 / steps as f32;
        points.push(Pos2::new(center.x + rx * t.cos(), center.y + ry * t.sin()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_parses_and_stays_on_the_grid() {
        for &icon in Icon::ALL {
            let subpaths = parse(icon.path());
            assert!(
                icon == Icon::Kebab || !subpaths.is_empty(),
                "{icon:?} draws something"
            );
            for point in subpaths.iter().flat_map(|s| &s.points) {
                assert!(
                    (-0.5..=24.5).contains(&point.x) && (-0.5..=24.5).contains(&point.y),
                    "{icon:?} leaves the 24-unit grid at {point:?}"
                );
            }
        }
    }

    #[test]
    fn a_half_circle_arc_passes_through_its_far_side() {
        // From the top of a radius-7 circle centered on (11, 11) to its bottom, the long way
        // round the left.
        let mut points = vec![Pos2::new(11.0, 4.0)];
        arc(
            &mut points,
            Pos2::new(11.0, 4.0),
            7.0,
            7.0,
            true,
            false,
            Pos2::new(11.0, 18.0),
        );
        let leftmost = points.iter().map(|p| p.x).fold(f32::MAX, f32::min);
        assert!((leftmost - 4.0).abs() < 0.2, "leftmost point is {leftmost}");
    }
}
