//! The sliders the creator offers, and the shapes behind them.
//!
//! A slider runs -1 to 1 and is carried by one or two morph targets: `body.height+` and, where
//! the two directions are not each other's mirror, `body.height-`. A slider with no `-` target
//! applies its `+` target at a negative weight, which is exactly the opposite shape; a slider
//! that has one — weight and muscle, where being thin is not being heavy backwards — applies
//! the authored shape instead.
//!
//! Every shape is a **displacement field**: a function from a point in the figure's model
//! space to the metres that point moves. It is never a scale on a joint. Two consequences
//! matter. Vertices that share a position get the same displacement, wherever they came from,
//! so the seam the head and the neck share stays shut; and a shape can be evaluated on a mesh
//! that was not the one it was authored on, which is what lets an outfit and a groom follow
//! the body without knowing anything about it.
//!
//! Each slider also names a [`Region`], and the displacement is multiplied by that region's
//! weight at the vertex ([`crate::base::HumanBase::regions`]). That is the region blending the
//! roadmap asks for: a face slider has faded to nothing by the neck seam and a body slider has
//! faded to nothing by the jaw, so widening the hips never reshapes the chin.

use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::figure::{EYE, HEAD_CENTRE, mirror};
use crate::surface::{curve, falloff, smoothstep};

/// Which part of the body a slider is allowed to move.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Region {
    /// The head, fading to nothing at the neck seam.
    Face,
    /// Everything below the jaw, fading to nothing before it.
    Body,
    /// The whole figure. Height is the one shape that must reach both ends at once.
    Whole,
}

/// Which panel of the creator a slider belongs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Group {
    Body,
    Face,
}

impl Group {
    /// The prefix its targets are named with: `body.` or `face.`.
    pub fn prefix(self) -> &'static str {
        match self {
            Self::Body => "body",
            Self::Face => "face",
        }
    }
}

/// One slider of the base.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Slider {
    pub name: &'static str,
    /// What the editor writes beside it.
    pub label: &'static str,
    pub group: Group,
    pub region: Region,
    /// Whether the slider has a `-` target of its own, rather than running its `+` target
    /// backwards.
    pub two_sided: bool,
}

impl Slider {
    /// The name of one of the slider's morph targets, `body.height+` and the like.
    pub fn target(&self, negative: bool) -> String {
        format!(
            "{}.{}{}",
            self.group.prefix(),
            self.name,
            if negative { '-' } else { '+' }
        )
    }
}

/// Every slider of the generated base, in the order the editor lists them.
pub const SLIDERS: [Slider; 16] = [
    Slider {
        name: "height",
        label: "Height",
        group: Group::Body,
        region: Region::Whole,
        two_sided: false,
    },
    Slider {
        name: "weight",
        label: "Weight",
        group: Group::Body,
        region: Region::Body,
        two_sided: true,
    },
    Slider {
        name: "muscle",
        label: "Muscle",
        group: Group::Body,
        region: Region::Body,
        two_sided: true,
    },
    Slider {
        name: "shoulderWidth",
        label: "Shoulder width",
        group: Group::Body,
        region: Region::Body,
        two_sided: false,
    },
    Slider {
        name: "hipWidth",
        label: "Hip width",
        group: Group::Body,
        region: Region::Body,
        two_sided: false,
    },
    Slider {
        name: "legLength",
        label: "Leg length",
        group: Group::Body,
        region: Region::Body,
        two_sided: false,
    },
    Slider {
        name: "headSize",
        label: "Head size",
        group: Group::Body,
        region: Region::Face,
        two_sided: false,
    },
    Slider {
        name: "jawWidth",
        label: "Jaw width",
        group: Group::Face,
        region: Region::Face,
        two_sided: false,
    },
    Slider {
        name: "chinLength",
        label: "Chin length",
        group: Group::Face,
        region: Region::Face,
        two_sided: false,
    },
    Slider {
        name: "noseLength",
        label: "Nose length",
        group: Group::Face,
        region: Region::Face,
        two_sided: false,
    },
    Slider {
        name: "noseWidth",
        label: "Nose width",
        group: Group::Face,
        region: Region::Face,
        two_sided: false,
    },
    Slider {
        name: "eyeSize",
        label: "Eye size",
        group: Group::Face,
        region: Region::Face,
        two_sided: false,
    },
    Slider {
        name: "eyeSpacing",
        label: "Eye spacing",
        group: Group::Face,
        region: Region::Face,
        two_sided: false,
    },
    Slider {
        name: "lipFullness",
        label: "Lip fullness",
        group: Group::Face,
        region: Region::Face,
        two_sided: false,
    },
    Slider {
        name: "cheekbones",
        label: "Cheekbones",
        group: Group::Face,
        region: Region::Face,
        two_sided: true,
    },
    Slider {
        name: "browHeight",
        label: "Brow height",
        group: Group::Face,
        region: Region::Face,
        two_sided: false,
    },
];

