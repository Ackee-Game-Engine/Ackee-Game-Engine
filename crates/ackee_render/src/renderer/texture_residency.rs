//! Texture streaming on the assets half (Phase 28i, ADR 0068): uploading a texture as streamed,
//! the update each frame makes from the feedback two frames back, a texture swapped to a new
//! residency under its handle, the materials that sample each texture, and what the tools and
//! settings read.
//!
//! [`crate::texture_streaming::TextureStreamer`] decides; this does what it decides. A
//! residency change is a new texture holding the new run of levels: the levels just read and
//! the tail are written into it at once (no frame can be reading a texture made a moment
//! ago), the levels it keeps are copied from the texture it replaces by the frame that carries
//! the swap ([`crate::asset_changes::GpuWrites::copy_texture`]), and the new texture takes the
//! old one's place in the pool under the same handle. The materials that sample it are built
//! again from the reverse index kept here, since a bind group holds the view it was made with,
//! and the ray scene's table is marked stale.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use ackee_asset::{ColorSpace, StreamedTexture, TextureEncoding};
use ackee_core::Handle;

use super::{
    GpuTexture, Material, MaterialDesc, RenderFrame, Renderer, TextureOptions, astc_format,
    fits_texture_limit, levels_over_limit, mip_size, rgba8_format,
};
use crate::caps::Tier;
use crate::renderer::FrameCommand;
use crate::texture_feedback::FeedbackRing;
use crate::texture_streaming::{
    Slot, StreamedInfo, Swap, TextureStreamer, TextureStreamingSettings,
};

/// The usages a streamed texture is made with: sampled, written, and copied from when its
/// residency changes.
const STREAMED_USAGE: wgpu::TextureUsages = wgpu::TextureUsages::TEXTURE_BINDING
    .union(wgpu::TextureUsages::COPY_SRC)
    .union(wgpu::TextureUsages::COPY_DST);

/// What streaming is doing, for the tools, the stats and the tests
/// ([`Renderer::texture_streaming_stats`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TextureStreamingStats {
    /// Whether textures uploaded now stream ([`Renderer::texture_streaming_active`]).
    pub active: bool,
    /// The budget the streamed textures are held to, in bytes.
    pub budget_bytes: u64,
    /// What the streamed textures' resident levels take on the GPU now.
    pub resident_bytes: u64,
    /// What the budget counts: resident levels after the evictions decided, reads in flight,
    /// and reads that arrived and wait for their swap.
    pub committed_bytes: u64,
    /// Textures that stream.
    pub streamed_textures: u32,
    /// Reads in flight.
    pub pending_reads: u32,
    /// Reads started since the renderer was made, the levels and bytes they read, the
    /// textures swapped to a new residency and the levels evicted.
    pub reads_started: u64,
    pub levels_read: u64,
    pub bytes_read: u64,
    pub swaps: u64,
    pub evictions: u64,
    /// Whether every streamed texture has what the frames asked for, or all the budget allows,
    /// with nothing in flight.
    pub settled: bool,
    /// What the streamed textures hold on the CPU: their tails, and the levels of those that
    /// stream from memory ([`ackee_asset::MipSource::Memory`]). A texture from a pack or one
    /// rebuilt from its file keeps no level above its tail (ADR 0161).
    pub cpu_bytes: u64,
}

/// The materials each texture is sampled by: what a swap or a hot reload builds again, without
/// walking every material.
#[derive(Debug, Default)]
pub(super) struct TextureUsers(HashMap<Handle<GpuTexture>, HashSet<Handle<Material>>>);

impl TextureUsers {
    pub fn add(&mut self, material: Handle<Material>, desc: &MaterialDesc) {
        for map in desc.maps().into_iter().flatten() {
            self.0.entry(map.texture).or_default().insert(material);
        }
    }

    pub fn remove(&mut self, material: Handle<Material>, desc: &MaterialDesc) {
        for map in desc.maps().into_iter().flatten() {
            if let Some(users) = self.0.get_mut(&map.texture) {
                users.remove(&material);
                if users.is_empty() {
                    self.0.remove(&map.texture);
                }
            }
        }
    }

