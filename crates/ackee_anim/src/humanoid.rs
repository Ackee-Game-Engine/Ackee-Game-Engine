//! The Ackee humanoid: the roles a human skeleton's joints play, whatever a tool named them.
//!
//! Free animation comes on many skeletons. Mixamo calls the bone `mixamorig:LeftForeArm`,
//! Blender's Rigify calls it `forearm.L`, Unreal's mannequin `lowerarm_l`, a VRM avatar
//! `leftLowerArm`. They are all the same role, and a clip made for one plays on another once
//! both are described in terms of roles. The role names written to files are the VRM-style
//! camel-case ones (`leftLowerArm`), which is also what the test human's joints are called.
//!
//! "Mixamo-named" here means the naming convention only: recognising a bone name is not
//! redistributing anybody's animation.

use std::fmt;

use ackee_asset::animation::Skeleton;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Side {
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Finger {
    Thumb,
    Index,
    Middle,
    Ring,
    Little,
}

/// A role in the humanoid. The order is parents before children within each chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum HumanoidRole {
    Hips,
    Spine,
    Chest,
    UpperChest,
    Neck,
    Head,
    Jaw,
    Eye(Side),
    Shoulder(Side),
    UpperArm(Side),
    LowerArm(Side),
    Hand(Side),
    /// A finger joint: segment 0 is the one nearest the palm.
    Finger(Side, Finger, u8),
    UpperLeg(Side),
    LowerLeg(Side),
    Foot(Side),
    Toes(Side),
}

const FINGERS: [(Finger, &str); 5] = [
    (Finger::Thumb, "Thumb"),
    (Finger::Index, "Index"),
    (Finger::Middle, "Middle"),
    (Finger::Ring, "Ring"),
    (Finger::Little, "Little"),
];
const SEGMENTS: [&str; 3] = ["Proximal", "Intermediate", "Distal"];

impl fmt::Display for HumanoidRole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let side = |s: &Side| match s {
            Side::Left => "left",
            Side::Right => "right",
        };
        match self {
            Self::Hips => f.write_str("hips"),
            Self::Spine => f.write_str("spine"),
            Self::Chest => f.write_str("chest"),
            Self::UpperChest => f.write_str("upperChest"),
            Self::Neck => f.write_str("neck"),
            Self::Head => f.write_str("head"),
            Self::Jaw => f.write_str("jaw"),
            Self::Eye(s) => write!(f, "{}Eye", side(s)),
            Self::Shoulder(s) => write!(f, "{}Shoulder", side(s)),
            Self::UpperArm(s) => write!(f, "{}UpperArm", side(s)),
            Self::LowerArm(s) => write!(f, "{}LowerArm", side(s)),
            Self::Hand(s) => write!(f, "{}Hand", side(s)),
            Self::Finger(s, finger, segment) => {
                let name = FINGERS
                    .iter()
                    .find(|(candidate, _)| candidate == finger)
                    .map_or("Index", |(_, name)| name);
                let segment = SEGMENTS[usize::from(*segment).min(2)];
                write!(f, "{}{name}{segment}", side(s))
            }
            Self::UpperLeg(s) => write!(f, "{}UpperLeg", side(s)),
            Self::LowerLeg(s) => write!(f, "{}LowerLeg", side(s)),
            Self::Foot(s) => write!(f, "{}Foot", side(s)),
            Self::Toes(s) => write!(f, "{}Toes", side(s)),
        }
    }
}

impl HumanoidRole {
    /// Every role, in order.
    pub fn all() -> Vec<Self> {
        let mut roles = vec![
            Self::Hips,
            Self::Spine,
            Self::Chest,
            Self::UpperChest,
            Self::Neck,
            Self::Head,
            Self::Jaw,
        ];
        for side in [Side::Left, Side::Right] {
            roles.push(Self::Eye(side));
        }
        for side in [Side::Left, Side::Right] {
            roles.extend([
                Self::Shoulder(side),
                Self::UpperArm(side),
                Self::LowerArm(side),
                Self::Hand(side),
            ]);
            for (finger, _) in FINGERS {
                roles.extend((0..3).map(|segment| Self::Finger(side, finger, segment)));
            }
        }
        for side in [Side::Left, Side::Right] {
            roles.extend([
                Self::UpperLeg(side),
                Self::LowerLeg(side),
                Self::Foot(side),
                Self::Toes(side),
            ]);
        }
        roles
    }

