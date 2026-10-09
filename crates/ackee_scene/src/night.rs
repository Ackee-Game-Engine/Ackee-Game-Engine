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

use ackee_core::math::Vec3;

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
