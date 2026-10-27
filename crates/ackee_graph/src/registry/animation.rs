//! The pose nodes of animation graphs, as one table.
//!
//! Every entry names a host function, its input pins with their defaults, and the settings the
//! editor's panel edits. A node compiles to a single [`Host::call_native`](crate::vm::Host)
//! whose first argument is the node's own id, so the host can keep that node's state — a clip
//! player's playback time — from one tick to the next. Adding a pose node in a later milestone
//! (inverse kinematics, look-at, a face layer) is one entry here plus the host's side of it.
//!
//! A pose pin carries a handle, never a pose: running the graph builds a small expression tree
//! in the host, which then evaluates only what the output pose reaches, so an inactive state's
//! clip is never sampled.

use std::collections::BTreeMap;

use ackee_reflect::PropertyValue;
use ackee_scene::format::PropertyLiteral;

use super::{AnimOp, NodeDef, NodeKind, NodeOp, PinDef, PinDir, PinKind, ResolveError, invalid};

/// One input pin of a pose node.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AnimPin {
    pub name: &'static str,
    pub value: AnimValue,
}

/// What an input pin carries, with the value it has when nothing is connected.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AnimValue {
    Pose,
    Bool(bool),
    F32(f32),
    Vec2([f32; 2]),
    Vec3([f32; 3]),
    Text(&'static str),
}

/// A setting of a pose node: configuration the panel edits rather than a pin, because it is a
/// list or names another part of the asset.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AnimSetting {
    pub name: &'static str,
    pub what: SettingKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingKind {
    /// A list of `(clip: "walk", position: 0.0)`: two constant arguments, the clip names and
    /// their positions along the axis.
    Samples1D,
    /// A list of `(clip: "walk", position: (1.0, 0.0))`: the clip names and their points.
    Samples2D,
    /// The name of one of the asset's state machines: one constant argument, after which the
    /// compiler passes the states' poses and the transitions' conditions as two arrays.
    Machine,
    /// A list of `(clip: "run", looping: true)`: two constant arguments, the clip names and
    /// whether each loops. An empty list is every clip the character has, each looping.
    Clips,
}

/// A pose node: what it looks like on the canvas and what it asks of the host.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AnimationNode {
    /// The registry key, `anim.<Name>`.
    pub key: &'static str,
    pub title: &'static str,
    pub category: &'static str,
    /// The host function, or `None` for the rest pose, which is the constant handle 0 and
    /// needs no call.
    pub native: Option<&'static str>,
    pub settings: &'static [AnimSetting],
    pub pins: &'static [AnimPin],
    /// An impure node takes an execution wire and produces no pose. Only `Output Pose` is.
    pub impure: bool,
}

const fn pose(name: &'static str) -> AnimPin {
    AnimPin {
        name,
        value: AnimValue::Pose,
    }
}

const fn weight(name: &'static str, default: f32) -> AnimPin {
    AnimPin {
        name,
        value: AnimValue::F32(default),
    }
}

/// The sync group a clip or blend space plays in; empty is none. Last, so a graph written
/// before groups passes the same arguments in the same places.
const SYNC_GROUP: AnimPin = AnimPin {
    name: "SyncGroup",
    value: AnimValue::Text(""),
};

const fn point(name: &'static str, default: [f32; 3]) -> AnimPin {
    AnimPin {
        name,
        value: AnimValue::Vec3(default),
    }
}

const fn named(name: &'static str, default: &'static str) -> AnimPin {
    AnimPin {
        name,
        value: AnimValue::Text(default),
    }
}