/// Sliders a base may carry that the generated figure cannot draw.
///
/// The generated figure is arithmetic, and there is no honest arithmetic for "twenty years
/// older" or "more male" — those are shapes somebody measured off people. The MakeHuman base
/// has both, as macro targets, so the creator needs to know their labels and their panels
/// without [`SLIDERS`] growing entries that [`field`] would have to answer for. A base says
/// which sliders it has by the morph targets it carries; this table only says what to call
/// them.
pub const EXTRA_SLIDERS: [Slider; 2] = [
    Slider {
        name: "gender",
        label: "Gender",
        group: Group::Body,
        region: Region::Whole,
        two_sided: true,
    },
    Slider {
        name: "age",
        label: "Age",
        group: Group::Body,
        region: Region::Whole,
        two_sided: true,
    },
];

/// The slider of that name, if any base has one.
pub fn slider(name: &str) -> Option<&'static Slider> {
    SLIDERS
        .iter()
        .chain(EXTRA_SLIDERS.iter())
        .find(|s| s.name == name)
}

/// The slider of that name the *generated* figure has, which is the set [`field`] answers for.
pub fn generated(name: &str) -> Option<&'static Slider> {
    SLIDERS.iter().find(|s| s.name == name)
}

// ----- The shapes ---------------------------------------------------------------------------

/// Where the body's axis is at a height, so that "outward" means away from the figure rather
/// than away from the origin.
fn radial(p: Vec3) -> Vec3 {
    Vec3::new(p.x, 0.0, p.z - 0.004).normalize_or(Vec3::NEG_Z)
}

/// How much flesh a height carries, which is what the weight and muscle shapes ride on.
fn girth(y: f32) -> f32 {
    curve(
        &[
            (0.04, 0.0),
            (0.30, 0.20),
            (0.62, 0.45),
            (0.88, 0.95),
            (1.06, 1.00),
            (1.26, 0.72),
            (1.40, 0.38),
            (1.52, 0.0),
        ],
        y,
    )
}

