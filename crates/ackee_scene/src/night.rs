//! The night sky's clock (Phase 50e): the moon's phase, the stars' turn, and a star catalogue.
//!
//! The same model the sun and the moon already follow (`weather::sun_direction`,
//! `weather::moon_direction`): solar time without longitude or time zones, the equinox at
//! noon on day 80, a circular orbit. The stars turn with the local sidereal time, which runs
//! ahead of the sun by a day a year.
//!
//! A catalogue is a plain list of stars by right ascension and declination (J2000), visual
//! magnitude and B-V colour index. [`StarCatalogue::parse_bsc5`] reads the Yale Bright Star
//! Catalogue's fixed-width text, public domain and about nine thousand stars to magnitude
//! 6.5; the engine does not ship one, so a project that wants real stars puts the file in its
//! content.

use ackee_core::math::{Mat3, Vec2, Vec3};

use crate::weather::{EQUINOX_DAY, SYNODIC_MONTH, celestial_direction, hour_angle};

/// Days since the epoch of the weather's clock (the start of day 1).
fn days(date: u32, time_of_day: f32) -> f32 {
    (date.clamp(1, 366) as f32 - 1.0) + time_of_day / 24.0
}

/// The moon's age in days since new, on the weather's clock: day 1 is full.
pub fn moon_age(date: u32, time_of_day: f32) -> f32 {
    (days(date, time_of_day) + SYNODIC_MONTH * 0.5).rem_euclid(SYNODIC_MONTH)
}

/// How much of the moon's disc is lit, 0 at new and 1 at full.
pub fn moon_lit_fraction(date: u32, time_of_day: f32) -> f32 {
    let phase = std::f32::consts::TAU * moon_age(date, time_of_day) / SYNODIC_MONTH;
    (1.0 - phase.cos()) * 0.5
}

/// The local sidereal angle in radians: how far the stars have turned past the meridian, as
/// the hour angle of the vernal equinox. The sun's right ascension grows by a full turn a year
/// from the equinox, so the stars rise four minutes earlier each night.
pub fn sidereal_angle(date: u32, time_of_day: f32) -> f32 {
    let sun_right_ascension =
        std::f32::consts::TAU * (days(date, time_of_day) - EQUINOX_DAY) / 365.24;
    hour_angle(time_of_day) + sun_right_ascension
}

/// A star at right ascension and declination (radians), as a unit vector from the ground
/// towards it in the engine's world (Y up, +X east, -Z north).
pub fn star_direction(
    right_ascension: f32,
    declination: f32,
    latitude_degrees: f32,
    date: u32,
    time_of_day: f32,
) -> Vec3 {
    let hour = sidereal_angle(date, time_of_day) - right_ascension;
    celestial_direction(declination, hour, latitude_degrees)
}

/// The turn from the night sky's equatorial frame to the world at a latitude, date and time:
/// the matrix whose columns are where the equinox (right ascension 0 on the equator), the
/// point a quarter turn east of it and the celestial pole stand in the world. A star's unit
/// vector `(cos δ cos α, cos δ sin α, sin δ)` times it is [`star_direction`].
pub fn equatorial_to_world(latitude_degrees: f32, date: u32, time_of_day: f32) -> Mat3 {
    let at = |ra: f32, dec: f32| star_direction(ra, dec, latitude_degrees, date, time_of_day);
    Mat3::from_cols(
        at(0.0, 0.0),
        at(std::f32::consts::FRAC_PI_2, 0.0),
        at(0.0, std::f32::consts::FRAC_PI_2),
    )
}

/// A star's unit vector in the equatorial frame (x towards the equinox, z towards the north
/// celestial pole).
pub fn equatorial_vector(right_ascension: f32, declination: f32) -> Vec3 {
    Vec3::new(
        declination.cos() * right_ascension.cos(),
        declination.cos() * right_ascension.sin(),
        declination.sin(),
    )
}

