//! The animation runtime: what stands between a clip and a palette once a character is more
//! than one clip playing.
//!
//! - [`pose`] -- a pose, and blending, masking and adding poses.
//! - [`graph`] -- pose expressions, which an animation graph builds each tick through its
//!   pose pins, and their lazy, deterministic evaluation: clip players, blend spaces kept in
//!   step, layers, additive poses, state machines, root motion and clip events.
//! - [`blend_space`] -- sample weights on a line and on a plane.
//! - [`state_machine`] -- states, transitions, cross-fades and inertializations.
//! - [`inertialize`] -- switching animations at once and decaying the difference away.
//! - [`sync`] -- sync markers: where feet land, so clips with different timings keep step.
//! - [`notify`] and [`curve`] -- what a clip says besides its pose (Phase 80a): windows with a
//!   beginning, ticks and an end, and keyed float curves with tangents.
//! - [`motion_matching`] -- a database of frames and the search that picks the next one.
//! - [`chains`] -- retargeting any skeleton onto any other by chains, quadrupeds included,
//!   with IK goals and root handling, at run time or baked (Phase 80b).
//! - [`motion_assets`] and [`mirror`] -- motion-matching databases and chooser tables as
//!   files, and clips mirrored left to right (Phase 80c).
//! - [`pose_keys`] -- takes keyed on joints and effectors in the editor, baked to clips
//!   (Phase 80d).
//! - [`extras`] -- distance matching, orientation and slope warping, warping to targets,
//!   corrective shapes and linked layers (Phase 80f).
//! - [`humanoid`] and [`retarget`] -- the roles a human skeleton's joints play, under any
//!   tool's names, and clips baked from one humanoid onto another.
//! - [`author`] -- posing a humanoid by role in model space, which is how a generated clip is
//!   written so that it plays on a rig bound in an A-pose as well as on one bound in a T.
//! - [`ik`] -- two-bone IK, reaching chains, look-at with limits, foot alignment and spring
//!   chains, as corrections to a pose.
//! - [`fbik`] -- full-body IK: hips, head, hands and feet put where gameplay says, the body
//!   moving and the spine bending to get them there, within each joint's stiffness and limits.
//! - [`constraints`] -- the rig nodes' other solvers: spline IK, aim and constraints.
//! - [`rig`] -- `*.rig.ron`: which chains of a skeleton those solvers work on, their targets
//!   and their state.
//! - [`face`] -- facial performances (`*.facecap.ron`), capture CSVs, face maps, Rhubarb's
//!   mouth cues and the face on the wire.
//! - [`xpbd`] -- cloth and hair strands on the CPU: fixed-step, seeded, bit-for-bit repeatable.
//!
//! The crate knows nothing of the ECS, the renderer or the graph VM: it takes a skeleton and
//! clips from `ackee_asset` and gives poses back, which keeps it testable to the bit and
//! usable from the engine, the editor's previews and the tools alike.

pub mod author;
pub mod blend_space;
pub mod chains;
pub mod constraints;
pub mod curve;
pub mod extras;
pub mod face;
pub mod fbik;
pub mod graph;
pub mod humanoid;
pub mod ik;
pub mod inertialize;
pub mod mirror;
pub mod montage;
pub mod motion_assets;
pub mod motion_matching;
pub mod notify;
pub mod pose;
pub mod pose_keys;
pub mod retarget;
pub mod rig;
pub mod state_machine;
pub mod sync;
pub mod xpbd;

pub use author::{RolePose, clip_from_poses};
pub use chains::{CHAIN_MAP_SUFFIX, ChainMap, ChainPair, ChainRetargeter, RootMode};
pub use constraints::ConstraintKind;
pub use curve::{Curve, CurveKey, FloatCurve, TangentMode};
pub use extras::{CorrectiveShape, LinkedLayers, TravelCurve};
pub use fbik::{Effector, EffectorGoal, FullBodyRig, Goal, JointSettings};
pub use graph::{
    AnimDebug, ClipDebug, ClipEvent, ClipOwner, ClipSet, FiredEvent, GraphState, MATCH_HALFLIFE,
    MachineDebug, MatchDebug, PoseArena, PoseExpr, PoseHandle, REST, RigStep, TickOutput,
};
pub use humanoid::HumanoidRole;
pub use inertialize::Inertializer;
pub use montage::{MONTAGE_SUFFIX, Montage, MontageEnd, MontageResult, MontageSection};
pub use motion_assets::{ChooserTable, MotionDatabaseAsset};
pub use motion_matching::{Candidate, DatabaseClip, FeatureWeights, MatchJoints, MotionDatabase};
pub use notify::{NotifyPhase, NotifyState, notify_name, parse_notify_name};
pub use pose::{Pose, RootMotion};
pub use pose_keys::{Control, ControlTrack, TAKE_SUFFIX, Take};
pub use retarget::{RETARGET_SUFFIX, RetargetProfile, retarget_clip};
pub use rig::{
    FootDesc, FootLockDesc, IkTarget, RIG_SUFFIX, Rig, RigAsset, StrideDesc, ToeGround, ToeRollDesc,
};
pub use state_machine::{MachineState, StateMachineDef, TransitionBlend, TransitionDef};
pub use sync::{SyncMarker, SyncTrack};
