//! Blendshapes for a device with no compute pass, and for a frame that could not use one.
//!
//! The Full tier poses a morphing mesh once, in `skinning.rs`, and hands the raster passes an
//! ordinary mesh. A WebGL2-class device has no compute pass and no storage buffer to read a
//! sparse record table with, so the only place its shapes can be applied is the vertex shader
//! that is already there -- which is also where the Full tier lands when GPU skinning is turned
//! off or the arena has no room left for a copy. Without this a character's face does not move
//! at all below the Full tier: it draws its neutral shape and nothing an animator does reaches
//! the frame.
//!
//! What a vertex shader can read on such a device is a texture, so the deltas become one.
//!
//! The table is laid out **column-major**: a column per vertex some target moves, a slot per
//! target, two texels per pair -- the position delta, then the normal delta. The index of a
//! texel is `column * slots * 2 + slot * 2 + component`, which has the useful property that the
//! whole of one vertex's table is a single run: the vertex carries the start of its own run as
//! an attribute, and the shader adds `slot * 2` to it. Nothing else about the mesh has to reach
//! the shader -- not the slot count, not the width -- because the width comes back from
//! `textureDimensions` and the run start came in with the vertex.
//!
//! A vertex no target moves has no column at all and carries [`NO_MORPH_ROW`], which is most of
//! the back of a head.
//!
//! Eight shapes reach one draw, chosen on the CPU each frame by weight. That is the roadmap's
//! number and it is a fair one: an ARKit face at rest has two or three shapes above zero and a
//! talking one rarely more than six, while the cost here is eight branches and up to sixteen
//! texel fetches a vertex whatever the file carries.

use bytemuck::{Pod, Zeroable};

/// Shapes one draw carries through the vertex path, whatever the mesh holds.
pub const VERTEX_MORPH_SLOTS: usize = 8;

/// The row attribute of a vertex no target moves.
pub(crate) const NO_MORPH_ROW: u32 = u32::MAX;

/// Texels one (column, slot) pair takes: the position delta and the normal delta.
pub(crate) const TEXELS_PER_SLOT: u32 = 2;

/// Rows of the delta texture are written with `write_texture`, whose `bytes_per_row` must be a
/// multiple of 256; at eight bytes a texel that is a width in multiples of this.
const WIDTH_MULTIPLE: u32 = 32;

/// How the deltas are stored.
///
/// Half precision, and no per-mesh scale with it. What half floats are short of is *range*, not
/// relative precision: the mantissa is eleven bits, so a delta is stored to within 2^-12 of
/// itself whatever its size, and a face's largest delta -- a jaw dropping a couple of
/// centimetres -- comes back to within about five microns. A scale would buy nothing and would
/// have to reach the shader, which is exactly what the layout above is arranged to avoid.
pub(crate) const DELTA_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// The eight (slot, weight) pairs one draw is shaped by, two to a vector.
///
/// A pair whose weight is zero is skipped by the shader, so a face at rest costs the branches
/// and no fetches at all.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Pod, Zeroable)]
pub(crate) struct MorphPairs {
    pub pairs: [[f32; 4]; 4],
}

/// Bytes of a [`MorphPairs`] block, which is also the smallest a binding of one may be.
pub(crate) const MORPH_PAIRS_BYTES: u64 = size_of::<MorphPairs>() as u64;

/// The eight shapes of `slots` that matter most, largest absolute weight first.
///
/// Ties go to the lower index. Sorting on `(Reverse(|weight|), index)` is what makes that so,
/// and it is what keeps two runs of one scene identical: a face with two shapes at exactly the
/// same weight competing for the last place resolves the same way every frame, on every
/// machine, rather than however the sort happened to land.
///
/// `weights` is the entity's model-level list and `slots[target]` says which of them drives the
/// mesh's target; the pair carries the *mesh's* own slot, because that is what indexes the
/// table.
pub(crate) fn top_morph_pairs(weights: &[f32], slots: &[u32]) -> MorphPairs {
    let mut active: Vec<(u32, f32)> = slots
        .iter()
        .enumerate()
        .filter_map(|(target, slot)| {
            let weight = weights.get(*slot as usize).copied().unwrap_or(0.0);
            // A weight of zero moves nothing, and a shape that moves nothing must not take a
            // place from one that does.
            (weight != 0.0 && weight.is_finite()).then_some((target as u32, weight))
        })
        .collect();
    active.sort_by(|a, b| b.1.abs().total_cmp(&a.1.abs()).then_with(|| a.0.cmp(&b.0)));
    let mut out = MorphPairs::default();
    for (at, (slot, weight)) in active.into_iter().take(VERTEX_MORPH_SLOTS).enumerate() {
        let vector = at / 2;
        let half = (at % 2) * 2;
        out.pairs[vector][half] = slot as f32;
        out.pairs[vector][half + 1] = weight;
    }
    out
}

