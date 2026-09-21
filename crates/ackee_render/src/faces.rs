//! Skin, eyes and teeth: the surfaces a face is made of.
//!
//! Everything else in this renderer shades a surface light bounces off. A face does not work
//! that way. Skin is a stack of translucent layers with a rough oil film over it, an eye is a
//! clear dome with a patterned disc suspended behind it, and a tooth is a glassy shell over
//! something that glows when a torch is held under it. Shade any of them as metallic-roughness
//! PBR and it reads as painted plastic, however good the maps are.
//!
//! So they are not new pipelines. Phase 19 settled that argument for the layered material and
//! the roadmap's risk note says it plainly -- uniform flags, not pipelines -- and the reason is
//! that a permutation costs a shader variant on every pass a draw appears in: forward, four
//! cascades, the pre-pass, the motion pass. A face has five materials and would cost five sets
//! of those. Instead a material carries a [`SurfaceKind`] in its uniform and the forward shader
//! branches on it, the way it already branches on which extension layers a material has.
//!
//! The maps are the layered material's own slots, renamed. A WebGL2-class device is promised
//! sixteen sampled textures a fragment stage and Phase 19 spent all sixteen of them, so a pore
//! normal that wanted a seventeenth would be a pore normal the Downlevel tier could not have.
//! Every map here rides in a slot a skin or an eye material was never going to use for what it
//! was named after: a face has no clearcoat and no emissive, so those are the pores and the
//! region mask. [`SurfaceKind`] says which, and the table in `docs/book/src/rendering.md`
//! spells it out for an artist.

/// What a material is a surface *of*.
///
/// [`Standard`](SurfaceKind::Standard) is every material written before this existed: the
/// forward shader's character branch is skipped entirely and the frame is the frame it always
/// was, byte for byte. The rest select the branch and give the repurposed texture slots their
/// meaning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SurfaceKind {
    /// Metallic-roughness with the Phase 19 layers over it.
    #[default]
    Standard,
    /// Skin: subsurface scattering, a dual-lobe specular, pores, wrinkles and peach fuzz.
    Skin,
    /// An eye: the iris seen through a refracting cornea, with a limbus, a caustic, veins and
    /// a pupil that dilates with the light.
    Eye,
    /// Teeth: a short scattering profile, and darker towards the back of the mouth.
    Teeth,
    /// The wet strip where the lid meets the eye: specular only, fully smooth, alpha blended.
    Tearline,
    /// A shell over the eye that darkens what is behind it, softening the contact shadow the
    /// lid casts. It writes no colour of its own, only how much of the eye survives.
    EyeOcclusion,
}

impl SurfaceKind {
    /// What the shader reads. A number rather than a bit pattern, for the reason the layer
    /// flags are: `f32::from_bits(2)` is a subnormal and a GPU that flushes subnormals reads
    /// it as nothing at all.
    pub(crate) fn code(self) -> f32 {
        match self {
            Self::Standard => 0.0,
            Self::Skin => 1.0,
            Self::Eye => 2.0,
            Self::Teeth => 3.0,
            Self::Tearline => 4.0,
            Self::EyeOcclusion => 5.0,
        }
    }

    /// Whether this kind takes over the emissive, clearcoat and sheen slots. A standard
    /// material's layer flags are derived from whether those maps are set, and a face's maps
    /// are not those layers however much they share a binding.
    pub(crate) fn repurposes_slots(self) -> bool {
        self != Self::Standard
    }

    /// Whether the surface is one of the eye's three primitives, which share their parameters.
    pub fn is_eye(self) -> bool {
        matches!(self, Self::Eye | Self::Tearline | Self::EyeOcclusion)
    }
}

/// How many wrinkle normal maps one skin material blends.
///
/// Three is what a face wants and what one texture holds: the maps are stacked in the rows of
/// a single image so they cost one binding rather than three, and a fourth row would halve the
/// resolution of the other three for a brow that does not need one.
pub const WRINKLE_MAPS: usize = 3;