    /// The materials that sample `texture`.
    pub fn of(&self, texture: Handle<GpuTexture>) -> Vec<Handle<Material>> {
        self.0
            .get(&texture)
            .map(|users| users.iter().copied().collect())
            .unwrap_or_default()
    }
}

/// A streamed texture as this half knows it: where it lives, where its levels come from, and
/// how it is made.
struct StreamedGpu {
    handle: Handle<GpuTexture>,
    source: Arc<StreamedTexture>,
    format: wgpu::TextureFormat,
}

/// Texture streaming's state on the assets half.
pub(super) struct TextureStreaming {
    streamer: TextureStreamer,
    textures: BTreeMap<Slot, StreamedGpu>,
    pub(super) users: TextureUsers,
    ring: Option<Arc<FeedbackRing>>,
    /// Frames read since the renderer was made: what feedback is numbered by.
    frame: u64,
    /// Whether textures may stream at all ([`Renderer::set_texture_streaming_allowed`]).
    allowed: bool,
    /// The texture group the upload in progress is in (Phase 75c), set only for the length of
    /// [`Renderer::upload_texture_data_in_group`].
    pub(super) group: Option<crate::TextureGroupLimits>,
    /// How the upload in progress can read its texture again (ADR 0161), set only for the
    /// length of [`Renderer::upload_texture_data_reloadable`]: what a texture streamed from
    /// memory makes its levels from instead of keeping them.
    pub(super) reload: Option<crate::TextureReload>,
}

impl std::fmt::Debug for TextureStreaming {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextureStreaming")
            .field("streamer", &self.streamer)
            .field("frame", &self.frame)
            .finish_non_exhaustive()
    }
}

impl TextureStreaming {
    pub fn new(ring: Option<Arc<FeedbackRing>>) -> Self {
        Self {
            streamer: TextureStreamer::new(TextureStreamingSettings::with_budget(0)),
            textures: BTreeMap::new(),
            users: TextureUsers::default(),
            ring,
            frame: 0,
            allowed: true,
            group: None,
            reload: None,
        }
    }

    /// The feedback buffer and ring, on the tier whose material layout binds them.
    pub fn ring(&self) -> Option<&FeedbackRing> {
        self.ring.as_deref()
    }

    /// Stops streaming a texture that was freed or replaced.
    pub fn forget(&mut self, slot: Slot) {
        self.textures.remove(&slot);
        self.streamer.remove(slot);
    }

    /// A streamed texture now lives under `handle` (a hot reload's upload, moved into the
    /// handle it replaces).
    pub fn rebind(&mut self, slot: Slot, handle: Handle<GpuTexture>) {
        if let Some(texture) = self.textures.get_mut(&slot) {
            texture.handle = handle;
        }
    }
}

/// The format a streamed texture of `encoding` is made in: what a whole one would be
/// ([`Renderer::upload_cooked_texture`]), or `None` where its levels would have to be decoded
/// on the CPU first -- a GPU without BC (or, for a phone's cook, ASTC) textures, which does
/// not stream.
fn streamed_format(
    encoding: TextureEncoding,
    color_space: ColorSpace,
    compressed: bool,
    astc: bool,
) -> Option<wgpu::TextureFormat> {
    let srgb = color_space == ColorSpace::Srgb;
    Some(match encoding {
        TextureEncoding::Astc4x4 | TextureEncoding::Astc8x8 if astc => {
            return astc_format(encoding, srgb);
        }
        TextureEncoding::Bc7 if compressed => match srgb {
            true => wgpu::TextureFormat::Bc7RgbaUnormSrgb,
            false => wgpu::TextureFormat::Bc7RgbaUnorm,
        },
        TextureEncoding::Bc5 if compressed => wgpu::TextureFormat::Bc5RgUnorm,
        TextureEncoding::Bc1 if compressed => match srgb {
            true => wgpu::TextureFormat::Bc1RgbaUnormSrgb,
            false => wgpu::TextureFormat::Bc1RgbaUnorm,
        },
        TextureEncoding::Bc4 if compressed => wgpu::TextureFormat::Bc4RUnorm,
        TextureEncoding::Bc6h if compressed => wgpu::TextureFormat::Bc6hRgbUfloat,
        TextureEncoding::Rgba16f => wgpu::TextureFormat::Rgba16Float,
        TextureEncoding::Rgba8 => rgba8_format(color_space),
        TextureEncoding::Bc7
        | TextureEncoding::Bc5
        | TextureEncoding::Bc6h
        | TextureEncoding::Bc1
        | TextureEncoding::Bc4
        | TextureEncoding::Astc4x4
        | TextureEncoding::Astc8x8 => return None,
    })
}