/// A mesh's delta table, worked out without a device so that the arithmetic can be tested
/// without one.
#[derive(Debug)]
pub(crate) struct MorphTablePlan {
    /// One word a vertex: where its column begins, or [`NO_MORPH_ROW`].
    pub rows: Vec<u32>,
    /// The texels, column-major, padded to `width * height`.
    pub texels: Vec<[f32; 4]>,
    /// Vertices some target moves.
    pub columns: u32,
    /// The mesh's targets.
    pub slots: u32,
    pub width: u32,
    pub height: u32,
}

/// Lays a mesh's blendshapes out as a texture, or nothing where there are none to lay out or
/// no texture large enough to hold them.
///
/// The columns come out in ascending vertex order, so the table a mesh gets is the table it
/// gets every time it is uploaded.
pub(crate) fn plan_morph_table(
    mesh: &ackee_asset::MeshData,
    max_texture_size: u32,
) -> Option<MorphTablePlan> {
    if mesh.morph_targets.is_empty() {
        return None;
    }
    let vertex_count = mesh.vertex_count();
    let slots = u32::try_from(mesh.morph_targets.len()).ok()?;

    // Which vertices any target moves at all. A face's shapes between them touch the face and
    // leave the skull, and a column is only spent on the ones that move.
    let mut touched = vec![false; vertex_count];
    for target in &mesh.morph_targets {
        for &vertex in &target.indices {
            if (vertex as usize) < vertex_count {
                touched[vertex as usize] = true;
            }
        }
    }
    let mut rows = vec![NO_MORPH_ROW; vertex_count];
    let mut columns = 0u32;
    let stride = slots.checked_mul(TEXELS_PER_SLOT)?;
    for (vertex, moved) in touched.iter().enumerate() {
        if *moved {
            rows[vertex] = columns.checked_mul(stride)?;
            columns += 1;
        }
    }
    if columns == 0 {
        return None;
    }
    let total = columns.checked_mul(stride)?;

    let limit = max_texture_size.max(WIDTH_MULTIPLE);
    let width = total
        .min(limit)
        .div_ceil(WIDTH_MULTIPLE)
        .max(1)
        .saturating_mul(WIDTH_MULTIPLE)
        .min(limit);
    let height = total.div_ceil(width);
    if height > limit {
        return None;
    }

    let mut texels = vec![[0.0f32; 4]; (width as usize) * (height as usize)];
    for (target_index, target) in mesh.morph_targets.iter().enumerate() {
        let slot = target_index as u32;
        for (at, &vertex) in target.indices.iter().enumerate() {
            let Some(&row) = rows.get(vertex as usize) else {
                continue;
            };
            if row == NO_MORPH_ROW {
                continue;
            }
            let base = (row + slot * TEXELS_PER_SLOT) as usize;
            let position = target.positions.get(at).copied().unwrap_or_default();
            let normal = target.normals.get(at).copied().unwrap_or_default();
            texels[base] = [position[0], position[1], position[2], 0.0];
            texels[base + 1] = [normal[0], normal[1], normal[2], 0.0];
        }
    }
    Some(MorphTablePlan {
        rows,
        texels,
        columns,
        slots,
        width,
        height,
    })
}

/// A mesh's blendshapes as the vertex path reads them.
#[derive(Debug, Clone)]
pub(crate) struct VertexMorphs {
    pub view: wgpu::TextureView,
    /// One word a vertex, bound as its own vertex buffer at slot 1 or 2.
    pub rows: wgpu::Buffer,
    /// Which model-level weight drives each of the mesh's targets, for the frame's selection.
    pub slots: Vec<u32>,
}