/// Every animation node this build knows, in catalog order.
pub fn animation_nodes() -> &'static [AnimationNode] {
    const ANIMATION: &str = "Animation";
    const BLENDING: &str = "Animation|Blending";
    // Phase 65b: corrections of the pose in the character's model space, in the manner of
    // Unreal's Control Rig but as pose nodes, so they blend, layer and sit in states like
    // any other.
    const RIG: &str = "Animation|Rig";
    static NODES: &[AnimationNode] = &[
        AnimationNode {
            key: "anim.Clip",
            title: "Clip Player",
            category: ANIMATION,
            native: Some("anim.clip"),
            settings: &[],
            pins: &[
                AnimPin {
                    name: "Clip",
                    value: AnimValue::Text(""),
                },
                weight("Speed", 1.0),
                AnimPin {
                    name: "Looping",
                    value: AnimValue::Bool(true),
                },
                weight("Start", 0.0),
                SYNC_GROUP,
            ],
            impure: false,
        },
        AnimationNode {
            key: "anim.BlendSpace1D",
            title: "Blend Space 1D",
            category: ANIMATION,
            native: Some("anim.blend_space_1d"),
            settings: &[AnimSetting {
                name: "samples",
                what: SettingKind::Samples1D,
            }],
            pins: &[weight("X", 0.0), weight("Speed", 1.0), SYNC_GROUP],
            impure: false,
        },
        AnimationNode {
            key: "anim.BlendSpace2D",
            title: "Blend Space 2D",
            category: ANIMATION,
            native: Some("anim.blend_space_2d"),
            settings: &[AnimSetting {
                name: "samples",
                what: SettingKind::Samples2D,
            }],
            pins: &[
                AnimPin {
                    name: "Point",
                    value: AnimValue::Vec2([0.0, 0.0]),
                },
                weight("Speed", 1.0),
                SYNC_GROUP,
            ],
            impure: false,
        },
        AnimationNode {
            key: "anim.Blend",
            title: "Blend",
            category: BLENDING,
            native: Some("anim.blend"),
            settings: &[],
            pins: &[pose("A"), pose("B"), weight("Alpha", 0.0)],
            impure: false,
        },
        AnimationNode {
            key: "anim.LayeredBlend",
            title: "Layered Blend",
            category: BLENDING,
            native: Some("anim.layer"),
            settings: &[],
            pins: &[
                pose("Base"),
                pose("Layer"),
                weight("Weight", 1.0),
                AnimPin {
                    name: "MaskRoot",
                    value: AnimValue::Text(""),
                },
            ],
            impure: false,
        },
        // Where gameplay's montages play (Phase 42d): the pose passed through, with any
        // montage played into the slot of this name layered over it below the mask root.
        AnimationNode {
            key: "anim.Slot",
            title: "Slot",
            category: BLENDING,
            native: Some("anim.slot"),
            settings: &[],
            pins: &[
                pose("Source"),
                AnimPin {
                    name: "Slot",
                    value: AnimValue::Text("UpperBody"),
                },
                AnimPin {
                    name: "MaskRoot",
                    value: AnimValue::Text(""),
                },
            ],
            impure: false,
        },
        AnimationNode {
            key: "anim.Additive",
            title: "Additive",
            category: BLENDING,
            native: Some("anim.additive"),
            settings: &[],
            pins: &[pose("Base"), pose("Additive"), weight("Weight", 1.0)],
            impure: false,
        },
        AnimationNode {
            key: "anim.StateMachine",
            title: "State Machine",
            category: ANIMATION,
            native: Some("anim.state_machine"),
            settings: &[AnimSetting {
                name: "machine",
                what: SettingKind::Machine,
            }],
            pins: &[],
            impure: false,
        },
        AnimationNode {
            key: "anim.MotionMatch",
            title: "Motion Match",
            category: ANIMATION,
            native: Some("anim.motion_match"),
            settings: &[AnimSetting {
                name: "clips",
                what: SettingKind::Clips,
            }],
            pins: &[
                // The velocity wanted on the ground and the way to face, x and z of the
                // character's own space; a zero facing faces along the velocity.
                AnimPin {
                    name: "Velocity",
                    value: AnimValue::Vec2([0.0, 0.0]),
                },
                AnimPin {
                    name: "Facing",
                    value: AnimValue::Vec2([0.0, 0.0]),
                },
                // Ask for the velocity the entity is moving at instead of `Velocity`.
                AnimPin {
                    name: "FromController",
                    value: AnimValue::Bool(false),
                },
                weight("Interval", 0.1),
                weight("Bias", 0.1),
                weight("Blend", 0.2),
            ],
            impure: false,
        },
        AnimationNode {
            key: "anim.RagdollBlend",
            title: "Ragdoll Blend",
            category: BLENDING,
            native: Some("anim.ragdoll_blend"),
            settings: &[],
            pins: &[pose("Pose"), weight("Weight", 0.0)],
            impure: false,
        },
        AnimationNode {
            key: "anim.FullBodyIk",
            title: "Full Body IK",
            category: RIG,
            native: Some("anim.full_body_ik"),
            settings: &[],
            pins: &[
                pose("Source"),
                point("Hips", [0.0, 1.0, 0.0]),
                weight("HipsWeight", 0.0),
                point("Head", [0.0, 1.6, 0.0]),
                weight("HeadWeight", 0.0),
                point("LeftHand", [0.3, 1.0, 0.3]),
                weight("LeftHandWeight", 0.0),
                point("RightHand", [-0.3, 1.0, 0.3]),
                weight("RightHandWeight", 0.0),
                point("LeftFoot", [0.1, 0.0, 0.0]),
                weight("LeftFootWeight", 0.0),
                point("RightFoot", [-0.1, 0.0, 0.0]),
                weight("RightFootWeight", 0.0),
                AnimPin {
                    name: "PinFeet",
                    value: AnimValue::Bool(true),
                },
            ],
            impure: false,
        },
        AnimationNode {
            key: "anim.SplineIk",
            title: "Spline IK",
            category: RIG,
            native: Some("anim.spline_ik"),
            settings: &[],
            pins: &[
                pose("Source"),
                named("Root", ""),
                named("Tip", ""),
                point("Target", [0.0, 0.0, 0.0]),
                weight("Weight", 1.0),
            ],
            impure: false,
        },
        AnimationNode {
            key: "anim.Aim",
            title: "Aim",
            category: RIG,
            native: Some("anim.aim"),
            settings: &[],
            pins: &[
                pose("Source"),
                named("Joint", ""),
                point("Axis", [0.0, 0.0, 1.0]),
                point("Target", [0.0, 1.5, 2.0]),
                weight("Weight", 1.0),
            ],
            impure: false,
        },
        AnimationNode {
            key: "anim.Constraint",
            title: "Constraint",
            category: RIG,
            native: Some("anim.constraint"),
            settings: &[],
            pins: &[
                pose("Source"),
                // Parent, Point, Orient or Copy.
                named("Kind", "Parent"),
                named("Joint", ""),
                named("Target", ""),
                weight("Weight", 1.0),
            ],
            impure: false,
        },
        AnimationNode {
            key: "anim.Spring",
            title: "Spring",
            category: RIG,
            native: Some("anim.spring"),
            settings: &[],
            pins: &[
                pose("Source"),
                named("Root", ""),
                named("Tip", ""),
                weight("Stiffness", 0.2),
                weight("Damping", 0.1),
                weight("Gravity", 9.81),
                weight("Weight", 1.0),
            ],
            impure: false,
        },
        // Phase 80c: motion matching from a database file, or from the one a chooser table
        // picks by the graph's parameters.
        AnimationNode {
            key: "anim.MotionMatchDatabase",
            title: "Motion Match Database",
            category: ANIMATION,
            native: Some("anim.motion_match_database"),
            settings: &[],
            pins: &[
                // A `*.mmdb.ron` or a `*.chooser.ron` the character lists.
                named("Database", ""),
                AnimPin {
                    name: "Velocity",
                    value: AnimValue::Vec2([0.0, 0.0]),
                },
                AnimPin {
                    name: "Facing",
                    value: AnimValue::Vec2([0.0, 0.0]),
                },
                AnimPin {
                    name: "FromController",
                    value: AnimValue::Bool(false),
                },
                weight("Interval", 0.1),
                weight("Bias", 0.1),
                weight("Blend", 0.2),
            ],
            impure: false,
        },
        // Phase 80f: the smaller items.
        AnimationNode {
            key: "anim.AimOffset",
            title: "Aim Offset",
            category: BLENDING,
            native: Some("anim.aim_offset"),
            settings: &[AnimSetting {
                name: "samples",
                what: SettingKind::Samples2D,
            }],
            pins: &[
                pose("Base"),
                AnimPin {
                    name: "Point",
                    value: AnimValue::Vec2([0.0, 0.0]),
                },
                // The clip whose first frame is the pose looking straight ahead.
                named("Reference", ""),
                weight("Weight", 1.0),
            ],
            impure: false,
        },
        AnimationNode {
            key: "anim.DistanceMatch",
            title: "Distance Match",
            category: ANIMATION,
            native: Some("anim.distance_match"),
            settings: &[],
            pins: &[
                named("Clip", ""),
                // Metres left to go for a stop, metres come for a start.
                weight("Distance", 0.0),
                AnimPin {
                    name: "Start",
                    value: AnimValue::Bool(false),
                },
            ],
            impure: false,
        },
        AnimationNode {
            key: "anim.OrientationWarp",
            title: "Orientation Warp",
            category: RIG,
            native: Some("anim.orientation_warp"),
            settings: &[],
            pins: &[pose("Source"), weight("Angle", 0.0), weight("Weight", 1.0)],
            impure: false,
        },
        AnimationNode {
            key: "anim.SlopeWarp",
            title: "Slope Warp",
            category: RIG,
            native: Some("anim.slope_warp"),
            settings: &[],
            pins: &[
                pose("Source"),
                point("Normal", [0.0, 1.0, 0.0]),
                weight("Weight", 1.0),
            ],
            impure: false,
        },
        AnimationNode {
            key: "anim.RestPose",
            title: "Rest Pose",
            category: ANIMATION,
            native: None,
            settings: &[],
            pins: &[],
            impure: false,
        },
        AnimationNode {
            key: "anim.Output",
            title: "Output Pose",
            category: ANIMATION,
            native: Some("anim.output"),
            settings: &[],
            pins: &[pose("Pose")],
            impure: true,
        },
    ];
    NODES
}

