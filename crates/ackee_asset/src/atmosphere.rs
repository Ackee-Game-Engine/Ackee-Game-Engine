//! A physically based sky: Rayleigh and Mie scattering through a planet's air, on the CPU.
//!
//! This is Hillaire's model (*A Scalable and Production Ready Sky and Atmosphere Rendering
//! Technique*, 2020), which is itself Bruneton and Neyret's with the precomputation cut down
//! to three small tables a frame can afford to rebuild. Air scatters short wavelengths more
//! than long ones, which is why the sky is blue and the setting sun is red; aerosols scatter
//! all of them forwards, which is the white haze around the sun and the glow on the horizon;
//! and ozone absorbs in the middle of the spectrum, which is what keeps a twilight sky blue
//! rather than letting it go grey.
//!
//! The renderer has the same model in WGSL (`crates/ackee_render/src/shaders/atmosphere.wgsl`)
//! and builds its tables on the GPU. This copy exists for two reasons: the light baker needs a
//! sky to bake under without a GPU, and the tests need something to check the GPU against that
//! is not the GPU. The two agree to about a percent -- they are the same integral with the same
//! constants, and what separates them is the resolution of the tables, not the physics.
//!
//! Distances are kilometres and coefficients are per kilometre, which is how the literature
//! writes them and keeps the numbers near one.

use ackee_core::math::Vec3;

/// The air a planet is wrapped in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Atmosphere {
    /// How strongly air scatters red, green and blue, per kilometre at sea level.
    pub rayleigh_scattering: [f32; 3],
    /// The height over which the air thins by `e`, in kilometres.
    pub rayleigh_height: f32,
    /// How strongly aerosols scatter, per kilometre at sea level. Haze, dust and smoke.
    pub mie_scattering: f32,
    /// How strongly they absorb, over and above what they scatter.
    pub mie_absorption: f32,
    /// The height aerosols thin by `e` over. They sit far lower than the air itself.
    pub mie_height: f32,
    /// How forward-scattering the aerosols are, from 0 (even) to just under 1 (a tight halo
    /// around the sun).
    pub mie_anisotropy: f32,
    /// How strongly ozone absorbs red, green and blue, per kilometre at its peak.
    pub ozone_absorption: [f32; 3],
    /// The altitude of the ozone layer and how far it reaches either side, in kilometres.
    pub ozone_centre: f32,
    pub ozone_width: f32,
    /// What the ground under the atmosphere reflects, which lights the sky from below.
    pub ground_albedo: [f32; 3],
    /// The planet's radius in kilometres, and the height of the air above it.
    pub planet_radius: f32,
    pub atmosphere_height: f32,
}

impl Default for Atmosphere {
    /// Earth, at the numbers Hillaire's paper uses.
    fn default() -> Self {
        Self {
            rayleigh_scattering: [5.802e-3, 13.558e-3, 33.1e-3],
            rayleigh_height: 8.0,
            mie_scattering: 3.996e-3,
            mie_absorption: 4.4e-3,
            mie_height: 1.2,
            mie_anisotropy: 0.8,
            ozone_absorption: [0.650e-3, 1.881e-3, 0.085e-3],
            ozone_centre: 25.0,
            ozone_width: 15.0,
            ground_albedo: [0.3; 3],
            planet_radius: 6360.0,
            atmosphere_height: 100.0,
        }
    }
}

/// Steps of the transmittance integral. Forty is where the answer stops moving in the fourth
/// decimal place for every direction the table holds.
const TRANSMITTANCE_STEPS: usize = 40;
/// Steps along a view ray, gathering what scatters into it.
const SCATTERING_STEPS: usize = 48;
/// Directions the multiple-scattering estimate integrates over, and the steps each one takes.
const MULTI_DIRECTIONS: usize = 32;
const MULTI_STEPS: usize = 20;

impl Atmosphere {
    /// The top of the air, measured from the planet's centre.
    pub fn top_radius(&self) -> f32 {
        self.planet_radius + self.atmosphere_height
    }

    /// The density of each component at an altitude above the ground, as a fraction of its
    /// sea-level value: air and aerosols fall off exponentially, ozone is a layer with a peak.
    fn densities(&self, altitude: f32) -> (f32, f32, f32) {
        let rayleigh = (-altitude / self.rayleigh_height).exp();
        let mie = (-altitude / self.mie_height).exp();
        let ozone = (1.0 - (altitude - self.ozone_centre).abs() / self.ozone_width).max(0.0);
        (rayleigh, mie, ozone)
    }