/// The half-precision bits of a float, round-to-nearest-even, with infinities and NaNs kept as
/// themselves and anything past the half range clamped to infinity.
///
/// Written out rather than taken from a crate because it is twenty lines and the renderer's
/// dependency list is a thing worth keeping short.
fn half_bits(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exponent = ((bits >> 23) & 0xff) as i32;
    let mantissa = bits & 0x007f_ffff;
    if exponent == 0xff {
        // Infinity, or a NaN kept as a NaN rather than turned into infinity.
        let payload = if mantissa != 0 { 0x0200 } else { 0 };
        return sign | 0x7c00 | payload;
    }
    let unbiased = exponent - 127 + 15;
    if unbiased >= 0x1f {
        return sign | 0x7c00;
    }
    if unbiased <= 0 {
        // Subnormal, or nothing at all: shift the implicit one back in and round.
        if unbiased < -10 {
            return sign;
        }
        let with_implicit = mantissa | 0x0080_0000;
        let shift = (14 - unbiased) as u32;
        let rounded =
            (with_implicit + (1 << (shift - 1)) - 1 + ((with_implicit >> shift) & 1)) >> shift;
        return sign | rounded as u16;
    }
    let rounded = mantissa + 0x0fff + ((mantissa >> 13) & 1);
    // Rounding may carry into the exponent, which the addition below takes care of by itself.
    sign | (((unbiased as u32) << 10) + (rounded >> 13)) as u16
}

/// Uploads a mesh's delta table, or says once why it could not.
///
/// A table that will not fit a texture the device can make is not an error: the mesh draws its
/// neutral shape, which is what it did before this path existed.
pub(crate) fn upload_vertex_morphs(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    mesh: &ackee_asset::MeshData,
    slots: Vec<u32>,
) -> Option<VertexMorphs> {
    use wgpu::util::DeviceExt;
    let max_texture_size = device.limits().max_texture_dimension_2d;
    let Some(plan) = plan_morph_table(mesh, max_texture_size) else {
        if !mesh.morph_targets.is_empty() {
            tracing::warn!(
                targets = mesh.morph_targets.len(),
                vertices = mesh.vertex_count(),
                max_texture_size,
                "the mesh's blendshapes do not fit a texture this device can make; below the \
                 Full tier it draws its neutral shape",
            );
        }
        return None;
    };
    let texels: Vec<u16> = plan
        .texels
        .iter()
        .flat_map(|texel| texel.map(half_bits))
        .collect();
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("ackee morph deltas"),
        size: wgpu::Extent3d {
            width: plan.width,
            height: plan.height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: DELTA_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        texture.as_image_copy(),
        bytemuck::cast_slice(&texels),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(plan.width * 8),
            rows_per_image: Some(plan.height),
        },
        wgpu::Extent3d {
            width: plan.width,
            height: plan.height,
            depth_or_array_layers: 1,
        },
    );
    let rows = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("ackee morph rows"),
        contents: bytemuck::cast_slice(&plan.rows),
        usage: wgpu::BufferUsages::VERTEX,
    });
    // The table is dense over the vertices that move, so its size is worth being able to see:
    // fifty-two shapes over a face is a few megabytes, and a mesh that carries shapes over
    // every vertex it has is a mistake in the asset rather than in the renderer.
    tracing::debug!(
        columns = plan.columns,
        slots = plan.slots,
        width = plan.width,
        height = plan.height,
        bytes = u64::from(plan.width) * u64::from(plan.height) * 8,
        "built a blendshape delta texture for the vertex path",
    );
    Some(VertexMorphs {
        view: texture.create_view(&wgpu::TextureViewDescriptor::default()),
        rows,
        slots,
    })
}

/// The row attribute: one word a vertex, in a vertex buffer of its own that only a morphing
/// draw binds. Its location is nine, the first free one after the mesh's five and the skin
/// buffer's four.
pub(crate) const ROW_ATTRIBUTES: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![9 => Uint32];

/// The vertex buffer the row attribute arrives in.
pub(crate) fn row_vertex_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: 4,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &ROW_ATTRIBUTES,
    }
}