    /// The role whose canonical name is `name` (as [`fmt::Display`] writes it).
    pub fn parse(name: &str) -> Option<Self> {
        Self::all()
            .into_iter()
            .find(|role| role.to_string() == name)
    }

    /// The role the bone points at: the next joint of its chain. A retarget lines a bone up
    /// by the direction to this joint. Ends of chains (head, hands' fingers' tips, toes)
    /// have none.
    pub fn points_at(self) -> Option<Self> {
        Some(match self {
            Self::Hips => Self::Spine,
            Self::Spine => Self::Chest,
            Self::Chest => Self::UpperChest,
            Self::UpperChest => Self::Neck,
            Self::Neck => Self::Head,
            Self::Shoulder(s) => Self::UpperArm(s),
            Self::UpperArm(s) => Self::LowerArm(s),
            Self::LowerArm(s) => Self::Hand(s),
            Self::Hand(s) => Self::Finger(s, Finger::Middle, 0),
            Self::Finger(s, finger, segment) if segment < 2 => Self::Finger(s, finger, segment + 1),
            Self::UpperLeg(s) => Self::LowerLeg(s),
            Self::LowerLeg(s) => Self::Foot(s),
            Self::Foot(s) => Self::Toes(s),
            _ => return None,
        })
    }

    /// The role a tool's bone name stands for, across the conventions of Mixamo, Blender
    /// (Rigify and plain `.L`/`.R` names), Unreal's mannequin and VRM.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::from_name_in(name, Dialect::Common)
    }

    /// The same, for a skeleton whose dialect is already known.
    pub fn from_name_in(name: &str, dialect: Dialect) -> Option<Self> {
        if dialect == Dialect::MakeHuman {
            // `Some(None)` is a name the MakeHuman rig has and no role wants — a twist bone, a
            // second neck segment, a face muscle. It must stop here rather than fall through,
            // or the common rules claim `shoulder01.L` as a shoulder on top of `clavicle.L`.
            if let Some(role) = makehuman(name) {
                return role;
            }
        }
        let lower = name.to_ascii_lowercase();
        // Namespaces and rig prefixes: `mixamorig:`, `Armature|`, `DEF-`, `J_Bip_L_`.
        let lower = lower.rsplit([':', '|']).next().unwrap_or(&lower);
        let lower = [
            "mixamorig",
            "def-",
            "def_",
            "org-",
            "j_bip_",
            "j_adj_",
            "bip01_",
            "bip001_",
        ]
        .iter()
        .fold(lower, |rest, prefix| {
            rest.strip_prefix(prefix).unwrap_or(rest)
        });

        let (side, core) = split_side(lower);
        let core: String = core
            .chars()
            .filter(|c| !matches!(c, '_' | '.' | '-' | ' '))
            .collect();
        let (stem, number) = split_number(&core);

        let centred = match (stem, number) {
            ("hips" | "pelvis" | "hip", _) => Some(Self::Hips),
            ("spine", None | Some(0 | 1)) | ("waist" | "abdomen", _) => Some(Self::Spine),
            ("spine", Some(2)) | ("chest", None) => Some(Self::Chest),
            ("spine", Some(_)) | ("upperchest", _) | ("chest", Some(_)) => Some(Self::UpperChest),
            ("neck", _) => Some(Self::Neck),
            ("head", _) => Some(Self::Head),
            ("jaw", _) => Some(Self::Jaw),
            _ => None,
        };
        if side.is_none() {
            return centred;
        }
        let side = side?;
        let limb = match (stem, number) {
            ("eye", _) => Some(Self::Eye(side)),
            ("shoulder" | "clavicle" | "collar", _) => Some(Self::Shoulder(side)),
            ("upperarm" | "arm", _) => Some(Self::UpperArm(side)),
            ("lowerarm" | "forearm", _) => Some(Self::LowerArm(side)),
            ("hand" | "wrist", _) => Some(Self::Hand(side)),
            ("upperleg" | "upleg" | "thigh", _) => Some(Self::UpperLeg(side)),
            ("lowerleg" | "leg" | "shin" | "calf", _) => Some(Self::LowerLeg(side)),
            ("foot" | "ankle", _) => Some(Self::Foot(side)),
            ("toes" | "toe" | "toebase" | "ball", _) => Some(Self::Toes(side)),
            _ => None,
        };
        limb.or_else(|| finger(side, stem, number))
    }
}