    /// How much light of each wavelength a kilometre of air at this altitude takes out of a
    /// beam, whether by scattering it aside or absorbing it.
    pub fn extinction(&self, altitude: f32) -> Vec3 {
        let (rayleigh, mie, ozone) = self.densities(altitude);
        let scatter = Vec3::from(self.rayleigh_scattering) * rayleigh;
        let aerosol = (self.mie_scattering + self.mie_absorption) * mie;
        scatter + Vec3::splat(aerosol) + Vec3::from(self.ozone_absorption) * ozone
    }

    /// What air and aerosols scatter (rather than absorb) at this altitude.
    fn scattering(&self, altitude: f32) -> (Vec3, f32) {
        let (rayleigh, mie, _) = self.densities(altitude);
        (
            Vec3::from(self.rayleigh_scattering) * rayleigh,
            self.mie_scattering * mie,
        )
    }

    /// The fraction of light that survives the trip from a point at radius `r` (from the
    /// planet's centre) out of the atmosphere, along a ray whose cosine with straight up is
    /// `mu`. A ray that meets the ground first loses everything.
    pub fn transmittance(&self, r: f32, mu: f32) -> Vec3 {
        if hits_ground(r, mu, self.planet_radius) {
            return Vec3::ZERO;
        }
        self.transmittance_along(r, mu, distance_to_top(r, mu, self.top_radius()))
    }

    /// What survives `distance` kilometres of the ray from radius `r` at cosine `mu`.
    fn transmittance_along(&self, r: f32, mu: f32, distance: f32) -> Vec3 {
        let step = distance / TRANSMITTANCE_STEPS as f32;
        let mut optical_depth = Vec3::ZERO;
        for i in 0..TRANSMITTANCE_STEPS {
            // The midpoint of each step: the same integral the shader takes, to the same rule.
            let t = (i as f32 + 0.5) * step;
            let altitude = radius_at(r, mu, t) - self.planet_radius;
            optical_depth += self.extinction(altitude.max(0.0)) * step;
        }
        Vec3::new(
            (-optical_depth.x).exp(),
            (-optical_depth.y).exp(),
            (-optical_depth.z).exp(),
        )
    }

    /// The light that has bounced more than once before it reaches a point, as a factor on
    /// what scatters there.
    ///
    /// Single scattering alone leaves a sky that is far too dark near the horizon and at
    /// twilight, because most of what reaches the eye there has bounced several times. Rather
    /// than track each bounce, this takes the second order and assumes every later one is the
    /// same shape, which sums to a geometric series -- Hillaire's trick, and the reason the
    /// model costs one small table instead of a precomputation.
    pub fn multiple_scattering(&self, r: f32, mu_sun: f32) -> Vec3 {
        self.multiple_scattering_through(r, mu_sun, &|r, mu| self.transmittance(r, mu))
    }

    /// [`Self::multiple_scattering`], with the sun's transmittance asked of `transmittance`:
    /// the integral itself, or a table of it ([`AtmosphereTables`]).
    fn multiple_scattering_through(
        &self,
        r: f32,
        mu_sun: f32,
        transmittance: &impl Fn(f32, f32) -> Vec3,
    ) -> Vec3 {
        let sun = Vec3::new((1.0 - mu_sun * mu_sun).max(0.0).sqrt(), mu_sun, 0.0);
        let mut scattered = Vec3::ZERO;
        let mut transferred = Vec3::ZERO;
        for i in 0..MULTI_DIRECTIONS {
            // A Fibonacci sphere: even directions with no table and no clumping at the poles.
            let t = (i as f32 + 0.5) / MULTI_DIRECTIONS as f32;
            let cos_theta = 1.0 - 2.0 * t;
            let sin_theta = (1.0 - cos_theta * cos_theta).max(0.0).sqrt();
            let phi = i as f32 * std::f32::consts::PI * (3.0 - 5f32.sqrt());
            let direction = Vec3::new(sin_theta * phi.cos(), cos_theta, sin_theta * phi.sin());
            let (order, transfer) = self.second_order(r, direction, sun, transmittance);
            scattered += order;
            transferred += transfer;
        }
        let uniform = 1.0 / MULTI_DIRECTIONS as f32;
        let scattered = scattered * uniform;
        let transferred = transferred * uniform;
        // The geometric sum of every later bounce, assuming each looks like the last.
        Vec3::new(
            scattered.x / (1.0 - transferred.x.min(0.98)),
            scattered.y / (1.0 - transferred.y.min(0.98)),
            scattered.z / (1.0 - transferred.z.min(0.98)),
        )
    }