/// Entries of bind group 3 for a morphing draw, on the passes with one palette.
///
/// A morphing mesh cannot take a fifth bind group -- a WebGL2-class device promises four and
/// the forward pass already binds all of them -- so the delta texture goes in the skin group,
/// beside the palette that is already there. That makes the group per mesh rather than per
/// frame, which is why the renderer caches one per mesh instead of rebuilding it per draw.
///
/// A mesh that morphs without being skinned takes the same layout without binding 0: its entry
/// point never reads a palette, so the pipeline never asks for one.
pub(crate) fn morph_layout_entries(
    storage: bool,
    skinned: bool,
) -> Vec<wgpu::BindGroupLayoutEntry> {
    let mut entries = Vec::with_capacity(3);
    if skinned {
        entries.push(palette_entry(0, storage));
    }
    entries.push(pairs_entry(1));
    entries.push(delta_entry(2));
    entries
}

/// The same for the depth and motion pre-pass, which reads last frame's palette and last
/// frame's pairs beside this frame's: a face that is talking has motion of its own, and
/// nothing in the model matrix or the palette says so.
pub(crate) fn motion_morph_layout_entries(
    storage: bool,
    skinned: bool,
) -> Vec<wgpu::BindGroupLayoutEntry> {
    let mut entries = Vec::with_capacity(5);
    if skinned {
        entries.push(palette_entry(0, storage));
        entries.push(palette_entry(1, storage));
    }
    entries.push(pairs_entry(2));
    entries.push(pairs_entry(3));
    entries.push(delta_entry(4));
    entries
}

fn palette_entry(binding: u32, storage: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::VERTEX,
        ty: wgpu::BindingType::Buffer {
            ty: crate::renderer::skin_binding_type(storage),
            has_dynamic_offset: true,
            min_binding_size: wgpu::BufferSize::new(crate::renderer::palette_min_bytes(storage)),
        },
        count: None,
    }
}

fn pairs_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::VERTEX,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: true,
            min_binding_size: wgpu::BufferSize::new(MORPH_PAIRS_BYTES),
        },
        count: None,
    }
}

/// The delta texture, read with `textureLoad` and no sampler at all.
///
/// Unfilterable on purpose: half-float textures are only guaranteed to be *fetchable* on a
/// WebGL2-class device, not filterable, and a texel fetch is all this wants.
fn delta_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::VERTEX,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: false },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

/// A buffer of per-draw [`MorphPairs`] blocks, each bound at a dynamic offset.
///
/// One block a morphing draw rather than one an entity: a character's head, lashes and teeth
/// are separate meshes with separate target lists, so the eight shapes that matter most are
/// not the same eight for each of them.
#[derive(Debug)]
pub(crate) struct MorphPairBuffer {
    pub buffer: wgpu::Buffer,
    pub stride: u64,
    capacity: usize,
    /// Whether the buffer was replaced, so that anything holding a bind group over it knows to
    /// build another.
    replaced: bool,
}

impl MorphPairBuffer {
    pub fn new(device: &wgpu::Device) -> Self {
        let alignment = u64::from(device.limits().min_uniform_buffer_offset_alignment);
        let stride = MORPH_PAIRS_BYTES.div_ceil(alignment) * alignment;
        Self {
            buffer: create_pair_buffer(device, stride, 1),
            stride,
            capacity: 1,
            replaced: false,
        }
    }

    /// Writes the frame's blocks, growing the buffer where it has to. Returns whether the
    /// buffer was replaced.
    pub fn write(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, blocks: &[MorphPairs]) {
        self.replaced = false;
        if blocks.is_empty() {
            return;
        }
        if blocks.len() > self.capacity {
            self.capacity = blocks.len().next_power_of_two();
            self.buffer = create_pair_buffer(device, self.stride, self.capacity);
            self.replaced = true;
        }
        let mut bytes = vec![0u8; blocks.len() * self.stride as usize];
        for (index, block) in blocks.iter().enumerate() {
            let at = index * self.stride as usize;
            bytes[at..at + MORPH_PAIRS_BYTES as usize].copy_from_slice(bytemuck::bytes_of(block));
        }
        queue.write_buffer(&self.buffer, 0, &bytes);
    }

    pub fn replaced(&self) -> bool {
        self.replaced
    }

    /// The dynamic offset of block `index`.
    pub fn offset(&self, index: usize) -> u32 {
        u32::try_from(index as u64 * self.stride).expect("a frame has fewer blocks than that")
    }
}