/// A naming convention that one bone name cannot be told apart from another's.
///
/// Almost every rig can be recognised a bone at a time, which is what [`HumanoidRole::from_name`]
/// does. MakeHuman's cannot, for one reason: its spine is numbered **from the pelvis up**, so
/// `spine01` is the bone the clavicles hang off and `spine05` is the lumbar one — the exact
/// opposite of Unreal's `spine_01`, which is the lumbar one. The same five characters mean two
/// different bones, and no rule over that name alone can be right for both.
///
/// So the convention is decided once, over the whole skeleton, and every name is then read in
/// it. [`Dialect::detect`] asks for three bones that no other rig in the wild has together.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Dialect {
    /// Mixamo, Rigify, Blender `.L`/`.R`, Unreal's mannequin, VRM.
    #[default]
    Common,
    /// MakeHuman's default rig, and the variants it ships beside it.
    MakeHuman,
}

impl Dialect {
    /// The convention a set of joint names is written in.
    pub fn detect<'a>(names: impl IntoIterator<Item = &'a str>) -> Self {
        let (mut spine05, mut upperarm, mut root) = (false, false, false);
        for name in names {
            spine05 |= name.eq_ignore_ascii_case("spine05");
            upperarm |= name.eq_ignore_ascii_case("upperarm01.L");
            root |= name.eq_ignore_ascii_case("root");
        }
        match spine05 && upperarm && root {
            true => Self::MakeHuman,
            false => Self::Common,
        }
    }

    /// The convention a skeleton is written in.
    pub fn of(skeleton: &Skeleton) -> Self {
        Self::detect(skeleton.joints.iter().map(|joint| joint.name.as_str()))
    }
}

/// MakeHuman's default rig, bone by bone.
///
/// `None` means "not a MakeHuman name, try the usual rules"; `Some(None)` means "a MakeHuman
/// bone that plays no humanoid role", which is most of them — the rig is 163 bones and over
/// fifty of those are face muscles, a tongue and a pair of breasts.
///
/// The choices that are choices rather than transcription:
///
/// - `root` is the hips. MakeHuman's rig has no bone called hips or pelvis at the base of the
///   spine; `pelvis.L` and `pelvis.R` are the two hip helpers that carry the legs.
/// - Of the five spine bones, `spine05` (the lumbar one, at the pelvis), `spine03` and
///   `spine01` (which carries the clavicles) are the spine, the chest and the upper chest. The
///   two in between play no role of their own: there are three roles and five bones.
/// - Of `neck01`, `neck02` and `neck03`, the first is the neck.
/// - `upperarm02`, `lowerarm02`, `upperleg02` and `lowerleg02` are twist bones and take no
///   role, or a clip retargeted onto the arm would be applied to it twice.
/// - `shoulder01.L` sits between the clavicle and the arm and is likewise skipped; the
///   shoulder role is `clavicle.L`, which is the bone a shoulder-shrug curve means.
/// - `toe1-1` — the base of the big toe — is the toes. MakeHuman has no single ball-of-the-foot
///   bone, and five toes of three segments each cannot all be one role.
fn makehuman(name: &str) -> Option<Option<HumanoidRole>> {
    use HumanoidRole as R;
    let (side, core) = match name.rsplit_once('.') {
        Some((core, "L")) => (Some(Side::Left), core),
        Some((core, "R")) => (Some(Side::Right), core),
        _ => (None, name),
    };
    let Some(side) = side else {
        return match core {
            "root" => Some(Some(R::Hips)),
            "spine05" => Some(Some(R::Spine)),
            "spine03" => Some(Some(R::Chest)),
            "spine01" => Some(Some(R::UpperChest)),
            "neck01" => Some(Some(R::Neck)),
            "head" => Some(Some(R::Head)),
            "jaw" => Some(Some(R::Jaw)),
            "spine02" | "spine04" | "neck02" | "neck03" | "special01" | "special03"
            | "special04" | "oris01" | "oris02" | "oris05" | "oris06" | "tongue00" | "tongue01"
            | "tongue02" | "tongue03" | "tongue04" => Some(None),
            _ => None,
        };
    };
    if let Some(finger) = makehuman_finger(side, core) {
        return Some(Some(finger));
    }
    match core {
        "eye" => Some(Some(R::Eye(side))),
        "clavicle" => Some(Some(R::Shoulder(side))),
        "upperarm01" => Some(Some(R::UpperArm(side))),
        "lowerarm01" => Some(Some(R::LowerArm(side))),
        "wrist" => Some(Some(R::Hand(side))),
        "upperleg01" => Some(Some(R::UpperLeg(side))),
        "lowerleg01" => Some(Some(R::LowerLeg(side))),
        "foot" => Some(Some(R::Foot(side))),
        "toe1-1" => Some(Some(R::Toes(side))),
        "shoulder01" | "upperarm02" | "lowerarm02" | "upperleg02" | "lowerleg02" | "pelvis"
        | "breast" => Some(None),
        _ if MAKEHUMAN_UNUSED
            .iter()
            .any(|prefix| core.starts_with(prefix)) =>
        {
            Some(None)
        }
        _ => None,
    }
}

