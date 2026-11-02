//! The far field (ABI 1.51, Phase 77): data layers switched from gameplay, and the streaming
//! grid's cells.
//!
//! Points are the world's, relative to a moved origin as every other position is. A switched
//! layer's entities come into the world or leave it at the end of the frame; only the server
//! (or a game that is not networked) switches layers. On an older host every call answers
//! `false`, `None` or [`GridCell::None`], and [`Context::world_ready_at`] answers `true` (an
//! older host has no grid to wait for).

use ackee_script_api::*;

use crate::{Context, Vec3};

/// The streaming grid's state for one cell ([`Context::grid_cell`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum GridCell {
    /// No grid, or the partition has no such cell.
    #[default]
    None,
    /// Not asked for: out of every source's reach.
    Idle,
    /// Being read, or its preload decoding.
    Loading,
    /// Read and decoded, waiting to be due.
    Loaded,
    /// In the world.
    InWorld,
}

impl GridCell {
    fn from_abi(state: i32) -> Self {
        match state {
            ACKEE_GRID_CELL_IDLE => Self::Idle,
            ACKEE_GRID_CELL_LOADING => Self::Loading,
            ACKEE_GRID_CELL_LOADED => Self::Loaded,
            ACKEE_GRID_CELL_IN_WORLD => Self::InWorld,
            _ => Self::None,
        }
    }
}

fn abi_str(text: &str) -> AckeeStr {
    AckeeStr {
        data: text.as_ptr().cast(),
        length: text.len(),
    }
}

fn abi_vec3(v: Vec3) -> AckeeVec3 {
    AckeeVec3 {
        x: v.x,
        y: v.y,
        z: v.z,
    }
}

impl Context<'_> {
    /// Whether the host has the ABI 1.51 data layer and streaming grid calls.
    pub fn has_far_field(&self) -> bool {
        self.api().abi_minor >= ACKEE_FAR_FIELD_MINOR
    }

    /// Switches a data layer on or off: its entities come into the world or leave it at the
    /// end of this frame, and [`Context::data_layer`] answers with the switch at once. False
    /// for a layer the scene does not declare and on a networked client (the server's switch
    /// reaches clients on the same tick by itself).
    pub fn set_data_layer(&mut self, name: &str, on: bool) -> bool {
        self.has_far_field() && host_call!(self, data_layer_set, abi_str(name), on)
    }

    /// Whether a data layer is on; `None` for a layer the scene does not declare.
    pub fn data_layer(&self, name: &str) -> Option<bool> {
        if !self.has_far_field() {
            return None;
        }
        match host_call!(self, data_layer_get, abi_str(name)) {
            1 => Some(true),
            0 => Some(false),
            _ => None,
        }
    }

    /// The streaming grid's state for the cell of `layer` under a world point.
    pub fn grid_cell(&self, layer: &str, at: Vec3) -> GridCell {
        if !self.has_far_field() {
            return GridCell::None;
        }
        GridCell::from_abi(host_call!(
            self,
            grid_cell_state,
            abi_str(layer),
            abi_vec3(at)
        ))
    }

    /// Whether every grid layer's cells around a world point are in the world: what a spawn
    /// or a teleport there waits for. True where there is no grid.
    pub fn world_ready_at(&self, at: Vec3) -> bool {
        !self.has_far_field() || host_call!(self, grid_ready_at, abi_vec3(at))
    }

    /// Whether the grid is holding the game's clock this frame (a due cell is still loading):
    /// for a loading indicator.
    pub fn world_streaming_held(&self) -> bool {
        self.has_far_field() && host_call!(self, grid_hold_clock)
    }
}