/// Skin.
///
/// The defaults are a bare face with no maps at all: the dual lobe and the specular occlusion
/// are on, because they are shading rather than content, and everything a map drives is off.
/// A material that sets none of these still scatters and still has two specular lobes, which
/// is the difference between skin and a plastic ball of the same colour.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SkinParams {
    /// The second specular lobe's roughness, as a multiple of the first's.
    ///
    /// Skin's specular is a thin oil film over a much rougher surface and does not fit one GGX
    /// lobe: `roughness` is the film's, tight and wet, and this is the broad skirt the rough
    /// layer under it puts around it. Two lobes fit the measurements (d'Eon and Luebke's skin
    /// chapter; Weyrich's face scans) where one never does, and the skirt is what a single lobe
    /// can only get by being rough all over, which loses the wet point of light in the middle.
    pub lobe_ratio: f32,
    /// How much of the specular is the broad lobe. 0.15 against the film's 0.85, which is
    /// where the published fits land.
    pub lobe_mix: f32,
    /// How many times the pore normal tiles across the base UVs.
    pub micro_tiling: f32,
    /// How strongly the pore normal counts, 0 to 1.
    pub micro_strength: f32,
    /// How far away, in metres, the pores have faded out entirely.
    ///
    /// A pore map tiled two dozen times over a face is far below a pixel by the time the face
    /// is across a room, and a normal map below a pixel is noise that crawls. It fades with
    /// distance instead, which costs nothing at the range it was never visible at.
    pub micro_fade: f32,
    /// How strongly the cavity factor (the occlusion map's green) darkens the specular in the
    /// creases. Cavity is not ambient occlusion: it is the small stuff -- a pore, the line
    /// beside the nose -- and it darkens the highlight rather than the ambient.
    pub cavity_strength: f32,
    /// How strongly ambient occlusion and the shading normal darken the specular reflection of
    /// the environment, 0 to 1.
    pub specular_occlusion: f32,
    /// Peach fuzz: the weight of the sheen lobe over the skin. The vellus hair on a cheek is
    /// invisible face on and a bright rim at a grazing angle, which is what the bias below is.
    pub fuzz: f32,
    /// How sharply the fuzz is confined to grazing angles. Higher is tighter to the silhouette.
    pub fuzz_bias: f32,
    /// What each channel of the region mask does to the roughness, as a multiplier.
    ///
    /// A forehead and a nose are shinier than a cheek and a cheek is shinier than a lip, and a
    /// roughness map that says so per texel is a map an artist has to paint. A mask with a
    /// region in each channel plus four numbers says the same thing and can be tuned at
    /// runtime. The order is the mask's own: red, green, blue, alpha.
    pub region_roughness: [f32; 4],
    /// How strongly the wrinkle normals count once their weights have driven them.
    pub wrinkle_strength: f32,
}

impl Default for SkinParams {
    fn default() -> Self {
        Self {
            lobe_ratio: 2.5,
            lobe_mix: 0.15,
            micro_tiling: 24.0,
            micro_strength: 0.0,
            micro_fade: 2.0,
            cavity_strength: 1.0,
            specular_occlusion: 1.0,
            fuzz: 0.0,
            fuzz_bias: 3.0,
            region_roughness: [1.0; 4],
            wrinkle_strength: 1.0,
        }
    }
}

/// An eye, and the tearline and occlusion shells around it.
///
/// The lengths are in the mesh's UV units rather than in metres, because what the shader has to
/// offset is a UV and an eyeball is close enough to a sphere that the two are proportional over
/// the iris. `iris_depth` is the one exception worth naming: it is the depth of the anterior
/// chamber expressed in the same UV units, so it scales with the eye rather than with the
/// world.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EyeParams {
    /// How far behind the cornea the iris plane sits, in UV units. A human anterior chamber is
    /// about 3 mm deep over an 11.7 mm cornea, so a shade under a third of the iris radius.
    pub iris_depth: f32,
    /// The cornea's index of refraction. 1.376 is the measured value for the human cornea;
    /// the aqueous humour behind it is 1.336, close enough that one interface is the whole
    /// effect.
    pub cornea_ior: f32,
    /// Where the iris sits in the mesh's UVs, and how big it is: the centre, then the radius
    /// at which the iris meets the sclera.
    pub iris_centre: [f32; 2],
    pub iris_radius: f32,
    /// How wide the dark ring at the iris's edge is, in UV units. The limbus is where the
    /// cornea meets the sclera and the tissue is thickest, so it reads as a soft dark band
    /// however light the eye is.
    pub limbus_width: f32,
    /// The pupil radius the iris texture was painted with, as a fraction of `iris_radius`.
    /// Dilating warps the texture's own pupil to whatever radius the light asks for, so the
    /// shader has to be told where it started.
    pub texture_pupil: f32,
    /// The narrowest and widest the pupil goes, as a fraction of `iris_radius`. A human pupil
    /// runs from about 1 mm to 8 mm against a 6 mm iris radius, which is where these come from.
    pub pupil_min: f32,
    pub pupil_max: f32,
    /// A fixed pupil, as a fraction of `iris_radius`, for a shot that wants one. `None` lets
    /// the light decide.
    pub pupil_override: Option<f32>,
    /// How brightly the light focused through the cornea falls on the far side of the iris.
    pub caustic: f32,
    /// How strongly the vein map darkens and reddens the sclera.
    pub veins: f32,
    /// [`SurfaceKind::EyeOcclusion`] only: how much of what is behind the shell survives at
    /// the darkest point, 0 to 1.
    pub occlusion_strength: f32,
}