/// The families of MakeHuman bone that no humanoid role wants: the other toes, the palm, the
/// face muscles and the tongue.
const MAKEHUMAN_UNUSED: [&str; 10] = [
    "toe",
    "metacarpal",
    "special",
    "oris",
    "oculi",
    "levator",
    "orbicularis",
    "risorius",
    "temporalis",
    "tongue",
];

/// `finger<N>-<S>`: the thumb is 1 and the little finger 5, and the segment counts from the
/// palm.
fn makehuman_finger(side: Side, core: &str) -> Option<HumanoidRole> {
    let (number, segment) = core.strip_prefix("finger")?.split_once('-')?;
    let finger = match number {
        "1" => Finger::Thumb,
        "2" => Finger::Index,
        "3" => Finger::Middle,
        "4" => Finger::Ring,
        "5" => Finger::Little,
        _ => return None,
    };
    let segment: u8 = segment.parse().ok()?;
    Some(HumanoidRole::Finger(side, finger, segment.clamp(1, 3) - 1))
}

/// The side a name carries as a prefix (`left`, `l_`) or a suffix (`.l`, `_r`, `-l`), and
/// the name without it.
fn split_side(name: &str) -> (Option<Side>, &str) {
    for (prefix, side) in [("left", Side::Left), ("right", Side::Right)] {
        if let Some(rest) = name.strip_prefix(prefix) {
            return (Some(side), rest);
        }
        if let Some(rest) = name.strip_suffix(prefix) {
            return (Some(side), rest);
        }
    }
    for (letter, side) in [('l', Side::Left), ('r', Side::Right)] {
        for separator in ['_', '.', '-', ' '] {
            let prefix = format!("{letter}{separator}");
            if let Some(rest) = name.strip_prefix(prefix.as_str()) {
                return (Some(side), rest);
            }
            let suffix = format!("{separator}{letter}");
            if let Some(rest) = name.strip_suffix(suffix.as_str()) {
                return (Some(side), rest);
            }
        }
    }
    (None, name)
}

/// A trailing number and the name before it: `index01` is (`index`, 1).
fn split_number(name: &str) -> (&str, Option<u32>) {
    let stem = name.trim_end_matches(|c: char| c.is_ascii_digit());
    (stem, name[stem.len()..].parse().ok())
}

