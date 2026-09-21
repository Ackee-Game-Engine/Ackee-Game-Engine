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
//! The renderer has the same model in WGSL ([`crates/ackee_render/src/shaders/atmosphere.wgsl`])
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
        let distance = distance_to_top(r, mu, self.top_radius());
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
            let (order, transfer) = self.second_order(r, direction, sun);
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
    fn second_order(&self, r: f32, direction: Vec3, sun: Vec3) -> (Vec3, Vec3) {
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
            let sun_transmittance = self.transmittance(radius, mu_sun);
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
                luminance += transmittance * albedo * mu_sun * self.transmittance(radius, mu_sun);
            }
        }
        (luminance, transfer)
    }

    /// The radiance arriving from `view` at a point `altitude` kilometres up, with the sun in
    /// direction `sun`, for a sun of unit irradiance. Y is up in all three.
    ///
    /// This is the number the sky-view table holds, and the one the tests compare.
    pub fn radiance(&self, altitude: f32, view: Vec3, sun: Vec3) -> Vec3 {
        let r = self.planet_radius + altitude.max(0.0);
        let view = view.normalize_or(Vec3::Y);
        let sun = sun.normalize_or(Vec3::Y);
        let mu = view.y;
        let ground = hits_ground(r, mu, self.planet_radius);
        let distance = match ground {
            true => distance_to_ground(r, mu, self.planet_radius),
            false => distance_to_top(r, mu, self.top_radius()),
        };
        // No air to look through. A ray that ends on the ground still ends on it, though:
        // standing at sea level and looking down, the distance is zero and what is seen is the
        // ground, not nothing.
        if distance <= 0.0 && !ground {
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
            let sun_transmittance = self.transmittance(radius, mu_sun);
            // What the sun puts into this direction directly, by each phase function...
            let single =
                (rayleigh * rayleigh_phase + Vec3::splat(mie * mie_phase)) * sun_transmittance;
            // ...and what has already bounced, which does not care which way it is going.
            let multi = (rayleigh + Vec3::splat(mie)) * self.multiple_scattering(radius, mu_sun);
            luminance += transmittance * integrate(single + multi, extinction, segment);
            transmittance *= segment;
        }
        if ground {
            let radius = radius_at(r, mu, distance);
            let up = (Vec3::Y * r + view * distance) / radius;
            let mu_sun = up.dot(sun);
            if mu_sun > 0.0 {
                let albedo = Vec3::from(self.ground_albedo) / std::f32::consts::PI;
                luminance += transmittance * albedo * mu_sun * self.transmittance(radius, mu_sun);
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

/// How far it travels before it hits the ground: the nearer root of the ray against the
/// planet, as the product of the two over the farther.
///
/// The obvious form, `-r mu - sqrt(discriminant)`, subtracts two numbers near `r` to get one
/// near the camera's height, and a camera at sea level has no height: what was left was the
/// rounding of forty million, a metre either way and the sign of it a matter of chance. The
/// farther root is a sum and loses nothing, and the product of the roots is `r^2 - R^2`, which
/// written as a difference of radii is exact where it matters: on the ground it is zero.
fn distance_to_ground(r: f32, mu: f32, planet_radius: f32) -> f32 {
    let discriminant = r * r * (mu * mu - 1.0) + planet_radius * planet_radius;
    let farther = -r * mu + discriminant.max(0.0).sqrt();
    let product = (r - planet_radius).max(0.0) * (r + planet_radius);
    product / farther.max(1e-6)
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

    /// From sea level every downward ray meets the ground where it starts, and what it sees is
    /// the ground in the sun.
    ///
    /// The distance used to be the difference of two numbers near the planet's radius, which at
    /// no height at all is rounding: a metre either way, and where it rounded to nothing the
    /// ray saw nothing. Neighbouring directions came out black and lit by turns, which banded
    /// the sky under the horizon and, through the aerial-perspective froxels, put squares of
    /// sunlight on the floor of a closed room.
    #[test]
    fn looking_down_from_sea_level_sees_the_ground_in_every_direction() {
        let air = Atmosphere::default();
        let sun = sun_at(42.0);
        let lit = Vec3::from(air.ground_albedo) / std::f32::consts::PI
            * sun.y
            * air.transmittance(air.planet_radius, sun.y);
        for step in 1..=200 {
            // From just under the horizon to straight down, finely enough to land on both
            // sides of whatever the rounding does.
            let mu = -(step as f32) / 200.0;
            assert_eq!(
                distance_to_ground(air.planet_radius, mu, air.planet_radius),
                0.0,
                "the ground is underfoot at a cosine of {mu}"
            );
            let view = Vec3::new(0.0, mu, -(1.0 - mu * mu).max(0.0).sqrt());
            let seen = air.radiance(0.0, view, sun);
            assert!(
                (seen - lit).abs().max_element() <= lit.max_element() * 1e-3,
                "at a cosine of {mu} the ground is {lit:?} and the ray saw {seen:?}"
            );
        }
        // And with some height to lose, the stable form is still the distance: straight down
        // from a kilometre up is a kilometre.
        let down = distance_to_ground(air.planet_radius + 1.0, -1.0, air.planet_radius);
        assert!(
            (down - 1.0).abs() < 1e-3,
            "a kilometre up is a kilometre down: {down}"
        );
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