/// The direction the moon is lit from for the date's phase, given where the sun and the moon
/// are: in the plane of the two, at the angle from the moon the date's age gives, so the disc
/// lit as a sphere from it is lit over [`moon_lit_fraction`] of its area, on the side towards
/// the sun. The weather's moon is a stand-in rather than an ephemeris, so its angle to the sun
/// is close to the date's phase but not it; this is the date's.
pub fn moon_lit_from(sun: Vec3, moon: Vec3, date: u32, time_of_day: f32) -> Vec3 {
    // The elongation: the sun's angle from the moon, as seen from here.
    let fraction = moon_lit_fraction(date, time_of_day);
    let elongation = (1.0 - 2.0 * fraction).clamp(-1.0, 1.0).acos();
    let moon = moon.normalize_or(Vec3::Y);
    let across = (sun - moon * sun.dot(moon)).normalize_or_zero();
    let across = if across == Vec3::ZERO {
        moon.any_orthonormal_vector()
    } else {
        across
    };
    moon * elongation.cos() + across * elongation.sin()
}

/// The night sky's map (Phase 50e): a cube in the equatorial frame, a catalogue's stars in rgb
/// (a magnitude-0 star's light spread over the texels round it) and the Milky Way's glow in
/// alpha. Six faces in a GPU's cube order, each row by row from the top.
#[derive(Clone, PartialEq)]
pub struct NightSkyMap {
    pub size: u32,
    pub texels: Vec<[f32; 4]>,
}

impl std::fmt::Debug for NightSkyMap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NightSkyMap")
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

/// The face and the face coordinates (-1 to 1, v down) a direction points at, as a GPU lays a
/// cube map out (`face_direction` in `ackee_asset::environment` is the other way round).
fn cube_face(d: Vec3) -> (usize, f32, f32) {
    let a = d.abs();
    if a.x >= a.y && a.x >= a.z {
        if d.x > 0.0 {
            (0, -d.z / a.x, -d.y / a.x)
        } else {
            (1, d.z / a.x, -d.y / a.x)
        }
    } else if a.y >= a.z {
        if d.y > 0.0 {
            (2, d.x / a.y, d.z / a.y)
        } else {
            (3, d.x / a.y, -d.z / a.y)
        }
    } else if d.z > 0.0 {
        (4, d.x / a.z, -d.y / a.z)
    } else {
        (5, -d.x / a.z, -d.y / a.z)
    }
}

/// The direction through face coordinates `u` and `v` of `face`.
fn face_vector(face: usize, u: f32, v: f32) -> Vec3 {
    match face {
        0 => Vec3::new(1.0, -v, -u),
        1 => Vec3::new(-1.0, -v, u),
        2 => Vec3::new(u, 1.0, v),
        3 => Vec3::new(u, -1.0, -v),
        4 => Vec3::new(u, -v, 1.0),
        _ => Vec3::new(-u, -v, -1.0),
    }
    .normalize()
}

/// The galactic frame in equatorial coordinates (J2000): the north galactic pole at right
/// ascension 192.859 degrees, declination +27.128, and the centre of the Galaxy at 266.405,
/// -28.936. The axes towards the centre, a quarter turn along the plane, and the pole.
fn galactic_axes() -> (Vec3, Vec3, Vec3) {
    let pole = equatorial_vector(192.859_48f32.to_radians(), 27.128_25f32.to_radians());
    let centre = equatorial_vector(266.405_1f32.to_radians(), (-28.936_17f32).to_radians());
    let x = (centre - pole * centre.dot(pole)).normalize();
    (x, pole.cross(x), pole)
}

/// A smooth value noise in 2D from integer hashes, 0 to 1: the Milky Way's mottling and its
/// dust lanes, the same on every machine.
fn value_noise(p: Vec2, seed: u32) -> f32 {
    let hash = |x: i32, y: i32| {
        let mut h = (x as u32).wrapping_mul(0x9e37_79b9)
            ^ (y as u32).wrapping_mul(0x85eb_ca6b)
            ^ seed.wrapping_mul(0xc2b2_ae35);
        h ^= h >> 16;
        h = h.wrapping_mul(0x7feb_352d);
        h ^= h >> 15;
        h = h.wrapping_mul(0x846c_a68b);
        h ^= h >> 16;
        (h & 0xffff) as f32 / 65535.0
    };
    let cell = p.floor();
    let f = p - cell;
    let u = f * f * (Vec2::splat(3.0) - 2.0 * f);
    let (x, y) = (cell.x as i32, cell.y as i32);
    let bottom = hash(x, y) + (hash(x + 1, y) - hash(x, y)) * u.x;
    let top = hash(x, y + 1) + (hash(x + 1, y + 1) - hash(x, y + 1)) * u.x;
    bottom + (top - bottom) * u.y
}