impl Default for EyeParams {
    fn default() -> Self {
        Self {
            iris_depth: 0.09,
            cornea_ior: 1.376,
            iris_centre: [0.5, 0.5],
            iris_radius: 0.3,
            limbus_width: 0.04,
            texture_pupil: 0.35,
            pupil_min: 0.17,
            pupil_max: 0.66,
            pupil_override: None,
            caustic: 0.6,
            veins: 0.0,
            occlusion_strength: 0.6,
        }
    }
}

/// Teeth.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TeethParams {
    /// How much darker the back of the mouth is than the front, 0 to 1.
    ///
    /// A tooth scatters, and a molar behind a closed lip scatters light that is not there.
    /// Without this the back of the mouth glows, which is the single thing that gives a
    /// digital head away in a wide shot.
    pub back_darkening: f32,
    /// Where along the second UV coordinate the darkening begins and where it is complete. The
    /// convention is that v grows towards the back of the mouth, which is how a dental scan
    /// unwraps.
    pub gradient: [f32; 2],
}

impl Default for TeethParams {
    fn default() -> Self {
        Self {
            back_darkening: 0.75,
            gradient: [0.35, 0.95],
        }
    }
}

/// One wrinkle map and what drives it.
///
/// A brow furrows because a brow morph fired, not because a slider somewhere says "furrow".
/// The material names the shape by the name the model gave it, the renderer looks that name up
/// in the model's morph list once, at upload, exactly as a primitive's own targets are looked
/// up, and every frame afterwards the weight is an index rather than a string.
#[derive(Debug, Clone, PartialEq)]
pub struct WrinkleDrive {
    /// Which of the [`WRINKLE_MAPS`] rows of the wrinkle texture this drives.
    pub map: usize,
    /// The morph target's name, as [`ackee_asset::ModelData::morph_names`] spells it.
    pub morph: String,
    /// What the weight is multiplied by on its way to the map. A brow that creases before the
    /// shape is halfway takes a gain above one.
    pub gain: f32,
}

/// A wrinkle drive with its name already resolved, which is what a material keeps.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct ResolvedWrinkle {
    /// The model-level morph slot, or `None` for a drive whose name no model had.
    pub slot: Option<u32>,
    pub gain: f32,
}

/// The pupil, and the light it is adapting to.
///
/// The eye is not a camera and does not stop down because the photographer said so: the pupil
/// follows the light that is actually there, and it follows it slowly. So this is driven by the
/// scene's own key luminance rather than by the exposure the image is developed at -- a face
/// lit by one candle has wide pupils whether the shot is exposed for the candle or for the
/// window behind it.
///
/// Adaptation is a first-order filter over the frame's clamped time step, which is what the
/// auto-exposure meter does and for the same reason: a replay stepped at a fixed rate settles
/// on the same pupil every run, and a hitch cannot blow it open.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PupilAdaptation {
    /// Where the pupil is now, 0 (fully constricted) to 1 (fully dilated).
    openness: f32,
    /// Whether it has ever been advanced. The first frame snaps rather than starting wide and
    /// closing over a second nobody asked for.
    started: bool,
}

/// The longest step adaptation is advanced by, in seconds.
const MAX_PUPIL_STEP: f32 = 1.0 / 15.0;