    /// One direction's contribution to [`Self::multiple_scattering`]: what arrives along it
    /// after a single bounce, and what fraction of isotropic light it passes on.
    fn second_order(
        &self,
        r: f32,
        direction: Vec3,
        sun: Vec3,
        sun_light: &impl Fn(f32, f32) -> Vec3,
    ) -> (Vec3, Vec3) {
        let mu = direction.y;
        let ground = hits_ground(r, mu, self.planet_radius);
        let distance = match ground {
            true => distance_to_ground(r, mu, self.planet_radius),
            false => distance_to_top(r, mu, self.top_radius()),
        };
        let step = distance / MULTI_STEPS as f32;
        let mut transmittance = Vec3::ONE;
        let mut luminance = Vec3::ZERO;
        let mut transfer = Vec3::ZERO;
        for i in 0..MULTI_STEPS {
            let t = (i as f32 + 0.5) * step;
            let radius = radius_at(r, mu, t);
            let altitude = (radius - self.planet_radius).max(0.0);
            let extinction = self.extinction(altitude);
            let (rayleigh, mie) = self.scattering(altitude);
            let scattering = rayleigh + Vec3::splat(mie);
            let segment = Vec3::new(
                (-extinction.x * step).exp(),
                (-extinction.y * step).exp(),
                (-extinction.z * step).exp(),
            );
            // The point's own height above the planet's centre, and where the sun is from it.
            let up = (Vec3::Y * r + direction * t) / radius;
            let mu_sun = up.dot(sun);
            let sun_transmittance = sun_light(radius, mu_sun);
            // Isotropic: a bounce that has already happened has forgotten which way it came.
            let phase = 1.0 / (4.0 * std::f32::consts::PI);
            let in_scatter = scattering * sun_transmittance * phase;
            luminance += transmittance * integrate(in_scatter, extinction, segment);
            transfer += transmittance * integrate(scattering * phase, extinction, segment);
            transmittance *= segment;
        }
        if ground {
            // What the ground sends back up, which is most of the light in a snowfield or a
            // desert and very little of it over the sea.
            let radius = radius_at(r, mu, distance);
            let up = (Vec3::Y * r + direction * distance) / radius;
            let mu_sun = up.dot(sun);
            if mu_sun > 0.0 {
                let albedo = Vec3::from(self.ground_albedo) / std::f32::consts::PI;
                luminance += transmittance * albedo * mu_sun * sun_light(radius, mu_sun);
            }
        }
        (luminance, transfer)
    }

    /// The radiance arriving from `view` at a point `altitude` kilometres up, with the sun in
    /// direction `sun`, for a sun of unit irradiance. Y is up in all three.
    ///
    /// This is the number the sky-view table holds, and the one the tests compare.
    pub fn radiance(&self, altitude: f32, view: Vec3, sun: Vec3) -> Vec3 {
        self.radiance_through(
            altitude,
            view,
            sun,
            &|r, mu| self.transmittance(r, mu),
            &|r, mu| self.multiple_scattering(r, mu),
        )
    }