/// The native of the `Output Pose` node, which the compiler and validation both single out.
pub const OUTPUT_NATIVE: &str = "anim.output";

/// The name of the pose output pin every pose node but `Output Pose` has.
pub const POSE_OUT: &str = "Pose";

/// The node with this key, if there is one.
pub fn find(key: &str) -> Option<&'static AnimationNode> {
    animation_nodes().iter().find(|n| n.key == key)
}

/// The settings a freshly placed node starts with, so the catalog offers something that
/// resolves.
pub fn default_settings(node: &AnimationNode) -> BTreeMap<String, PropertyLiteral> {
    node.settings
        .iter()
        .map(|setting| {
            let value = match setting.what {
                SettingKind::Samples1D => sample_literal(&[("", 0.0)]),
                SettingKind::Samples2D => PropertyLiteral::List(vec![PropertyLiteral::Map(
                    [
                        ("clip".to_owned(), PropertyLiteral::Text(String::new())),
                        (
                            "position".to_owned(),
                            PropertyLiteral::Vector(vec![0.0, 0.0]),
                        ),
                    ]
                    .into_iter()
                    .collect(),
                )]),
                // A placeholder name: the catalog offers one entry per state machine the
                // asset has, and compiling says so when the name matches none of them.
                SettingKind::Machine => PropertyLiteral::Text("Machine".to_owned()),
                // Every clip the character has.
                SettingKind::Clips => PropertyLiteral::List(Vec::new()),
            };
            (setting.name.to_owned(), value)
        })
        .collect()
}