/// How fast the pupil closes and opens, per second. Constriction is much the faster of the
/// two, as it is in a real iris: the sphincter is quick and the dilator is slow.
const PUPIL_CONSTRICT_SPEED: f32 = 3.0;
const PUPIL_DILATE_SPEED: f32 = 0.8;

/// The scene luminance, in the renderer's own light unit, at which the pupil is fully open and
/// at which it is fully shut. Two and a half decades apart, which is roughly the range a human
/// pupil covers before the retina takes over.
const PUPIL_DARK: f32 = 0.02;
const PUPIL_BRIGHT: f32 = 6.0;

impl Default for PupilAdaptation {
    fn default() -> Self {
        Self {
            openness: 1.0,
            started: false,
        }
    }
}

impl PupilAdaptation {
    /// Advances towards the pupil `luminance` asks for and returns where it now is.
    pub fn advance(&mut self, luminance: f32, delta: f32) -> f32 {
        let target = Self::target(luminance);
        if !self.started {
            self.started = true;
            self.openness = target;
            return self.openness;
        }
        let speed = if target < self.openness {
            PUPIL_CONSTRICT_SPEED
        } else {
            PUPIL_DILATE_SPEED
        };
        let step = delta.clamp(0.0, MAX_PUPIL_STEP);
        self.openness += (target - self.openness) * (1.0 - (-step * speed).exp());
        self.openness = self.openness.clamp(0.0, 1.0);
        self.openness
    }

    /// Where the pupil settles under a given key luminance: shut in the bright, open in the
    /// dark, and logarithmic in between, because that is how the light itself is measured.
    fn target(luminance: f32) -> f32 {
        let l = luminance.max(1e-6);
        let t = (l.log2() - PUPIL_DARK.log2()) / (PUPIL_BRIGHT.log2() - PUPIL_DARK.log2());
        1.0 - t.clamp(0.0, 1.0)
    }

    /// Forgets where it was, so the next frame snaps. A cut is not something to adapt across.
    pub fn reset(&mut self) {
        self.started = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bright_scene_shuts_the_pupil_and_a_dark_one_opens_it() {
        assert!(PupilAdaptation::target(0.001) > 0.99);
        assert!(PupilAdaptation::target(100.0) < 0.01);
        // And the middle is monotonic, which is what keeps the dilation from flickering as a
        // light moves.
        let mut previous = 2.0;
        for step in 0..20 {
            let luminance = 0.01 * 2f32.powi(step);
            let target = PupilAdaptation::target(luminance);
            assert!(target <= previous, "{luminance}: {target} after {previous}");
            previous = target;
        }
    }

    #[test]
    fn the_pupil_snaps_on_its_first_frame_and_adapts_afterwards() {
        let mut pupil = PupilAdaptation::default();
        // The first frame is where the light is, not where the default was.
        assert!(pupil.advance(100.0, 1.0 / 60.0) < 0.01);
        // And a sudden darkness is arrived at over time rather than at once.
        let after_one = pupil.advance(0.001, 1.0 / 60.0);
        assert!(after_one > 0.0 && after_one < 0.2, "{after_one}");
        let mut settled = after_one;
        for _ in 0..600 {
            settled = pupil.advance(0.001, 1.0 / 60.0);
        }
        assert!(settled > 0.99, "{settled}");
    }

    /// The whole model is a pure function of the steps it was given, which is what lets a test
    /// compare two runs of a scene and a replay reproduce a shot.
    #[test]
    fn two_runs_of_the_same_steps_give_the_same_pupil() {
        let run = || {
            let mut pupil = PupilAdaptation::default();
            let mut history = Vec::new();
            for frame in 0..90 {
                let luminance = if frame < 45 { 4.0 } else { 0.05 };
                history.push(pupil.advance(luminance, 1.0 / 60.0));
            }
            history
        };
        assert_eq!(run(), run());
    }

    /// A hitch is a long frame, not a cut: adaptation is clamped so a stalled frame cannot
    /// carry the pupil the whole way in one step.
    #[test]
    fn a_long_frame_advances_no_further_than_a_clamped_one() {
        let mut hitched = PupilAdaptation::default();
        hitched.advance(4.0, 1.0 / 60.0);
        let mut steady = hitched;
        let long = hitched.advance(0.01, 10.0);
        let clamped = steady.advance(0.01, MAX_PUPIL_STEP);
        assert!((long - clamped).abs() < 1e-6, "{long} against {clamped}");
    }
}