/// The Milky Way's glow towards an equatorial direction, about 1 at the galactic centre: a
/// band along the galactic plane, wider and brighter towards the bulge, mottled, and split by
/// the dark dust lanes along its middle. Drawn from the galactic coordinates rather than from
/// a photograph, so the engine ships no image with a licence of its own.
pub fn milky_way(direction: Vec3) -> f32 {
    let (x, y, pole) = galactic_axes();
    let b = direction.dot(pole).clamp(-1.0, 1.0).asin().to_degrees();
    let l = direction.dot(y).atan2(direction.dot(x)).to_degrees();
    // The bulge round the centre, and the disc along the plane.
    let bulge = (-(l / 28.0).powi(2) - (b / 11.0).powi(2)).exp();
    let width = 7.0 + 3.0 * (-(l / 60.0).powi(2)).exp();
    let disc = (-(b / width).powi(2)).exp() * (0.3 + 0.7 * (-(l / 95.0).powi(2)).exp());
    let mottle = 0.55
        + 0.3 * value_noise(Vec2::new(l, b) / 9.0, 1)
        + 0.15 * value_noise(Vec2::new(l, b) / 3.5, 2);
    // The Great Rift: a lane a few degrees wide wandering along the middle of the band over
    // the half of the sky round the centre.
    let lane_centre =
        1.5 * (l.to_radians() * 3.0).sin() + 2.0 * (value_noise(Vec2::new(l / 12.0, 0.5), 3) - 0.5);
    let lane = (-((b - lane_centre) / 2.2).powi(2)).exp()
        * (-(l / 70.0).powi(2)).exp()
        * (0.6 + 0.4 * value_noise(Vec2::new(l / 5.0, b / 5.0), 4));
    ((disc * mottle + 0.8 * bulge) * (1.0 - 0.75 * lane)).max(0.0)
}

/// Builds the night sky's map at `size` texels a face: `catalogue`'s stars to magnitude 7,
/// each its colour times its light spread over the texels round it, and with
/// `milky_way_glow` the Milky Way. Deterministic: the stars are laid down in the catalogue's
/// order.
pub fn night_sky_map(
    catalogue: Option<&StarCatalogue>,
    milky_way_glow: bool,
    size: u32,
) -> NightSkyMap {
    let size = size.max(1);
    let face_texels = (size * size) as usize;
    let mut texels = vec![[0.0f32; 4]; 6 * face_texels];
    let texel_centre = |x: u32| 2.0 * (x as f32 + 0.5) / size as f32 - 1.0;
    if milky_way_glow {
        for face in 0..6 {
            for y in 0..size {
                for x in 0..size {
                    let d = face_vector(face, texel_centre(x), texel_centre(y));
                    texels[face * face_texels + (y * size + x) as usize][3] = milky_way(d);
                }
            }
        }
    }
    if let Some(catalogue) = catalogue {
        // A star's light falls on the texels within a texel and a half of it, weighted by a
        // Gaussian of a little under a texel, so it is a point the sampler can filter rather
        // than a texel that blinks as the sky turns.
        let texel_angle = std::f32::consts::FRAC_PI_2 / size as f32;
        let sigma = 0.7 * texel_angle;
        for star in catalogue.stars.iter().filter(|s| s.magnitude <= 7.0) {
            let d = equatorial_vector(star.right_ascension, star.declination);
            let (face, u, v) = cube_face(d);
            let fx = ((u + 1.0) * 0.5 * size as f32 - 0.5).round() as i64;
            let fy = ((v + 1.0) * 0.5 * size as f32 - 0.5).round() as i64;
            let mut taps = Vec::with_capacity(9);
            let mut total = 0.0;
            for oy in -1..=1 {
                for ox in -1..=1 {
                    let (x, y) = (fx + ox, fy + oy);
                    if x < 0 || y < 0 || x >= i64::from(size) || y >= i64::from(size) {
                        continue;
                    }
                    let centre = face_vector(face, texel_centre(x as u32), texel_centre(y as u32));
                    let angle = centre.dot(d).clamp(-1.0, 1.0).acos();
                    let weight = (-0.5 * (angle / sigma).powi(2)).exp();
                    total += weight;
                    taps.push((
                        face * face_texels + (y as u32 * size + x as u32) as usize,
                        weight,
                    ));
                }
            }
            let light = star.colour() * star.flux();
            for (index, weight) in taps {
                let share = weight / f32::max(total, 1e-6);
                for c in 0..3 {
                    texels[index][c] += light[c] * share;
                }
            }
        }
    }
    NightSkyMap { size, texels }
}