/// A 1D samples setting, for defaults and tests.
pub fn sample_literal(samples: &[(&str, f64)]) -> PropertyLiteral {
    PropertyLiteral::List(
        samples
            .iter()
            .map(|(clip, position)| {
                PropertyLiteral::Map(
                    [
                        ("clip".to_owned(), PropertyLiteral::Text((*clip).to_owned())),
                        ("position".to_owned(), PropertyLiteral::Number(*position)),
                    ]
                    .into_iter()
                    .collect(),
                )
            })
            .collect(),
    )
}

fn pin_kind(value: AnimValue) -> PinKind {
    use ackee_reflect::TypeDesc;
    match value {
        AnimValue::Pose => PinKind::Pose,
        AnimValue::Bool(_) => PinKind::Value(TypeDesc::Bool),
        AnimValue::F32(_) => PinKind::Value(TypeDesc::F32),
        AnimValue::Vec2(_) => PinKind::Value(TypeDesc::Vec2),
        AnimValue::Vec3(_) => PinKind::Value(TypeDesc::Vec3),
        AnimValue::Text(_) => PinKind::Value(TypeDesc::String),
    }
}

fn pin_default(value: AnimValue) -> Option<PropertyValue> {
    Some(match value {
        AnimValue::Pose => return None,
        AnimValue::Bool(b) => PropertyValue::Bool(b),
        AnimValue::F32(v) => PropertyValue::F32(v),
        AnimValue::Vec2(v) => PropertyValue::Vec2(v),
        AnimValue::Vec3(v) => PropertyValue::Vec3(v),
        AnimValue::Text(t) => PropertyValue::String(t.to_owned()),
    })
}

