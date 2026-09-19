//! The animation runtime: what stands between a clip and a palette once a character is more
//! than one clip playing.
//!
//! - [`pose`] -- a pose, and blending, masking and adding poses.
//! - [`graph`] -- pose expressions, which an animation graph builds each tick through its
//!   pose pins, and their lazy, deterministic evaluation: clip players, blend spaces kept in
//!   step, layers, additive poses, state machines, root motion and clip events.
//! - [`blend_space`] -- sample weights on a line and on a plane.
//! - [`state_machine`] -- states, transitions and cross-fades.
//! - [`humanoid`] and [`retarget`] -- the roles a human skeleton's joints play, under any
//!   tool's names, and clips baked from one humanoid onto another.
//! - [`ik`] -- two-bone IK, reaching chains, look-at with limits, foot alignment and spring
//!   chains, as corrections to a pose.
//! - [`rig`] -- `*.rig.ron`: which chains of a skeleton those solvers work on, their targets
//!   and their state.
//! - [`face`] -- facial performances (`*.facecap.ron`), capture CSVs, face maps, Rhubarb's
//!   mouth cues and the face on the wire.
//! - [`xpbd`] -- cloth and hair strands on the CPU: fixed-step, seeded, bit-for-bit repeatable.
//!
//! The crate knows nothing of the ECS, the renderer or the graph VM: it takes a skeleton and
//! clips from `ackee_asset` and gives poses back, which keeps it testable to the bit and
//! usable from the engine, the editor's previews and the tools alike.

pub mod blend_space;
pub mod face;
pub mod graph;
pub mod humanoid;
pub mod ik;
pub mod pose;
pub mod retarget;
pub mod rig;
pub mod state_machine;
pub mod xpbd;

pub use graph::{
    ClipEvent, ClipSet, FiredEvent, GraphState, PoseArena, PoseExpr, PoseHandle, REST, TickOutput,
};
pub use humanoid::HumanoidRole;
pub use pose::{Pose, RootMotion};
pub use retarget::{RETARGET_SUFFIX, RetargetProfile, retarget_clip};
pub use rig::{IkTarget, RIG_SUFFIX, Rig, RigAsset};
pub use state_machine::{MachineState, StateMachineDef, TransitionDef};