/// A mip level's size in whole blocks, which is what a copy or a write of a block-compressed
/// level covers.
fn physical_size(format: wgpu::TextureFormat, (width, height): (u32, u32)) -> wgpu::Extent3d {
    let (bw, bh) = format.block_dimensions();
    wgpu::Extent3d {
        width: width.next_multiple_of(bw),
        height: height.next_multiple_of(bh),
        depth_or_array_layers: 1,
    }
}

/// Writes one level's bytes into a texture made a moment ago.
fn write_level(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    mip_level: u32,
    size: (u32, u32),
    format: wgpu::TextureFormat,
    data: &[u8],
) {
    let extent = physical_size(format, size);
    let (bw, bh) = format.block_dimensions();
    let block_bytes = format.block_copy_size(None).unwrap_or(4);
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(extent.width / bw * block_bytes),
            rows_per_image: Some(extent.height / bh),
        },
        extent,
    );
}

impl Renderer {
    /// Whether textures uploaded now stream (Phase 28i): a texture budget is set
    /// (`texture_budget_mb` in [`crate::Scalability`]), on the Full tier. A texture uploaded
    /// while it is off loads every level, exactly as it always did; one uploaded while it is on
    /// keeps its tail resident and streams the levels above it. Turning the budget on or off
    /// therefore takes hold at the next scene load, which is when a game reloads its textures.
    pub fn texture_streaming_active(&self) -> bool {
        self.assets.settings.scalability.texture_budget_mb > 0
            && self.assets.caps.tier == Tier::Full
            && self.assets.streaming.ring.is_some()
            && self.assets.streaming.allowed
    }

    /// Whether this renderer may stream textures at all (on by default). The editor turns it
    /// off: a level being built shows every texture whole, whatever budget a game's preset or a
    /// script in play mode sets.
    pub fn set_texture_streaming_allowed(&mut self, allowed: bool) {
        self.assets.streaming.allowed = allowed;
    }

    /// Bytes every texture the renderer holds takes on the GPU: material maps, sprites, the
    /// UI's images. A streamed texture counts what is resident.
    pub fn texture_bytes(&self) -> u64 {
        self.assets
            .textures
            .iter()
            .map(|(_, texture)| texture.bytes)
            .sum()
    }

    /// What streaming is doing ([`TextureStreamingStats`]).
    pub fn texture_streaming_stats(&self) -> TextureStreamingStats {
        let streamer = &self.assets.streaming.streamer;
        let counters = streamer.counters();
        TextureStreamingStats {
            active: self.texture_streaming_active(),
            budget_bytes: streamer.settings().budget_bytes,
            resident_bytes: streamer.resident_bytes(),
            committed_bytes: streamer.committed_bytes(),
            streamed_textures: streamer.len() as u32,
            pending_reads: streamer.pending_reads() as u32,
            reads_started: counters.reads_started,
            levels_read: counters.levels_read,
            bytes_read: counters.bytes_read,
            swaps: counters.swaps,
            evictions: counters.evictions,
            settled: streamer.is_settled(),
            cpu_bytes: self
                .assets
                .streaming
                .textures
                .values()
                .map(|texture| texture.source.heap_bytes())
                .sum(),
        }
    }

    /// The level of the whole chain a streamed texture's GPU texture starts at, `None` for a
    /// texture that does not stream. For the tests and the tools.
    pub fn texture_resident_level(&self, handle: Handle<GpuTexture>) -> Option<u32> {
        self.assets
            .textures
            .get(handle)
            .and_then(|texture| texture.stream)
            .map(|(_, top)| top)
    }

    /// The finest level the frames asked of a streamed texture, as the streamer last heard.
    pub fn texture_wanted_level(&self, handle: Handle<GpuTexture>) -> Option<u32> {
        let (slot, _) = self.assets.textures.get(handle)?.stream?;
        self.assets.streaming.streamer.wanted(slot)
    }