/// The displacement a slider's `+` target (or its `-` target, when it has one) applies at `p`,
/// before the region weight multiplies it.
pub fn field(name: &str, negative: bool, p: Vec3) -> Vec3 {
    let q = p - HEAD_CENTRE;
    let side = if p.x < 0.0 { -1.0f32 } else { 1.0 };
    let mirrored = Vec3::new(q.x.abs(), q.y, q.z);
    match name {
        // A three and a half per cent stretch: about six centimetres at the crown.
        "height" => Vec3::Y * (p.y * 0.035),
        "weight" if !negative => {
            let amount = girth(p.y) * 0.032;
            // A belly that comes forward as well as out, since flesh is not a cylinder.
            let belly = 0.016
                * falloff((p - Vec3::new(0.0, 1.000, -0.090)).length(), 0.170)
                * smoothstep(0.0, -0.02, p.z);
            radial(p) * amount + Vec3::NEG_Z * belly
        }
        "weight" => {
            // Thin is not heavy backwards: the limbs draw in less than the trunk, and the
            // waist hollows above the hip bone.
            let amount = girth(p.y) * 0.020 + 0.009 * falloff((p.y - 1.040).abs(), 0.140);
            radial(p) * -amount
        }
        "muscle" if !negative => {
            let mut delta = Vec3::ZERO;
            for (anchor, reach, amount) in MUSCLES {
                for at in [Vec3::new(-anchor.x, anchor.y, anchor.z), anchor] {
                    delta += radial(p) * (amount * falloff(p.distance(at), reach));
                }
            }
            delta
        }
        "muscle" => {
            let mut delta = Vec3::ZERO;
            for (anchor, reach, amount) in MUSCLES {
                for at in [Vec3::new(-anchor.x, anchor.y, anchor.z), anchor] {
                    delta -= radial(p) * (amount * 0.55 * falloff(p.distance(at), reach * 1.2));
                }
            }
            delta
        }
        "shoulderWidth" => {
            // The shoulder band, and everything that hangs off it: the arms move with it
            // rather than shearing away from it. Both stop below the neck and above the
            // knuckles, so the shape has an end.
            let envelope = smoothstep(1.52, 1.44, p.y);
            let band = smoothstep(1.18, 1.32, p.y) * envelope;
            let arm = smoothstep(0.175, 0.205, p.x.abs()) * smoothstep(0.62, 0.74, p.y) * envelope;
            Vec3::X * (side * 0.034 * band.max(arm))
        }
        "hipWidth" => {
            let factor = smoothstep(0.62, 0.86, p.y) * smoothstep(1.10, 0.96, p.y);
            Vec3::X * (side * 0.030 * factor)
        }
        // Everything below the hip joint stretches down; the bake puts the feet back on the
        // ground, so what is left is a longer leg under the same trunk.
        "legLength" => Vec3::Y * ((p.y - 0.930).min(0.0) * 0.11),
        // A plain scale about the head's centre, held flat over the whole skull so that the
        // head grows evenly, and let go of before it reaches the shoulders.
        "headSize" => {
            let to_centre = p - HEAD_CENTRE;
            to_centre * (0.08 * smoothstep(0.34, 0.22, to_centre.length()))
        }
        "jawWidth" => {
            let mask = falloff((q.y + 0.072).abs(), 0.058) * smoothstep(0.060, -0.020, q.z);
            Vec3::X * (side * 0.010 * mask)
        }
        "chinLength" => {
            Vec3::NEG_Y * (0.011 * falloff((q - Vec3::new(0.0, -0.1015, -0.050)).length(), 0.048))
        }
        "noseLength" => {
            Vec3::NEG_Z * (0.009 * falloff((q - Vec3::new(0.0, -0.030, -0.095)).length(), 0.034))
        }
        "noseWidth" => {
            let at = falloff(
                (mirrored - Vec3::new(0.0180, -0.0400, -0.082)).length(),
                0.024,
            );
            Vec3::X * (side * 0.005 * at)
        }
        "eyeSize" => {
            let mut delta = Vec3::ZERO;
            for eye in [EYE, mirror(EYE)] {
                let to_eye = q - eye;
                delta += to_eye * (0.18 * falloff(to_eye.length(), 0.028));
            }
            delta
        }
        "eyeSpacing" => {
            let mut delta = Vec3::ZERO;
            for eye in [EYE, mirror(EYE)] {
                let to_eye = q - eye;
                delta += Vec3::X * (eye.x.signum() * 0.006 * falloff(to_eye.length(), 0.036));
            }
            delta
        }
        "lipFullness" => {
            let roll = |centre: Vec3, half_width: f32, height: f32| {
                falloff(
                    ((q - centre) / Vec3::new(half_width, height, 0.034)).length(),
                    1.0,
                )
            };
            let upper = roll(Vec3::new(0.0, -0.0665, -0.060), 0.028, 0.0110);
            let lower = roll(Vec3::new(0.0, -0.0790, -0.058), 0.026, 0.0120);
            Vec3::new(
                0.0,
                0.0018 * upper - 0.0018 * lower,
                -0.0038 * (upper + lower),
            )
        }
        "cheekbones" if !negative => {
            let at = falloff(
                (mirrored - Vec3::new(0.0530, -0.0150, -0.0280)).length(),
                0.038,
            );
            Vec3::new(side * 0.0050, 0.0012, -0.0030) * at
        }
        "cheekbones" => {
            // Soft cheeks rather than sharp ones: the hollow under the bone fills instead.
            let at = falloff(
                (mirrored - Vec3::new(0.0475, -0.0520, -0.0310)).length(),
                0.036,
            );
            Vec3::new(side * 0.0035, -0.0008, -0.0028) * at
        }
        "browHeight" => {
            let at = falloff(
                (mirrored - Vec3::new(0.0300, 0.0225, -0.082)).length(),
                0.038,
            );
            Vec3::Y * (0.007 * at)
        }
        _ => Vec3::ZERO,
    }
}