/// One star.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Star {
    /// Radians, J2000.
    pub right_ascension: f32,
    pub declination: f32,
    /// Visual magnitude: smaller is brighter, 6 about the faintest an eye sees.
    pub magnitude: f32,
    /// B-V colour index: about -0.3 for blue stars, 0.6 for the sun, 1.5 and above for red.
    pub colour_index: f32,
}

impl Star {
    /// Its brightness relative to a magnitude-0 star.
    pub fn flux(&self) -> f32 {
        10f32.powf(-0.4 * self.magnitude)
    }

    /// An approximate colour (luminance about 1) from the colour index: Ballesteros' formula
    /// for the temperature, then a blackbody's tint.
    pub fn colour(&self) -> Vec3 {
        let bv = self.colour_index.clamp(-0.4, 2.0);
        let kelvin = 4600.0 * (1.0 / (0.92 * bv + 1.7) + 1.0 / (0.92 * bv + 0.62));
        let rgb = blackbody(kelvin);
        let luminance = rgb.dot(Vec3::new(0.2126, 0.7152, 0.0722)).max(1e-6);
        rgb / luminance
    }
}

/// A blackbody's colour at a temperature, normalized to its brightest channel: Tanner
/// Helland's fit, good to a few percent from 1,000 to 40,000 K.
fn blackbody(kelvin: f32) -> Vec3 {
    let t = kelvin.clamp(1000.0, 40000.0) / 100.0;
    let red = if t <= 66.0 {
        255.0
    } else {
        329.698_73 * (t - 60.0).powf(-0.133_204_76)
    };
    let green = if t <= 66.0 {
        99.470_8 * t.ln() - 161.119_57
    } else {
        288.122_17 * (t - 60.0).powf(-0.075_514_85)
    };
    let blue = if t >= 66.0 {
        255.0
    } else if t <= 19.0 {
        0.0
    } else {
        138.517_73 * (t - 10.0).ln() - 305.044_8
    };
    Vec3::new(red, green, blue).clamp(Vec3::ZERO, Vec3::splat(255.0)) / 255.0
}

/// Stars by position, brightness and colour.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StarCatalogue {
    pub stars: Vec<Star>,
}