    /// Finishes what texture streaming has in flight now: every read waited for and every swap
    /// made, past the per-frame cap. Returns whether every streamed texture then has what the
    /// last feedback asked for, or as much of it as the budget holds.
    ///
    /// Feedback comes from frames, so this does not by itself bring a scene's textures in: a
    /// test or a tool that wants a settled picture draws frames and calls this between them,
    /// at most `max_iterations` rounds a call, until it says so.
    pub fn settle_texture_streaming(&mut self, max_iterations: u32) -> bool {
        for _ in 0..max_iterations.max(1) {
            let swaps = self.assets.streaming.streamer.finish();
            let swapped = !swaps.is_empty();
            for swap in swaps {
                self.apply_texture_swap(swap);
            }
            if !swapped && !self.assets.streaming.streamer.is_busy() {
                break;
            }
        }
        self.assets.streaming.streamer.is_settled()
    }

    /// Takes a new texture budget: textures that already stream are held to it from the next
    /// frame. A budget of 0 leaves the textures that stream now at the budget they had, so a
    /// scene that is running keeps its levels; it is the next scene load that uploads whole.
    pub(super) fn apply_texture_budget(&mut self) {
        let megabytes = self.assets.settings.scalability.texture_budget_mb;
        if megabytes > 0 {
            let streamer = &mut self.assets.streaming.streamer;
            let settings = TextureStreamingSettings {
                budget_bytes: u64::from(megabytes) << 20,
                ..streamer.settings()
            };
            streamer.set_settings(settings);
        }
    }

    /// Uploads a texture to stream, its tail resident and nothing above it yet. `None` where
    /// it cannot stream -- a GPU without BC textures, a texture the device or
    /// `texture_quality` caps below its tail, a feedback buffer with no word left -- and the
    /// caller uploads it whole.
    pub(super) fn upload_streamed(
        &mut self,
        source: Arc<StreamedTexture>,
        color_space: ColorSpace,
    ) -> Option<Handle<GpuTexture>> {
        let format = streamed_format(
            source.encoding,
            color_space,
            self.assets.caps.compressed_textures,
            self.assets.caps.astc_textures,
        )?;
        let (width, height) = (source.width, source.height);
        let levels = source.level_count();
        let tail = source.streamed();
        // What the device and `texture_quality` allow of it, as a whole texture would drop
        // its top levels: the finest level it may ever have.
        let limit = self.material_texture_limit_for(width, height);
        let floor = levels_over_limit(width, height, levels, limit);
        let (fw, fh) = mip_size(width, height, floor);
        if floor > tail || !fits_texture_limit(fw, fh, limit) {
            return None;
        }
        let level_bytes: Vec<u64> = (0..levels)
            .map(|level| {
                let (w, h) = source.level_size(level);
                source.encoding.level_bytes(w, h) as u64
            })
            .collect();
        let info = StreamedInfo {
            level_bytes,
            tail: tail as u32,
            floor: floor as u32,
            weight: self
                .assets
                .streaming
                .group
                .map_or(16, |group| group.stream_weight()),
        };
        let slot = self
            .assets
            .streaming
            .streamer
            .add(info, Arc::clone(&source), tail as u32)?;
        let (tw, th) = source.level_size(tail);
        let handle = self.create_texture_with_usage(
            tw,
            th,
            (levels - tail) as u32,
            format,
            &source.tail.concat(),
            STREAMED_USAGE,
        );
        let texture = self.assets.textures.get_mut(handle).expect("just created");
        texture.options = TextureOptions {
            color_space,
            mipmaps: true,
        };
        texture.stream = Some((slot, tail as u32));
        self.assets.streaming.textures.insert(
            slot,
            StreamedGpu {
                handle,
                source,
                format,
            },
        );
        Some(handle)
    }