    /// [`Self::radiance`], with the two inner integrals asked of `sun_light` (the sun's
    /// transmittance) and `bounced` (the multiple scattering): the integrals themselves, or
    /// tables of them ([`AtmosphereTables`]).
    fn radiance_through(
        &self,
        altitude: f32,
        view: Vec3,
        sun: Vec3,
        sun_light: &impl Fn(f32, f32) -> Vec3,
        bounced: &impl Fn(f32, f32) -> Vec3,
    ) -> Vec3 {
        let r = self.planet_radius + altitude.max(0.0);
        let view = view.normalize_or(Vec3::Y);
        let sun = sun.normalize_or(Vec3::Y);
        let mu = view.y;
        let ground = hits_ground(r, mu, self.planet_radius);
        let distance = match ground {
            true => distance_to_ground(r, mu, self.planet_radius),
            false => distance_to_top(r, mu, self.top_radius()),
        };
        if distance <= 0.0 {
            return Vec3::ZERO;
        }
        let cos_sun = view.dot(sun);
        let rayleigh_phase = rayleigh_phase(cos_sun);
        let mie_phase = henyey_greenstein(cos_sun, self.mie_anisotropy);
        let step = distance / SCATTERING_STEPS as f32;
        let mut transmittance = Vec3::ONE;
        let mut luminance = Vec3::ZERO;
        for i in 0..SCATTERING_STEPS {
            let t = (i as f32 + 0.5) * step;
            let radius = radius_at(r, mu, t);
            let sample_altitude = (radius - self.planet_radius).max(0.0);
            let extinction = self.extinction(sample_altitude);
            let (rayleigh, mie) = self.scattering(sample_altitude);
            let segment = Vec3::new(
                (-extinction.x * step).exp(),
                (-extinction.y * step).exp(),
                (-extinction.z * step).exp(),
            );
            let up = (Vec3::Y * r + view * t) / radius;
            let mu_sun = up.dot(sun);
            let sun_transmittance = sun_light(radius, mu_sun);
            // What the sun puts into this direction directly, by each phase function...
            let single =
                (rayleigh * rayleigh_phase + Vec3::splat(mie * mie_phase)) * sun_transmittance;
            // ...and what has already bounced, which does not care which way it is going.
            let multi = (rayleigh + Vec3::splat(mie)) * bounced(radius, mu_sun);
            luminance += transmittance * integrate(single + multi, extinction, segment);
            transmittance *= segment;
        }
        if ground {
            let radius = radius_at(r, mu, distance);
            let up = (Vec3::Y * r + view * distance) / radius;
            let mu_sun = up.dot(sun);
            if mu_sun > 0.0 {
                let albedo = Vec3::from(self.ground_albedo) / std::f32::consts::PI;
                luminance += transmittance * albedo * mu_sun * sun_light(radius, mu_sun);
            }
        }
        luminance
    }

    /// The sun's own colour after the air has had it: what a disc of the sun looks like from
    /// `altitude` when it stands in direction `sun`.
    pub fn sun_transmittance(&self, altitude: f32, sun: Vec3) -> Vec3 {
        let r = self.planet_radius + altitude.max(0.0);
        self.transmittance(r, sun.normalize_or(Vec3::Y).y)
    }

    /// The irradiance a surface facing `normal` receives from the whole sky, not counting the
    /// sun itself: what lights the shadows.
    ///
    /// The bake and the tests both want one number for "how bright is it out", and this is it.
    pub fn sky_irradiance(&self, altitude: f32, sun: Vec3, normal: Vec3) -> Vec3 {
        let normal = normal.normalize_or(Vec3::Y);
        // Any two axes across the normal; which is which only spins the samples about it.
        let helper = match normal.y.abs() > 0.9 {
            true => Vec3::X,
            false => Vec3::Y,
        };
        let tangent = helper.cross(normal).normalize_or(Vec3::X);
        let bitangent = normal.cross(tangent);
        let mut total = Vec3::ZERO;
        let samples = 64;
        for i in 0..samples {
            // Cosine-weighted directions over the hemisphere, which is the weighting the
            // integral wants, so every sample counts the same.
            let t = (i as f32 + 0.5) / samples as f32;
            let radius = t.sqrt();
            let phi = i as f32 * std::f32::consts::PI * (3.0 - 5f32.sqrt());
            let direction = tangent * (radius * phi.cos())
                + bitangent * (radius * phi.sin())
                + normal * (1.0 - t).max(0.0).sqrt();
            total += self.radiance(altitude, direction, sun);
        }
        total * std::f32::consts::PI / samples as f32
    }
}

/// The transmittance table's size: the ray's direction, then its height.
const TRANSMITTANCE_TABLE: (usize, usize) = (128, 32);
/// The multiple-scattering table's size: the sun's height in the sky, then the altitude.
const MULTIPLE_TABLE: (usize, usize) = (32, 32);