impl StarCatalogue {
    /// The Yale Bright Star Catalogue's text (`catalog`, fixed width, one star a line). Lines
    /// with no position (the few novae and non-stellar entries) are skipped.
    pub fn parse_bsc5(text: &str) -> Result<Self, String> {
        let mut stars = Vec::new();
        for (number, line) in text.lines().enumerate() {
            let field =
                |from: usize, to: usize| line.get(from - 1..to).map(str::trim).unwrap_or("");
            let number = |s: &str, what: &str| -> Result<f32, String> {
                s.parse::<f32>()
                    .map_err(|_| format!("line {}: {what} `{s}` is not a number", number + 1))
            };
            let (h, m, s) = (field(76, 77), field(78, 79), field(80, 83));
            if h.is_empty() {
                continue;
            }
            let right_ascension = (number(h, "RA hours")?
                + number(m, "RA minutes")? / 60.0
                + number(s, "RA seconds")? / 3600.0)
                * 15f32.to_radians();
            let sign = if field(84, 84) == "-" { -1.0 } else { 1.0 };
            let declination = sign
                * (number(field(85, 86), "Dec degrees")?
                    + number(field(87, 88), "Dec minutes")? / 60.0
                    + number(field(89, 90), "Dec seconds")? / 3600.0)
                    .to_radians();
            let magnitude = number(field(103, 107), "magnitude")?;
            let colour_index = match field(110, 114) {
                "" => 0.6,
                text => number(text, "B-V")?,
            };
            stars.push(Star {
                right_ascension,
                declination,
                magnitude,
                colour_index,
            });
        }
        if stars.is_empty() {
            return Err("no stars: not the Yale Bright Star Catalogue's text".into());
        }
        Ok(Self { stars })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Polaris, J2000: 02h 31m 49.09s, +89 15' 50.8", magnitude 1.97, B-V 0.60.
    fn polaris() -> Star {
        Star {
            right_ascension: ((2.0 + 31.0 / 60.0 + 49.09 / 3600.0) * 15f32).to_radians(),
            declination: (89.0 + 15.0 / 60.0 + 50.8 / 3600.0f32).to_radians(),
            magnitude: 1.97,
            colour_index: 0.6,
        }
    }

    #[test]
    fn polaris_stays_by_the_pole_all_night() {
        // At latitude 50 the celestial pole is 50 degrees up due north.
        let latitude = 50.0f32;
        let pole = Vec3::new(
            0.0,
            latitude.to_radians().sin(),
            -latitude.to_radians().cos(),
        );
        let star = polaris();
        let mut farthest = 0.0f32;
        let mut seen = Vec::new();
        for step in 0..=48 {
            let hour = 18.0 + step as f32 * 0.25;
            let (date, time) = if hour >= 24.0 {
                (101, hour - 24.0)
            } else {
                (100, hour)
            };
            let d = star_direction(star.right_ascension, star.declination, latitude, date, time);
            farthest = farthest.max(d.dot(pole).clamp(-1.0, 1.0).acos().to_degrees());
            seen.push(d);
        }
        // Polaris is 0.74 degrees from the pole in J2000 coordinates, and circles it at that.
        assert!(farthest < 0.75, "{farthest} degrees");
        assert!((farthest - 0.736).abs() < 0.02, "{farthest}");
        // It does circle: over the night it moves round the pole.
        assert!(seen.first().unwrap().distance(*seen.last().unwrap()) > 0.005);
    }

    #[test]
    fn the_moons_phase_follows_the_date() {
        // Day 1 is full, half a month later new, a quarter month either side half lit.
        assert!((moon_lit_fraction(1, 0.0) - 1.0).abs() < 1e-4);
        let new = 1.0 + SYNODIC_MONTH * 0.5;
        assert!(moon_lit_fraction(new as u32, (new.fract()) * 24.0) < 1e-3);
        let quarter = 1.0 + SYNODIC_MONTH * 0.25;
        assert!((moon_lit_fraction(quarter as u32, quarter.fract() * 24.0) - 0.5).abs() < 1e-3);
        // And it is the phase the moon's place in the sky implies: the lit fraction from the
        // angle between the sun and the moon.
        for date in [5, 40, 120, 200, 333] {
            let (sun, moon) = (
                crate::weather::sun_direction(21.0, 45.0, date),
                crate::weather::moon_direction(21.0, 45.0, date),
            );
            let elongation = sun.dot(moon).clamp(-1.0, 1.0).acos();
            let geometric = (1.0 - elongation.cos()) * 0.5;
            let dated = moon_lit_fraction(date, 21.0);
            assert!(
                (geometric - dated).abs() < 0.08,
                "day {date}: {geometric} against {dated}"
            );
        }
    }

    #[test]
    fn the_catalogue_reads_its_fixed_width_lines() {
        // Two lines in the catalogue's layout (only the columns read are filled).
        let mut line = " ".repeat(114);
        let set = |line: &mut String, from: usize, text: &str| {
            line.replace_range(from - 1..from - 1 + text.len(), text);
        };
        set(&mut line, 76, "023149.1+891551");
        set(&mut line, 103, " 2.02");
        set(&mut line, 110, "+0.60");
        let empty = " ".repeat(114);
        let catalogue = StarCatalogue::parse_bsc5(&format!("{line}\n{empty}\n")).unwrap();
        assert_eq!(catalogue.stars.len(), 1);
        let star = catalogue.stars[0];
        assert!((star.declination.to_degrees() - 89.264).abs() < 1e-3);
        assert!((star.right_ascension.to_degrees() - 37.954).abs() < 1e-2);
        assert!(
            star.colour().x > star.colour().z,
            "a yellow-white star is warmer than blue"
        );
        assert!(StarCatalogue::parse_bsc5("").is_err());
    }
}