    /// One frame's streaming: the feedback the frame two before this one wrote, the reads that
    /// finished, the evictions and the reads that follow, and the swaps due now. With
    /// deterministic streaming ([`Renderer::set_deterministic_streaming`]) the feedback and
    /// the reads are waited for, so a fixed-step run streams the same levels on the same
    /// frames every time.
    pub(super) fn update_texture_streaming(&mut self) {
        ackee_core::profile_scope!("texture streaming");
        let streaming = &mut self.assets.streaming;
        streaming.frame += 1;
        if streaming.streamer.len() == 0 {
            return;
        }
        let frame = streaming.frame;
        let wait = self.assets.settings.deterministic_streaming;
        let feedback = match (streaming.ring.as_ref(), frame.checked_sub(2)) {
            (Some(ring), Some(read)) => ring.take(&self.assets.device, read, wait),
            _ => None,
        };
        let swaps = streaming.streamer.update(feedback.as_deref(), wait);
        let words = streaming.streamer.slot_span();
        for swap in swaps {
            self.apply_texture_swap(swap);
        }
        // This frame's request: its number, and how many words its feedback has.
        self.assets.settings.texture_feedback = Some((frame, words));
        if !self.assets.caps.texture_feedback {
            self.set_texture_feedback_shaders(true);
        }
    }

    /// Builds the material shaders with texture streaming's feedback, or without it.
    fn set_texture_feedback_shaders(&mut self, on: bool) {
        match self.frame.command(FrameCommand::SetTextureFeedback(on)) {
            Ok(()) => self.assets.caps.texture_feedback = on,
            Err(error) => {
                tracing::error!(%error, "the material shaders could not be built with texture streaming's feedback");
            }
        }
    }

    /// Makes a texture the run of levels `swap.top` down to 1×1, under the same handle.
    fn apply_texture_swap(&mut self, swap: Swap) {
        let Some(streamed) = self.assets.streaming.textures.get(&swap.slot) else {
            return;
        };
        let handle = streamed.handle;
        let format = streamed.format;
        let source = Arc::clone(&streamed.source);
        let Some(old) = self.assets.textures.get(handle) else {
            return;
        };
        let Some((_, old_top)) = old.stream else {
            return;
        };
        let options = old.options;
        let old_texture = old._texture.clone();
        let levels = source.level_count() as u32;
        let tail = source.streamed() as u32;
        let top = swap.top.min(tail);
        let (width, height) = source.level_size(top as usize);
        let texture = self.assets.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ackee streamed texture"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: levels - top,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: STREAMED_USAGE,
            view_formats: &[],
        });
        let queue = &self.assets.queue;
        // The levels read for it and the tail, written now: nothing reads this texture yet.
        for (level, data) in &swap.levels {
            debug_assert!(*level >= top && *level < old_top.max(top));
            write_level(
                queue,
                &texture,
                level - top,
                source.level_size(*level as usize),
                format,
                data,
            );
        }
        debug_assert_eq!(
            swap.levels.len() as u32,
            old_top.saturating_sub(top),
            "a promotion reads every level between its new top and its old one"
        );
        for (i, data) in source.tail.iter().enumerate() {
            let level = tail + i as u32;
            write_level(
                queue,
                &texture,
                level - top,
                source.level_size(level as usize),
                format,
                data,
            );
        }
        // The streamed levels it keeps, copied from the texture it replaces by the frame that
        // carries this swap.
        for level in top.max(old_top)..tail {
            self.assets.pending.writes.copy_texture(
                &old_texture,
                level - old_top,
                &texture,
                level - top,
                physical_size(format, source.level_size(level as usize)),
            );
        }
        let bytes = (top..levels)
            .map(|level| {
                let (w, h) = source.level_size(level as usize);
                source.encoding.level_bytes(w, h) as u64
            })
            .sum();
        let view = texture.create_view(&Default::default());
        self.assets.textures.replace(
            handle,
            Arc::new(GpuTexture {
                _texture: texture,
                view,
                options,
                bytes,
                stream: Some((swap.slot, top)),
            }),
        );
        self.rebuild_texture_users(handle);
    }
}

impl RenderFrame {
    /// See [`FrameCommand::SetTextureFeedback`].
    pub(super) fn set_texture_feedback(&mut self, on: bool) -> Result<(), String> {
        if self.caps.texture_feedback == on {
            return Ok(());
        }
        let previous = self.caps;
        self.caps.texture_feedback = on;
        if let Err(error) = self.reload_shaders() {
            self.caps = previous;
            return Err(error);
        }
        Ok(())
    }
}