/// An [`Atmosphere`] with its two inner integrals worked out once, as tables: what survives
/// a ray out of the air, and the light that has bounced more than once.
///
/// [`Atmosphere::radiance`] takes both integrals afresh at every step of every ray, which is
/// about a million steps a direction. That is the right price for a reference the GPU is
/// checked against, and far too much for a picture: six thumbnails of a few thousand pixels
/// each are minutes of it. The tables are the ones the renderer builds on the GPU (Hillaire's
/// transmittance and multiple-scattering LUTs), a few milliseconds to fill, and a ray through
/// them agrees with the reference to about a percent.
#[derive(Debug, Clone)]
pub struct AtmosphereTables {
    air: Atmosphere,
    transmittance: Vec<Vec3>,
    multiple: Vec<Vec3>,
}

impl AtmosphereTables {
    pub fn new(air: &Atmosphere) -> Self {
        let mut tables = Self {
            air: *air,
            transmittance: Vec::with_capacity(TRANSMITTANCE_TABLE.0 * TRANSMITTANCE_TABLE.1),
            multiple: Vec::with_capacity(MULTIPLE_TABLE.0 * MULTIPLE_TABLE.1),
        };
        // Bruneton's mapping: a row is a height, and along it the ray runs from straight up
        // to grazing the horizon, evenly in the distance it travels to the top of the air.
        // Rays into the ground are not in the table: they arrive with nothing.
        let (bottom, top) = (air.planet_radius, air.top_radius());
        let horizon = tables.horizon();
        for row in 0..TRANSMITTANCE_TABLE.1 {
            let rho = horizon * row as f32 / (TRANSMITTANCE_TABLE.1 - 1) as f32;
            let r = (rho * rho + bottom * bottom).sqrt();
            let (least, most) = (top - r, rho + horizon);
            for column in 0..TRANSMITTANCE_TABLE.0 {
                let x = column as f32 / (TRANSMITTANCE_TABLE.0 - 1) as f32;
                let distance = least + x * (most - least);
                let mu = match distance > 0.0 {
                    true => (least * (top + r) - distance * distance) / (2.0 * r * distance),
                    false => 1.0,
                };
                let value = air.transmittance_along(r, mu.clamp(-1.0, 1.0), distance.max(0.0));
                tables.transmittance.push(value);
            }
        }
        for row in 0..MULTIPLE_TABLE.1 {
            let r = bottom + air.atmosphere_height * row as f32 / (MULTIPLE_TABLE.1 - 1) as f32;
            for column in 0..MULTIPLE_TABLE.0 {
                let mu_sun = -1.0 + 2.0 * column as f32 / (MULTIPLE_TABLE.0 - 1) as f32;
                let value = air
                    .multiple_scattering_through(r, mu_sun, &|r, mu| tables.transmittance(r, mu));
                tables.multiple.push(value);
            }
        }
        tables
    }

    /// How far a ray grazing the ground travels from there to the top of the air.
    fn horizon(&self) -> f32 {
        (self.air.atmosphere_height * (self.air.top_radius() + self.air.planet_radius))
            .max(0.0)
            .sqrt()
    }

    /// [`Atmosphere::transmittance`], from the table.
    pub fn transmittance(&self, r: f32, mu: f32) -> Vec3 {
        let (bottom, top) = (self.air.planet_radius, self.air.top_radius());
        if hits_ground(r, mu, bottom) {
            return Vec3::ZERO;
        }
        let r = r.clamp(bottom, top);
        let horizon = self.horizon();
        let rho = ((r - bottom) * (r + bottom)).max(0.0).sqrt();
        let (least, most) = (top - r, rho + horizon);
        let distance = distance_to_top(r, mu, top);
        let x = match most > least {
            true => (distance - least) / (most - least),
            false => 0.0,
        };
        bilinear(
            &self.transmittance,
            TRANSMITTANCE_TABLE,
            x,
            rho / horizon.max(1e-6),
        )
    }

    /// [`Atmosphere::multiple_scattering`], from the table.
    pub fn multiple_scattering(&self, r: f32, mu_sun: f32) -> Vec3 {
        let altitude = (r - self.air.planet_radius) / self.air.atmosphere_height.max(1e-6);
        bilinear(&self.multiple, MULTIPLE_TABLE, mu_sun * 0.5 + 0.5, altitude)
    }

    /// [`Atmosphere::radiance`], through the tables.
    pub fn radiance(&self, altitude: f32, view: Vec3, sun: Vec3) -> Vec3 {
        self.air.radiance_through(
            altitude,
            view,
            sun,
            &|r, mu| self.transmittance(r, mu),
            &|r, mu| self.multiple_scattering(r, mu),
        )
    }
}