/// Where the muscle slider swells, on the figure's left; each is mirrored to the right.
/// (anchor, reach, metres at full weight)
const MUSCLES: [(Vec3, f32, f32); 6] = [
    // Deltoid, biceps and forearm.
    (Vec3::new(-0.150, 1.385, 0.0), 0.075, 0.011),
    (Vec3::new(-0.190, 1.265, -0.004), 0.080, 0.009),
    (Vec3::new(-0.215, 1.040, 0.0), 0.080, 0.008),
    // Pectoral, thigh and calf.
    (Vec3::new(-0.070, 1.305, -0.090), 0.090, 0.010),
    (Vec3::new(-0.095, 0.790, 0.0), 0.130, 0.010),
    (Vec3::new(-0.101, 0.340, -0.010), 0.090, 0.009),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_slider_has_a_shape_that_does_something_and_stops_somewhere() {
        // A point far outside the figure is untouched by every shape, which is what keeps a
        // face slider off an outfit's hem.
        let far = Vec3::new(3.0, 9.0, -4.0);
        for slider in SLIDERS {
            let mut moved = false;
            for sample in sample_points() {
                let delta = field(slider.name, false, sample);
                assert!(delta.is_finite(), "{}", slider.name);
                moved |= delta.length() > 1e-5;
            }
            assert!(moved, "{} moves nothing", slider.name);
            // Every shape but height's is local: it has stopped well before it leaves the
            // figure, so an outfit's hem or a strand's tip is only moved by what should move
            // it. Height stretches the whole world it is given, which is what it is for.
            if slider.region != Region::Whole {
                assert!(
                    field(slider.name, false, far).length() < 1e-4,
                    "{} reaches too far",
                    slider.name
                );
            }
            if slider.two_sided {
                assert!(
                    sample_points()
                        .into_iter()
                        .any(|p| field(slider.name, true, p).length() > 1e-5),
                    "{} has no `-` shape",
                    slider.name
                );
            }
        }
    }

    #[test]
    fn slider_names_are_distinct_and_findable() {
        let mut names: Vec<&str> = SLIDERS.iter().map(|s| s.name).collect();
        names.sort_unstable();
        let count = names.len();
        names.dedup();
        assert_eq!(names.len(), count);
        assert_eq!(slider("hipWidth").map(|s| s.region), Some(Region::Body));
        assert_eq!(slider("browHeight").map(|s| s.region), Some(Region::Face));
        assert!(slider("nose").is_none());
        assert_eq!(SLIDERS[0].target(false), "body.height+");
        assert_eq!(SLIDERS[1].target(true), "body.weight-");
    }

    fn sample_points() -> Vec<Vec3> {
        let mut points = Vec::new();
        for i in 0..40 {
            let y = i as f32 / 40.0 * 1.75;
            for x in [-0.20f32, -0.05, 0.05, 0.20] {
                points.push(Vec3::new(x, y, -0.06));
                points.push(Vec3::new(x, y, 0.06));
            }
        }
        // The face, where most of the sliders live.
        for i in 0..20 {
            let t = i as f32 / 20.0;
            points.push(HEAD_CENTRE + Vec3::new(0.0, 0.11 - t * 0.22, -0.09));
            points.push(HEAD_CENTRE + Vec3::new(-0.032, 0.05 - t * 0.16, -0.075));
            points.push(HEAD_CENTRE + Vec3::new(0.032, 0.05 - t * 0.16, -0.075));
        }
        points
    }
}