/// One sample of a blend space, read from the `samples` setting.
fn samples(
    settings: &BTreeMap<String, PropertyLiteral>,
    name: &str,
    two_dimensional: bool,
) -> Result<(Vec<PropertyValue>, Vec<PropertyValue>), ResolveError> {
    let Some(PropertyLiteral::List(items)) = settings.get(name) else {
        return Err(invalid(format!(
            "the setting `{name}` must be a list of (clip: \"walk\", position: ...)"
        )));
    };
    let mut clips = Vec::new();
    let mut positions = Vec::new();
    for item in items {
        let PropertyLiteral::Map(entries) = item else {
            return Err(invalid(format!(
                "each of `{name}` must be a map with `clip` and `position`"
            )));
        };
        let Some(PropertyLiteral::Text(clip)) = entries.get("clip") else {
            return Err(invalid(format!("each of `{name}` needs a `clip` name")));
        };
        let position = match (two_dimensional, entries.get("position")) {
            (false, Some(PropertyLiteral::Number(x))) => PropertyValue::F32(*x as f32),
            (true, Some(PropertyLiteral::Vector(parts))) if parts.len() == 2 => {
                PropertyValue::Vec2([parts[0] as f32, parts[1] as f32])
            }
            _ if two_dimensional => {
                return Err(invalid(format!(
                    "each of `{name}` needs a `position` like (1.0, 0.0)"
                )));
            }
            _ => {
                return Err(invalid(format!(
                    "each of `{name}` needs a number `position`"
                )));
            }
        };
        clips.push(PropertyValue::String(clip.clone()));
        positions.push(position);
    }
    if clips.is_empty() {
        return Err(invalid(format!("the setting `{name}` lists no clips")));
    }
    Ok((clips, positions))
}