fn finger(side: Side, stem: &str, number: Option<u32>) -> Option<HumanoidRole> {
    // Segment words (VRM) or numbers (everyone else, counted from 1, Rigify from 01).
    let (stem, segment) = ["proximal", "intermediate", "distal"]
        .iter()
        .enumerate()
        .find_map(|(i, word)| {
            stem.strip_suffix(word)
                .map(|rest| (rest, Some(i as u32 + 1)))
        })
        .unwrap_or((stem, number));
    let stem = stem.strip_prefix("hand").unwrap_or(stem);
    let stem = stem
        .strip_prefix('f')
        .filter(|rest| is_finger(rest))
        .unwrap_or(stem);
    let finger = match stem {
        "thumb" => Finger::Thumb,
        "index" | "pointer" => Finger::Index,
        "middle" => Finger::Middle,
        "ring" => Finger::Ring,
        "little" | "pinky" | "pinkie" => Finger::Little,
        _ => return None,
    };
    let segment = segment.unwrap_or(1).clamp(1, 3) as u8 - 1;
    Some(HumanoidRole::Finger(side, finger, segment))
}

fn is_finger(stem: &str) -> bool {
    matches!(
        stem,
        "thumb" | "index" | "pointer" | "middle" | "ring" | "little" | "pinky" | "pinkie"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use HumanoidRole as R;

    #[test]
    fn the_same_bone_is_recognised_under_every_convention() {
        let left_forearm = R::LowerArm(Side::Left);
        for name in [
            "mixamorig:LeftForeArm",
            "forearm.L",
            "DEF-forearm.L",
            "lowerarm_l",
            "leftLowerArm",
            "J_Bip_L_LowerArm",
            "Armature|LeftForeArm",
        ] {
            assert_eq!(R::from_name(name), Some(left_forearm), "{name}");
        }
        let cases = [
            ("mixamorig:Hips", R::Hips),
            ("pelvis", R::Hips),
            ("Spine", R::Spine),
            ("mixamorig:Spine1", R::Spine),
            ("spine_02", R::Chest),
            ("mixamorig:Spine2", R::Chest),
            ("spine_03", R::UpperChest),
            ("upperChest", R::UpperChest),
            ("mixamorig:RightUpLeg", R::UpperLeg(Side::Right)),
            ("thigh_r", R::UpperLeg(Side::Right)),
            ("mixamorig:RightLeg", R::LowerLeg(Side::Right)),
            ("shin.R", R::LowerLeg(Side::Right)),
            ("calf_r", R::LowerLeg(Side::Right)),
            ("mixamorig:LeftToeBase", R::Toes(Side::Left)),
            ("ball_l", R::Toes(Side::Left)),
            ("clavicle_r", R::Shoulder(Side::Right)),
            ("mixamorig:LeftArm", R::UpperArm(Side::Left)),
            ("upper_arm.L", R::UpperArm(Side::Left)),
            (
                "mixamorig:LeftHandIndex1",
                R::Finger(Side::Left, Finger::Index, 0),
            ),
            ("f_index.02.L", R::Finger(Side::Left, Finger::Index, 1)),
            ("index_03_l", R::Finger(Side::Left, Finger::Index, 2)),
            ("leftIndexDistal", R::Finger(Side::Left, Finger::Index, 2)),
            ("pinky_01_r", R::Finger(Side::Right, Finger::Little, 0)),
            ("thumb.01.R", R::Finger(Side::Right, Finger::Thumb, 0)),
            ("leftEye", R::Eye(Side::Left)),
            ("jaw", R::Jaw),
        ];
        for (name, role) in cases {
            assert_eq!(R::from_name(name), Some(role), "{name}");
        }
        for name in ["helper003", "face12", "ik_hand_gun", "root", "Armature"] {
            assert_eq!(R::from_name(name), None, "{name}");
        }
    }

    #[test]
    fn canonical_names_round_trip_and_chains_end() {
        let roles = R::all();
        assert_eq!(roles.len(), 7 + 2 + 2 * (4 + 15) + 2 * 4);
        for role in &roles {
            assert_eq!(R::parse(&role.to_string()), Some(*role));
            assert_eq!(R::from_name(&role.to_string()), Some(*role), "{role}");
        }
        assert_eq!(R::Head.points_at(), None);
        assert_eq!(
            R::Hand(Side::Left).points_at(),
            Some(R::Finger(Side::Left, Finger::Middle, 0))
        );
    }
}
