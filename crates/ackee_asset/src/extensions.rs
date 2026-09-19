//! The glTF material extensions, as one struct.
//!
//! Core glTF describes a metallic-roughness surface: a base colour, how metal it is and how
//! rough. That is one slab of material, and most real surfaces are more than one — a car body
//! is paint under lacquer, a sofa is cloth with fuzz on it, a bottle is glass with something
//! behind it. The extensions are how glTF says so, and this is what Ackee reads of them.
//!
//! Every field here defaults to the value that means "this extension is not present", so a
//! material that uses none of them is exactly the material it was before: that is what makes
//! the byte-identical test possible.

/// The extension values of one material.
///
/// Textures live beside these in [`MaterialData`](crate::MaterialData); this is the factors,
/// which is what a material file writes and what the tests reason about.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MaterialExtensions {
    /// `KHR_materials_clearcoat`: a thin lacquer over the surface, with its own roughness and
    /// its own highlight. Zero is no coat.
    pub clearcoat: f32,
    pub clearcoat_roughness: f32,
    /// `KHR_materials_sheen`: the retroreflective glow cloth has at grazing angles. Black is
    /// no sheen.
    pub sheen_color: [f32; 3],
    pub sheen_roughness: f32,
    /// `KHR_materials_specular`: how much specular reflection a dielectric has, and what
    /// colour it is. One and white is the glTF default.
    pub specular: f32,
    pub specular_color: [f32; 3],
    /// `KHR_materials_ior`: the index of refraction, which decides the specular reflectance of
    /// a dielectric. 1.5 is the glTF default and is what plastic and glass are.
    pub ior: f32,
    /// `KHR_materials_emissive_strength`: a multiplier on the emissive factor, so a material
    /// can emit more than one unit without leaving the 0..1 colour.
    pub emissive_strength: f32,
    /// `KHR_materials_anisotropy`: how stretched the highlight is along the tangent, and which
    /// way the tangent is turned. Zero is isotropic.
    pub anisotropy: f32,
    pub anisotropy_rotation: f32,
    /// `KHR_materials_transmission`: how much light passes through rather than reflecting.
    /// Zero is opaque.
    pub transmission: f32,
    /// `KHR_materials_volume`: how thick the volume behind the surface is in meters, how far
    /// light travels in it before it is attenuated to 1/e, and what colour remains. A
    /// thickness of zero is a thin surface — a window pane — with no volume at all.
    pub thickness: f32,
    pub attenuation_distance: f32,
    pub attenuation_color: [f32; 3],
    /// `KHR_materials_iridescence`: a thin film over the surface, its index of refraction, and
    /// how thick it is in nanometers where the thickness texture is black and where it is
    /// white. Zero is no film.
    pub iridescence: f32,
    pub iridescence_ior: f32,
    pub iridescence_thickness_min: f32,
    pub iridescence_thickness_max: f32,
}

impl Default for MaterialExtensions {
    /// The glTF defaults, which are the values that mean "not present".
    fn default() -> Self {
        Self {
            clearcoat: 0.0,
            clearcoat_roughness: 0.0,
            sheen_color: [0.0; 3],
            sheen_roughness: 0.0,
            specular: 1.0,
            specular_color: [1.0; 3],
            ior: 1.5,
            emissive_strength: 1.0,
            anisotropy: 0.0,
            anisotropy_rotation: 0.0,
            transmission: 0.0,
            thickness: 0.0,
            attenuation_distance: f32::INFINITY,
            attenuation_color: [1.0; 3],
            iridescence: 0.0,
            iridescence_ior: 1.3,
            iridescence_thickness_min: 100.0,
            iridescence_thickness_max: 400.0,
        }
    }
}

impl MaterialExtensions {
    /// Whether the material uses any extension at all.
    ///
    /// A material that does not takes the path it always took, which is what "a scene without
    /// extensions renders byte-identical" means.
    pub fn is_plain(&self) -> bool {
        *self == Self::default()
    }

    /// The normal-incidence reflectance of a dielectric with this index of refraction.
    ///
    /// `((ior - 1) / (ior + 1))²` — 0.04 at the glTF default of 1.5, which is the 0.04 every
    /// metallic-roughness shader has hard-coded.
    pub fn dielectric_f0(&self) -> f32 {
        let ior = self.ior.max(1.0);
        let r = (ior - 1.0) / (ior + 1.0);
        r * r
    }