/// The `clips` setting of a motion-matching node: the names and whether each loops (a clip
/// written as a bare name loops).
fn clip_list(
    settings: &BTreeMap<String, PropertyLiteral>,
    name: &str,
) -> Result<(Vec<PropertyValue>, Vec<PropertyValue>), ResolveError> {
    let items = match settings.get(name) {
        None => return Ok((Vec::new(), Vec::new())),
        Some(PropertyLiteral::List(items)) => items,
        Some(_) => {
            return Err(invalid(format!(
                "the setting `{name}` must be a list of (clip: \"run\", looping: true)"
            )));
        }
    };
    let mut clips = Vec::new();
    let mut looping = Vec::new();
    for item in items {
        let (clip, loops) = match item {
            PropertyLiteral::Text(clip) => (clip.clone(), true),
            PropertyLiteral::Map(entries) => {
                let Some(PropertyLiteral::Text(clip)) = entries.get("clip") else {
                    return Err(invalid(format!("each of `{name}` needs a `clip` name")));
                };
                let loops = match entries.get("looping") {
                    None => true,
                    Some(PropertyLiteral::Bool(loops)) => *loops,
                    Some(_) => {
                        return Err(invalid(format!("`looping` in `{name}` is true or false")));
                    }
                };
                (clip.clone(), loops)
            }
            _ => {
                return Err(invalid(format!(
                    "each of `{name}` is a clip name or (clip: \"run\", looping: true)"
                )));
            }
        };
        clips.push(PropertyValue::String(clip));
        looping.push(PropertyValue::Bool(loops));
    }
    Ok((clips, looping))
}

/// The definition of an animation node, with the constant arguments its settings decide.
pub(super) fn node(
    rest: &str,
    settings: &BTreeMap<String, PropertyLiteral>,
) -> Result<NodeDef, ResolveError> {
    let key = format!("anim.{rest}");
    let entry = find(&key).ok_or(ResolveError::Unknown)?;
    let mut constants = Vec::new();
    let mut machine = None;
    for setting in entry.settings {
        match setting.what {
            SettingKind::Samples1D | SettingKind::Samples2D => {
                let (clips, positions) = samples(
                    settings,
                    setting.name,
                    setting.what == SettingKind::Samples2D,
                )?;
                constants.push(PropertyValue::Array(clips));
                constants.push(PropertyValue::Array(positions));
            }
            SettingKind::Clips => {
                let (clips, looping) = clip_list(settings, setting.name)?;
                constants.push(PropertyValue::Array(clips));
                constants.push(PropertyValue::Array(looping));
            }
            SettingKind::Machine => {
                let name = match settings.get(setting.name) {
                    Some(PropertyLiteral::Text(name)) if !name.is_empty() => name.clone(),
                    _ => {
                        return Err(invalid(format!(
                            "the setting `{}` must name a state machine of this graph",
                            setting.name
                        )));
                    }
                };
                constants.push(PropertyValue::String(name.clone()));
                machine = Some(name);
            }
        }
    }
    let mut pins = Vec::new();
    if entry.impure {
        pins.push(PinDef::exec_in("exec"));
    }
    for pin in entry.pins {
        let def = PinDef::new(pin.name, PinDir::In, pin_kind(pin.value));
        pins.push(match pin_default(pin.value) {
            Some(value) => def.with_default(value),
            None => def,
        });
    }
    if !entry.impure {
        pins.push(PinDef::pose(POSE_OUT, PinDir::Out));
    }
    let op = match entry.native {
        None => NodeOp::RestPose,
        Some(native) => NodeOp::Anim(AnimOp {
            native: native.to_owned(),
            constants,
            machine,
        }),
    };
    Ok(NodeDef {
        key,
        title: entry.title.to_owned(),
        category: entry.category.to_owned(),
        tooltip: None,
        kind: if entry.impure {
            NodeKind::Impure
        } else {
            NodeKind::Pure
        },
        pins,
        op,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_node_resolves_from_its_default_settings() {
        for entry in animation_nodes() {
            let rest = entry.key.strip_prefix("anim.").expect("keys are `anim.*`");
            let def = node(rest, &default_settings(entry)).expect(entry.key);
            assert_eq!(def.key, entry.key);
            assert_eq!(def.pins.iter().any(|p| p.kind.is_exec()), entry.impure);
            assert_eq!(
                def.pins.iter().any(|p| p.dir == PinDir::Out),
                !entry.impure,
                "{}",
                entry.key
            );
        }
        assert!(node("Nope", &BTreeMap::new()).is_err());
    }
}