/// A table read between its four nearest entries; `u` and `v` run from 0 at the first entry
/// of a row and of a column to 1 at the last.
fn bilinear(table: &[Vec3], (width, height): (usize, usize), u: f32, v: f32) -> Vec3 {
    let x = u.clamp(0.0, 1.0) * (width - 1) as f32;
    let y = v.clamp(0.0, 1.0) * (height - 1) as f32;
    let (column, row) = ((x as usize).min(width - 2), (y as usize).min(height - 2));
    let (fx, fy) = (x - column as f32, y - row as f32);
    let at = |column: usize, row: usize| table[row * width + column];
    let low = at(column, row).lerp(at(column + 1, row), fx);
    let high = at(column, row + 1).lerp(at(column + 1, row + 1), fx);
    low.lerp(high, fy)
}

/// The analytic integral of in-scattering over one step, rather than a rectangle: the light
/// scattered in is itself attenuated across the step, and over a step of several kilometres
/// that difference is visible. Hillaire's `S_int`.
fn integrate(in_scatter: Vec3, extinction: Vec3, segment: Vec3) -> Vec3 {
    let axis = |scatter: f32, extinction: f32, segment: f32| {
        if extinction <= 1e-9 {
            return 0.0;
        }
        scatter * (1.0 - segment) / extinction
    };
    Vec3::new(
        axis(in_scatter.x, extinction.x, segment.x),
        axis(in_scatter.y, extinction.y, segment.y),
        axis(in_scatter.z, extinction.z, segment.z),
    )
}

/// How much of a beam air scatters into an angle whose cosine is `cos_theta`. Even forwards and
/// backwards, half as much sideways: Rayleigh's own result, and the reason the sky is brighter
/// near the sun and opposite it than at ninety degrees.
pub fn rayleigh_phase(cos_theta: f32) -> f32 {
    3.0 / (16.0 * std::f32::consts::PI) * (1.0 + cos_theta * cos_theta)
}

/// The Henyey-Greenstein phase function: a lobe pointing forwards by `g`. Aerosols are strongly
/// forward-scattering, which is why haze glows around the sun rather than evenly.
pub fn henyey_greenstein(cos_theta: f32, g: f32) -> f32 {
    let g = g.clamp(-0.99, 0.99);
    let denominator = 1.0 + g * g - 2.0 * g * cos_theta;
    (1.0 - g * g) / (4.0 * std::f32::consts::PI * denominator.max(1e-4).powf(1.5))
}

/// Whether a ray from radius `r` at cosine `mu` runs into the planet.
fn hits_ground(r: f32, mu: f32, planet_radius: f32) -> bool {
    mu < 0.0 && r * r * (mu * mu - 1.0) + planet_radius * planet_radius >= 0.0
}

/// How far the ray travels before it leaves the atmosphere.
fn distance_to_top(r: f32, mu: f32, top_radius: f32) -> f32 {
    let discriminant = r * r * (mu * mu - 1.0) + top_radius * top_radius;
    (-r * mu + discriminant.max(0.0).sqrt()).max(0.0)
}

/// How far it travels before it hits the ground.
fn distance_to_ground(r: f32, mu: f32, planet_radius: f32) -> f32 {
    let discriminant = r * r * (mu * mu - 1.0) + planet_radius * planet_radius;
    (-r * mu - discriminant.max(0.0).sqrt()).max(0.0)
}