    /// The attenuation coefficient per meter for each channel, from Beer–Lambert.
    ///
    /// Light travelling `d` meters through the volume comes out at `exp(-sigma d)`. An
    /// attenuation distance of infinity is no attenuation at all.
    pub fn attenuation(&self) -> [f32; 3] {
        if !self.attenuation_distance.is_finite() || self.attenuation_distance <= 0.0 {
            return [0.0; 3];
        }
        self.attenuation_color
            .map(|c| -c.clamp(1e-4, 1.0).ln() / self.attenuation_distance)
    }
}

/// How a texture's coordinates are transformed (`KHR_texture_transform`).
///
/// A transform on a material's map lets one atlas serve many materials, and lets a material
/// scroll or tile a map without a second copy of the image.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextureTransform {
    pub offset: [f32; 2],
    /// Radians, counter-clockwise about the origin.
    pub rotation: f32,
    pub scale: [f32; 2],
}

impl Default for TextureTransform {
    fn default() -> Self {
        Self {
            offset: [0.0; 2],
            rotation: 0.0,
            scale: [1.0; 2],
        }
    }
}

impl TextureTransform {
    pub fn is_identity(&self) -> bool {
        *self == Self::default()
    }

    /// The UV a transform sends `uv` to, as the shader does it.
    pub fn apply(&self, uv: [f32; 2]) -> [f32; 2] {
        let (sin, cos) = self.rotation.sin_cos();
        let scaled = [uv[0] * self.scale[0], uv[1] * self.scale[1]];
        [
            cos * scaled[0] + sin * scaled[1] + self.offset[0],
            -sin * scaled[0] + cos * scaled[1] + self.offset[1],
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_material_with_no_extensions_is_plain() {
        assert!(MaterialExtensions::default().is_plain());
        assert!(
            !MaterialExtensions {
                clearcoat: 1.0,
                ..Default::default()
            }
            .is_plain()
        );
    }

    #[test]
    fn the_default_index_of_refraction_is_the_hard_coded_four_percent() {
        let plain = MaterialExtensions::default();
        assert!(
            (plain.dielectric_f0() - 0.04).abs() < 1e-4,
            "an ior of 1.5 is F0 0.04, got {}",
            plain.dielectric_f0()
        );
        // Diamond reflects far more.
        let diamond = MaterialExtensions {
            ior: 2.417,
            ..plain
        };
        assert!(diamond.dielectric_f0() > 0.17);
        // And an ior of 1 is a surface that does not reflect at all.
        let air = MaterialExtensions { ior: 1.0, ..plain };
        assert!(air.dielectric_f0() < 1e-6);
    }

    #[test]
    fn beer_lambert_attenuates_over_the_attenuation_distance() {
        // Green glass: red and blue are absorbed, green is not.
        let glass = MaterialExtensions {
            attenuation_color: [0.1, 0.9, 0.1],
            attenuation_distance: 1.0,
            ..Default::default()
        };
        let sigma = glass.attenuation();
        // After one attenuation distance, each channel is back to its attenuation colour.
        let after = [0, 1, 2].map(|i| (-sigma[i] * 1.0f32).exp());
        for (i, (got, wanted)) in after.iter().zip(glass.attenuation_color).enumerate() {
            assert!(
                (got - wanted).abs() < 1e-4,
                "channel {i} came out at {got} rather than {wanted}"
            );
        }
        // And green survives further than red does.
        let far = [0, 1, 2].map(|i| (-sigma[i] * 3.0f32).exp());
        assert!(far[1] > far[0] * 10.0, "{far:?}");
        // No attenuation distance is no attenuation.
        assert_eq!(MaterialExtensions::default().attenuation(), [0.0; 3]);
    }

    #[test]
    fn a_texture_transform_scales_then_rotates_then_offsets() {
        let identity = TextureTransform::default();
        assert!(identity.is_identity());
        assert_eq!(identity.apply([0.25, 0.75]), [0.25, 0.75]);

        let tiled = TextureTransform {
            scale: [2.0, 4.0],
            offset: [0.5, 0.0],
            ..Default::default()
        };
        assert_eq!(tiled.apply([0.25, 0.25]), [1.0, 1.0]);

        let turned = TextureTransform {
            rotation: std::f32::consts::FRAC_PI_2,
            ..Default::default()
        };
        let moved = turned.apply([1.0, 0.0]);
        assert!(
            moved[0].abs() < 1e-6 && (moved[1] + 1.0).abs() < 1e-6,
            "{moved:?}"
        );
    }
}
