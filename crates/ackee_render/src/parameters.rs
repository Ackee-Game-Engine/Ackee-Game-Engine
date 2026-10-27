//! Global material parameters: named vectors every material shader reads.
//!
//! A material's roughness is a number in a file, and changing it means rebuilding the
//! material's uniform. That is right for a material and wrong for a thing the whole scene
//! shares — how wet the street is, how far into the night it is, how much dust is on
//! everything — which wants to be one value that many materials multiply by.
//!
//! This is Unreal's Material Parameter Collection: a small table of `vec4` slots, uploaded
//! into one uniform buffer that every material bind group points at. A material names the
//! parameters it multiplies by, at creation, and keeps their slots; writing a parameter writes
//! four floats into the buffer and nothing else, so the change is visible on the next frame
//! without a single bind group being built again.
//!
//! Slots are handed out on first mention and never move, so a material created before a
//! parameter was ever set still reads the right slot once it is.

use bytemuck::{Pod, Zeroable};

/// Parameter slots a frame has. Thirty-two `vec4`s is 512 bytes of uniform — small enough to
/// sit in every material bind group, large enough that no scene has wanted more.
pub const MAX_MATERIAL_PARAMETERS: usize = 32;

/// The parameter [`Renderer::set_wind`](crate::Renderer::set_wind) writes the frame's wind
/// into: x and z of the direction, the speed in meters a second, and the gust.
///
/// It is an ordinary named parameter and not a reserved slot, so a material or a graph names
/// it the way it names any other, and a scene that never sets a wind never spends a slot on
/// one. Its four numbers are [`WindFrame::packed`](crate::WindFrame::packed).
pub const WIND_PARAMETER: &str = "wind";

/// Every named parameter's value, by slot: what a frame is drawn with, while the names and
/// their slots stay with [`MaterialParameterSlots`].
pub(crate) type MaterialParameterValues = [[f32; 4]; MAX_MATERIAL_PARAMETERS];

/// Every slot's value before anything set it. A parameter nobody set is one, not zero: a
/// material that multiplies by an unset parameter is a material that has not changed.
pub(crate) const UNSET_PARAMETERS: MaterialParameterValues = [[1.0; 4]; MAX_MATERIAL_PARAMETERS];

/// The parameters' names, by slot (Phase 23, step 3).
///
/// The table is in two: the names and their slots stay with the assets half, which hands a
/// slot out when a material or a script first names a parameter, and the values travel with
/// each frame's settings ([`MaterialParameterValues`]) to the frame half, which uploads them
/// ([`MaterialParameterTable`]).
#[derive(Debug, Default)]
pub(crate) struct MaterialParameterSlots {
    /// Slot to name. A name keeps its slot for the life of the renderer.
    names: Vec<String>,
}

impl MaterialParameterSlots {
    /// The slot a name has, giving it one if it has none. `None` when the table is full.
    pub fn slot(&mut self, name: &str) -> Option<u32> {
        if let Some(index) = self.names.iter().position(|n| n == name) {
            return Some(index as u32);
        }
        if self.names.len() == MAX_MATERIAL_PARAMETERS {
            ackee_core::log::warn!(
                name,
                limit = MAX_MATERIAL_PARAMETERS,
                "too many global material parameters; this one is ignored"
            );
            return None;
        }
        self.names.push(name.to_owned());
        Some((self.names.len() - 1) as u32)
    }

    /// The slot a name already has, without giving it one.
    pub fn existing_slot(&self, name: &str) -> Option<u32> {
        self.names.iter().position(|n| n == name).map(|i| i as u32)
    }

    /// Every name with a slot, in slot order.
    pub fn names(&self) -> &[String] {
        &self.names
    }
}

/// The uniform the shaders read (`common/parameters.wgsl`).
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ParametersUniform {
    values: [[f32; 4]; MAX_MATERIAL_PARAMETERS],
    /// The engine's own slot, after the named ones and never handed out by name: see
    /// [`EngineParameters`].
    engine: [f32; 4],
}