fn create_pair_buffer(device: &wgpu::Device, stride: u64, capacity: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ackee morph pairs"),
        size: stride * capacity as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_asset::{MeshData, MorphTarget};

    /// A mesh of `vertices` vertices with targets that each move the vertices they name.
    fn mesh_with(vertices: usize, targets: &[&[u32]]) -> MeshData {
        let mut mesh = MeshData {
            positions: vec![[0.0, 0.0, 0.0]; vertices],
            normals: vec![[0.0, 1.0, 0.0]; vertices],
            ..Default::default()
        };
        for (index, indices) in targets.iter().enumerate() {
            mesh.morph_targets.push(MorphTarget {
                name: format!("shape{index}"),
                indices: indices.to_vec(),
                positions: indices
                    .iter()
                    .map(|v| [*v as f32, index as f32, 0.0])
                    .collect(),
                normals: indices.iter().map(|_| [0.0, 0.0, index as f32]).collect(),
                tangents: Vec::new(),
            });
        }
        mesh
    }

    #[test]
    fn the_table_is_column_major_and_a_vertex_run_is_contiguous() {
        let mesh = mesh_with(6, &[&[1, 4], &[4], &[1]]);
        let plan = plan_morph_table(&mesh, 2048).expect("three targets move two vertices");
        assert_eq!(plan.columns, 2, "only vertices 1 and 4 are moved");
        assert_eq!(plan.slots, 3);
        // Vertex 1 is the first column, vertex 4 the second; six texels a column.
        assert_eq!(plan.rows[1], 0);
        assert_eq!(plan.rows[4], 6);
        // Target 2 moves vertex 1 by (1, 2, 0), which is slot 2 of the first column.
        assert_eq!(plan.texels[4], [1.0, 2.0, 0.0, 0.0]);
        assert_eq!(plan.texels[5], [0.0, 0.0, 2.0, 0.0]);
        // Target 1 moves vertex 4 by (4, 1, 0), which is slot 1 of the second column.
        assert_eq!(plan.texels[6 + 2], [4.0, 1.0, 0.0, 0.0]);
    }

    #[test]
    fn a_vertex_no_target_moves_carries_no_row() {
        let mesh = mesh_with(5, &[&[2]]);
        let plan = plan_morph_table(&mesh, 2048).expect("one target moves one vertex");
        assert_eq!(
            plan.rows,
            vec![NO_MORPH_ROW, NO_MORPH_ROW, 0, NO_MORPH_ROW, NO_MORPH_ROW]
        );
    }

    #[test]
    fn the_table_is_padded_to_a_width_write_texture_accepts() {
        let mesh = mesh_with(3, &[&[0]]);
        let plan = plan_morph_table(&mesh, 2048).expect("one target");
        assert_eq!(plan.width % WIDTH_MULTIPLE, 0);
        assert_eq!(plan.texels.len(), (plan.width * plan.height) as usize);
    }

    #[test]
    fn a_table_too_large_for_the_device_is_refused_rather_than_clipped() {
        let mesh = mesh_with(4096, &[&(0..4096).collect::<Vec<_>>()[..]]);
        // Two texels a vertex over four thousand vertices needs more than a 32 by 32 texture.
        assert!(plan_morph_table(&mesh, 32).is_none());
        assert!(plan_morph_table(&mesh, 2048).is_some());
    }

    #[test]
    fn a_mesh_with_no_targets_has_no_table() {
        assert!(plan_morph_table(&MeshData::default(), 2048).is_none());
    }

    #[test]
    fn the_eight_largest_weights_are_the_ones_that_reach_the_draw() {
        let weights: Vec<f32> = (0..12).map(|i| (i + 1) as f32 * 0.05).collect();
        let slots: Vec<u32> = (0..12).collect();
        let pairs = top_morph_pairs(&weights, &slots);
        let chosen: Vec<u32> = (0..VERTEX_MORPH_SLOTS)
            .map(|at| pairs.pairs[at / 2][(at % 2) * 2] as u32)
            .collect();
        assert_eq!(chosen, vec![11, 10, 9, 8, 7, 6, 5, 4]);
    }

    #[test]
    fn a_negative_weight_competes_by_its_size() {
        let weights = vec![0.1, -0.9, 0.2];
        let slots: Vec<u32> = (0..3).collect();
        let pairs = top_morph_pairs(&weights, &slots);
        assert_eq!(
            pairs.pairs[0][0], 1.0,
            "the largest shape is the negative one"
        );
        assert_eq!(pairs.pairs[0][1], -0.9);
    }

    #[test]
    fn a_tie_for_the_last_place_is_broken_by_the_lower_index() {
        // Nine shapes at equal weights: the first eight take the places, every time.
        let weights = vec![0.5; 9];
        let slots: Vec<u32> = (0..9).collect();
        let pairs = top_morph_pairs(&weights, &slots);
        let chosen: Vec<u32> = (0..VERTEX_MORPH_SLOTS)
            .map(|at| pairs.pairs[at / 2][(at % 2) * 2] as u32)
            .collect();
        assert_eq!(chosen, vec![0, 1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(top_morph_pairs(&weights, &slots), pairs);
    }

    #[test]
    fn a_shape_at_zero_takes_no_place_from_one_that_moves() {
        let weights = vec![0.0, 0.0, 0.3];
        let slots: Vec<u32> = (0..3).collect();
        let pairs = top_morph_pairs(&weights, &slots);
        assert_eq!(pairs.pairs[0][0], 2.0);
        assert_eq!(pairs.pairs[0][1], 0.3);
        assert_eq!(pairs.pairs[0][3], 0.0, "nothing else is driven");
    }

    #[test]
    fn a_targets_weight_is_looked_up_through_the_models_own_list() {
        // The mesh's two targets answer to model slots 5 and 2.
        let mut weights = vec![0.0; 8];
        weights[2] = 0.7;
        let pairs = top_morph_pairs(&weights, &[5, 2]);
        assert_eq!(
            pairs.pairs[0][0], 1.0,
            "the mesh's own slot reaches the shader, not the model's"
        );
        assert_eq!(pairs.pairs[0][1], 0.7);
    }

    #[test]
    fn halves_keep_a_faces_deltas_to_within_a_thousandth_of_themselves() {
        // Everything a blendshape on a human-sized model can be: a tenth of a millimetre to
        // several metres, either way round.
        for value in [0.0f32, 1e-4, -2.5e-3, 0.021, -0.1, 1.0, -37.5] {
            let back = f16_from_bits(half_bits(value));
            let error = (back - value).abs();
            assert!(
                error <= value.abs() * 0.0005,
                "{value} came back as {back}, which is off by {error}"
            );
        }
    }

    /// Below the range halves keep relative precision in, they keep absolute precision instead
    /// -- which for a delta already smaller than a micron is the difference between a wrong
    /// number and a number nobody can see.
    #[test]
    fn a_delta_too_small_for_a_half_becomes_a_smaller_one_rather_than_nonsense() {
        for value in [3e-5f32, -3e-5, 1e-8, -1e-8] {
            let back = f16_from_bits(half_bits(value));
            assert!(back.is_finite(), "{value} came back as {back}");
            assert!(
                (back - value).abs() <= 6e-8,
                "{value} came back as {back}, which is further off than the smallest half",
            );
            assert!(
                back == 0.0 || back.is_sign_negative() == value.is_sign_negative(),
                "{value} came back as {back}, which has the wrong sign",
            );
        }
    }

    /// Nothing a mesh carries should come back as an infinity or a NaN, and a value past the
    /// half range is the one way it could.
    #[test]
    fn a_delta_past_the_half_range_saturates_rather_than_wrapping() {
        assert_eq!(half_bits(1.0e6), 0x7c00, "it saturates to infinity");
        assert_eq!(half_bits(-1.0e6), 0xfc00);
        assert!(
            f16_from_bits(half_bits(65504.0)) == 65504.0,
            "the largest half is itself"
        );
    }

    /// Half-precision bits back to a float, for the test above alone.
    fn f16_from_bits(bits: u16) -> f32 {
        let sign = f32::from_bits(u32::from(bits & 0x8000) << 16);
        let exponent = i32::from((bits >> 10) & 0x1f);
        let mantissa = u32::from(bits & 0x3ff);
        let magnitude = if exponent == 0 {
            mantissa as f32 * 2f32.powi(-24)
        } else {
            (1.0 + mantissa as f32 / 1024.0) * 2f32.powi(exponent - 15)
        };
        f32::copysign(magnitude, if sign.is_sign_negative() { -1.0 } else { 1.0 })
    }
}
