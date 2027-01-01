//! Traffic (ADR 0164): lanes, routes over them, and the drivers on them.
//!
//! A [`LaneGraph`] is one-way lanes in the world and the ways on from each: straight into the
//! next, over a junction by a connector, or into the lane beside it. [`LaneGraph::route`] finds
//! the quickest way between two places on it. [`Traffic`] holds a graph and steps [`Car`]s along
//! it: each follows the one in front (the Intelligent Driver Model), slows for what is ahead,
//! waits its turn where lanes cross, and moves over when its route or a slow leader asks.
//!
//! Nothing here knows what a car looks like or what it is for: a bus, a boat on a canal and a cart
//! in a mine are drivers of different lengths on lanes of different kinds.
//!
//! **Determinism.** A step reads the cars and the graph alone. What each car wants is worked out
//! from the state at the start of the step; turns at junctions, lane changes and routes are then
//! settled one after another in the order the cars are given in.

mod drive;
mod graph;
mod route;

pub use drive::{Car, Driver, NO_MEASURE, Schedule, Stop, Traffic, state};
pub use graph::{Lane, LaneDesc, LaneGraph, LaneId, NO_LANE, Place};

#[cfg(test)]
mod tests;