/// What the engine itself puts in the parameter uniform, beside the named slots.
///
/// The mip bias lives here rather than in the frame uniform because every pass that samples a
/// material binds this buffer and not all of them bind the frame: the depth and motion
/// pre-pass and the terrain read materials with a view group of their own. A named slot would
/// not do either, since a slot is handed out on first mention and the shaders would have to be
/// told which one it was.
#[derive(Clone, Copy, Debug, PartialEq)]
struct EngineParameters {
    /// The texture mip bias, in mip levels: `log2(render / output)` while an upscaler draws
    /// below the output's size, and zero otherwise.
    mip_bias: f32,
    /// The game's time in seconds, which a material graph's Time node reads (Phase 74). No
    /// template shader reads it.
    time: f32,
}

impl EngineParameters {
    /// As the shaders read it: x the bias, y `2^bias`, which is what a sampling gradient is
    /// multiplied by to move the mip by the bias. Exactly one at a bias of zero, and the
    /// shaders skip the multiply then, so a frame with no upscaler samples what it always did.
    fn packed(self) -> [f32; 4] {
        [self.mip_bias, self.mip_bias.exp2(), self.time, 0.0]
    }
}

/// The values a frame draws with and the buffer they are uploaded into: the frame half's half
/// of the table ([`MaterialParameterSlots`] is the other).
pub(crate) struct MaterialParameterTable {
    values: MaterialParameterValues,
    engine: EngineParameters,
    buffer: wgpu::Buffer,
    /// A value changed since the last upload.
    dirty: bool,
}

impl MaterialParameterTable {
    pub fn new(device: &wgpu::Device) -> Self {
        Self {
            values: UNSET_PARAMETERS,
            engine: EngineParameters {
                mip_bias: 0.0,
                time: 0.0,
            },
            buffer: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee material parameters"),
                size: size_of::<ParametersUniform>() as u64,
                // The rasterized path binds it as a uniform; the ray path, whose group also
                // holds the bindless texture array, has to bind it as storage.
                usage: wgpu::BufferUsages::UNIFORM
                    | wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            dirty: true,
        }
    }

    pub fn buffer(&self) -> &wgpu::Buffer {
        &self.buffer
    }

    /// Sets every slot's value from a frame, marking the table for upload only where one
    /// differs from what it holds.
    pub fn set_values(&mut self, values: &MaterialParameterValues) {
        if self.values != *values {
            self.values = *values;
            self.dirty = true;
        }
    }

    /// Sets the texture mip bias every material samples with (see [`EngineParameters`]).
    pub fn set_mip_bias(&mut self, bias: f32) {
        let bias = if bias.is_finite() { bias } else { 0.0 };
        if self.engine.mip_bias != bias {
            self.engine.mip_bias = bias;
            self.dirty = true;
        }
    }

    /// Sets the game's time a material graph's Time node reads.
    pub fn set_time(&mut self, seconds: f32) {
        let seconds = if seconds.is_finite() { seconds } else { 0.0 };
        if self.engine.time != seconds {
            self.engine.time = seconds;
            self.dirty = true;
        }
    }

    /// The texture mip bias in force.
    pub fn mip_bias(&self) -> f32 {
        self.engine.mip_bias
    }

    /// Writes the table where a value has changed. Called once a frame, before drawing.
    pub fn upload(&mut self, queue: &wgpu::Queue) {
        if !self.dirty {
            return;
        }
        queue.write_buffer(
            &self.buffer,
            0,
            bytemuck::bytes_of(&ParametersUniform {
                values: self.values,
                engine: self.engine.packed(),
            }),
        );
        self.dirty = false;
    }
}

impl std::fmt::Debug for MaterialParameterTable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MaterialParameterTable")
            .field("mip_bias", &self.engine.mip_bias)
            .finish_non_exhaustive()
    }
}

/// How a material's uniform names the parameters it multiplies by: the slot plus one, so that
/// zero means "no parameter" without spending a slot on saying so.
pub(crate) fn slot_code(slot: Option<u32>) -> u32 {
    slot.map_or(0, |slot| slot + 1)
}