/// The radius of a point `t` along a ray that left radius `r` at cosine `mu`.
fn radius_at(r: f32, mu: f32, t: f32) -> f32 {
    (t * t + 2.0 * r * mu * t + r * r).max(0.0).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sun_at(elevation_degrees: f32) -> Vec3 {
        let radians = elevation_degrees.to_radians();
        Vec3::new(radians.cos(), radians.sin(), 0.0)
    }

    #[test]
    fn the_zenith_is_blue_and_the_horizon_at_sunset_is_red() {
        let air = Atmosphere::default();
        let noon = air.radiance(0.0, Vec3::Y, sun_at(90.0));
        assert!(
            noon.z > noon.y && noon.y > noon.x,
            "the midday zenith is blue: {noon:?}"
        );
        // Looking at the setting sun, the light has come through the whole depth of the air,
        // which takes the blue out of it first.
        let sunset = air.radiance(0.0, sun_at(1.0), sun_at(0.0));
        assert!(
            sunset.x > sunset.z,
            "the sun on the horizon is red: {sunset:?}"
        );
    }

    #[test]
    fn transmittance_falls_with_the_path_through_the_air() {
        let air = Atmosphere::default();
        let up = air.transmittance(air.planet_radius, 1.0);
        let slant = air.transmittance(air.planet_radius, 0.1);
        assert!(up.x > 0.9, "straight up is nearly clear: {up:?}");
        assert!(
            slant.x < up.x && slant.z < up.z,
            "a low sun travels further through more air: {up:?} -> {slant:?}"
        );
        assert!(slant.z < slant.x, "and it loses its blue first: {slant:?}");
        // A ray into the ground arrives with nothing.
        assert_eq!(air.transmittance(air.planet_radius + 1.0, -1.0), Vec3::ZERO);
    }

    #[test]
    fn the_sky_dims_as_the_sun_sets() {
        let air = Atmosphere::default();
        let mut last = f32::MAX;
        for elevation in [90.0, 60.0, 30.0, 10.0, 0.0] {
            let irradiance = air.sky_irradiance(0.0, sun_at(elevation), Vec3::Y);
            let total = irradiance.x + irradiance.y + irradiance.z;
            assert!(
                total < last,
                "the sky at {elevation} degrees is dimmer than the step before: {total}"
            );
            assert!(total > 0.0, "and it is never dark while the sun is up");
            last = total;
        }
    }

    #[test]
    fn a_higher_camera_sees_a_darker_sky() {
        let air = Atmosphere::default();
        let sun = sun_at(45.0);
        let ground = air.radiance(0.0, Vec3::Y, sun);
        let high = air.radiance(30.0, Vec3::Y, sun);
        assert!(
            high.length() < ground.length(),
            "thirty kilometres up there is less air overhead to scatter: {ground:?} -> {high:?}"
        );
    }

    /// The tables are the reference's own integrals at a resolution: a ray through them is
    /// the reference's ray to a few percent, in every part of the sky a picture shows.
    #[test]
    fn the_tables_agree_with_the_integrals() {
        let air = Atmosphere::default();
        let tables = AtmosphereTables::new(&air);
        for (r, mu) in [
            (air.planet_radius, 1.0),
            (air.planet_radius, 0.1),
            (air.planet_radius + 0.5, 0.0),
            (air.planet_radius + 12.0, -0.02),
            (air.planet_radius + 60.0, 0.4),
        ] {
            let (exact, table) = (air.transmittance(r, mu), tables.transmittance(r, mu));
            assert!(
                (exact - table).abs().max_element() < 0.01,
                "transmittance at {r}, {mu}: {exact:?} against {table:?}"
            );
        }
        assert_eq!(
            tables.transmittance(air.planet_radius + 1.0, -1.0),
            Vec3::ZERO,
            "a ray into the ground arrives with nothing, table or no table"
        );
        for (altitude, view, sun) in [
            (0.0, Vec3::Y, sun_at(90.0)),
            (0.0, Vec3::Y, sun_at(12.0)),
            (0.2, sun_at(3.0), sun_at(12.0)),
            (0.2, Vec3::new(-0.6, 0.4, 0.7), sun_at(40.0)),
            (0.0, sun_at(1.0), sun_at(0.0)),
            (5.0, Vec3::new(0.3, 0.05, -0.95), sun_at(-2.0)),
        ] {
            let exact = air.radiance(altitude, view, sun);
            let table = tables.radiance(altitude, view, sun);
            let scale = exact.max_element().max(1e-4);
            assert!(
                (exact - table).abs().max_element() < 0.04 * scale,
                "radiance at {altitude} km towards {view:?}: {exact:?} against {table:?}"
            );
        }
    }

    #[test]
    fn multiple_scattering_only_adds_light() {
        let air = Atmosphere::default();
        let factor = air.multiple_scattering(air.planet_radius, 0.5);
        assert!(factor.x >= 0.0 && factor.y >= 0.0 && factor.z >= 0.0);
        assert!(
            factor.length() > 0.0,
            "a sunlit sky has bounced light in it: {factor:?}"
        );
    }
}
