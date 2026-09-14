//! A frame as a graph of passes that declare the textures they read and write.
//!
//! Each frame the renderer builds a [`RenderGraph`]:
//! - It imports long-lived textures (the output, the shadow map, the HDR target).
//! - It creates transient textures, which a [`TexturePool`] hands out and reuses across
//!   frames. Transients whose uses don't overlap share one texture.
//! - It adds passes with their reads, writes and a closure that records GPU commands.
//!
//! Passes run in the order they were added. That order must respect the data flow: a pass
//! that reads a texture must come after a pass that writes it, unless the texture is
//! imported. [`RenderGraph::compile`] checks this and culls passes whose results nobody
//! uses. A pass is used when it writes an imported texture, or writes a texture a kept pass
//! reads.
//!
//! Data that isn't a texture (the light clusters compute passes fill, say) can take part as a
//! declared resource ([`RenderGraph::declare`]): passes read and write it for ordering, and a
//! pass writing it is kept only when a kept pass reads it.

use std::fmt;

/// A texture in a graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TextureId(usize);

/// What a transient texture needs to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TextureDesc {
    pub label: &'static str,
    pub width: u32,
    pub height: u32,
    pub format: wgpu::TextureFormat,
    pub usage: wgpu::TextureUsages,
}

impl TextureDesc {
    /// Whether a texture made for `self` can serve `other` (the label doesn't matter).
    fn compatible(&self, other: &Self) -> bool {
        (self.width, self.height, self.format, self.usage)
            == (other.width, other.height, other.format, other.usage)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphError {
    /// A pass reads a transient texture no earlier pass writes.
    ReadBeforeWrite {
        pass: &'static str,
        texture: String,
    },
    UnknownTexture {
        pass: &'static str,
    },
}

impl fmt::Display for GraphError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ReadBeforeWrite { pass, texture } => {
                write!(
                    f,
                    "pass `{pass}` reads `{texture}` before any pass writes it"
                )
            }
            Self::UnknownTexture { pass } => {
                write!(f, "pass `{pass}` uses a texture from another graph")
            }
        }
    }
}

impl std::error::Error for GraphError {}

enum Texture<'a> {
    Imported {
        name: &'static str,
        /// `None` only in tests, which compile graphs without a GPU.
        view: Option<&'a wgpu::TextureView>,
    },
    Transient(TextureDesc),
    /// Not a texture: a buffer or other data that passes share.
    Declared {
        name: &'static str,
    },
}

impl Texture<'_> {
    fn name(&self) -> &'static str {
        match self {
            Self::Imported { name, .. } | Self::Declared { name } => name,
            Self::Transient(desc) => desc.label,
        }
    }
}

type PassFn<'a> = Box<dyn FnOnce(&mut PassContext<'_>) + 'a>;

/// Brackets each pass the graph runs (GPU timestamps, say).
pub trait PassTimer {
    fn begin(&mut self, encoder: &mut wgpu::CommandEncoder, name: &'static str);
    fn end(&mut self, encoder: &mut wgpu::CommandEncoder);
}

struct Pass<'a> {
    name: &'static str,
    reads: Vec<TextureId>,
    writes: Vec<TextureId>,
    run: PassFn<'a>,
}

/// What a pass closure gets: the command encoder and its textures' views.
pub struct PassContext<'f> {
    pub encoder: &'f mut wgpu::CommandEncoder,
    views: &'f [&'f wgpu::TextureView],
}

impl std::fmt::Debug for PassContext<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PassContext").finish_non_exhaustive()
    }
}

impl<'f> PassContext<'f> {
    /// The view of a texture. It isn't tied to the context, so a pass can hold it while
    /// recording into the encoder.
    pub fn view(&self, texture: TextureId) -> &'f wgpu::TextureView {
        self.views[texture.0]
    }
}

/// The result of [`RenderGraph::compile`]: which passes run, and where each transient
/// texture comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledGraph {
    /// Indices of the passes that run, in order.
    pub order: Vec<usize>,
    /// Names of culled passes.
    pub culled: Vec<&'static str>,
    /// For each texture: `Some(slot)` for transients that are used, where textures whose
    /// uses don't overlap share a slot.
    pub slots: Vec<Option<usize>>,
    /// The description each slot is created with.
    pub slot_descs: Vec<TextureDesc>,
}

/// One frame's passes and textures.
#[derive(Default)]
pub struct RenderGraph<'a> {
    textures: Vec<Texture<'a>>,
    passes: Vec<Pass<'a>>,
}

impl fmt::Debug for RenderGraph<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let passes: Vec<&str> = self.passes.iter().map(|p| p.name).collect();
        f.debug_struct("RenderGraph")
            .field("textures", &self.textures.len())
            .field("passes", &passes)
            .finish()
    }
}

impl<'a> RenderGraph<'a> {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a texture that lives outside the graph.
    pub fn import(&mut self, name: &'static str, view: &'a wgpu::TextureView) -> TextureId {
        self.textures.push(Texture::Imported {
            name,
            view: Some(view),
        });
        TextureId(self.textures.len() - 1)
    }

    #[cfg(test)]
    fn import_unbound(&mut self, name: &'static str) -> TextureId {
        self.textures.push(Texture::Imported { name, view: None });
        TextureId(self.textures.len() - 1)
    }

    /// Adds a resource that isn't a texture (a buffer that compute passes fill, say), so
    /// passes can declare they read or write it. Its view in a pass is a placeholder.
    pub fn declare(&mut self, name: &'static str) -> TextureId {
        self.textures.push(Texture::Declared { name });
        TextureId(self.textures.len() - 1)
    }

    /// Adds a texture the graph allocates from its pool for the frame.
    pub fn create(&mut self, desc: TextureDesc) -> TextureId {
        self.textures.push(Texture::Transient(desc));
        TextureId(self.textures.len() - 1)
    }

    pub fn add_pass(
        &mut self,
        name: &'static str,
        reads: &[TextureId],
        writes: &[TextureId],
        run: impl FnOnce(&mut PassContext<'_>) + 'a,
    ) {
        self.passes.push(Pass {
            name,
            reads: reads.to_vec(),
            writes: writes.to_vec(),
            run: Box::new(run),
        });
    }

    /// Checks the data flow, culls unused passes and assigns pool slots.
    pub fn compile(&self) -> Result<CompiledGraph, GraphError> {
        let count = self.textures.len();
        let imported = |t: TextureId| matches!(self.textures[t.0], Texture::Imported { .. });
        let declared = |t: TextureId| matches!(self.textures[t.0], Texture::Declared { .. });
        // Who wrote each texture last, and which earlier passes each pass depends on.
        let mut last_writer: Vec<Option<usize>> = vec![None; count];
        let mut deps: Vec<Vec<usize>> = Vec::with_capacity(self.passes.len());
        for (index, pass) in self.passes.iter().enumerate() {
            let mut pass_deps = Vec::new();
            for &texture in pass.reads.iter().chain(&pass.writes) {
                if texture.0 >= count {
                    return Err(GraphError::UnknownTexture { pass: pass.name });
                }
            }
            for &texture in &pass.reads {
                match last_writer[texture.0] {
                    Some(writer) => pass_deps.push(writer),
                    None if imported(texture) || declared(texture) => {}
                    None => {
                        return Err(GraphError::ReadBeforeWrite {
                            pass: pass.name,
                            texture: self.textures[texture.0].name().to_owned(),
                        });
                    }
                }
            }
            // Writing after another pass keeps their order (a UI pass drawing over the
            // composited image, say).
            for &texture in &pass.writes {
                pass_deps.extend(last_writer[texture.0]);
                last_writer[texture.0] = Some(index);
            }
            deps.push(pass_deps);
        }

        // Keep passes with visible results and everything they depend on.
        let mut keep = vec![false; self.passes.len()];
        for index in (0..self.passes.len()).rev() {
            if self.passes[index].writes.iter().any(|&t| imported(t)) {
                keep[index] = true;
            }
            if keep[index] {
                for &dep in &deps[index] {
                    keep[dep] = true;
                }
            }
        }
        let order: Vec<usize> = (0..self.passes.len()).filter(|&i| keep[i]).collect();
        let culled = (0..self.passes.len())
            .filter(|&i| !keep[i])
            .map(|i| self.passes[i].name)
            .collect();

        // Lifetimes of transients over the kept passes, then slots by first fit.
        let mut first = vec![usize::MAX; count];
        let mut last = vec![0; count];
        for (step, &index) in order.iter().enumerate() {
            let pass = &self.passes[index];
            for &texture in pass.reads.iter().chain(&pass.writes) {
                first[texture.0] = first[texture.0].min(step);
                last[texture.0] = last[texture.0].max(step);
            }
        }
        let mut slots = vec![None; count];
        let mut slot_descs: Vec<TextureDesc> = Vec::new();
        let mut slot_free_after: Vec<usize> = Vec::new();
        let mut by_start: Vec<usize> = (0..count)
            .filter(|&t| {
                first[t] != usize::MAX && !imported(TextureId(t)) && !declared(TextureId(t))
            })
            .collect();
        by_start.sort_by_key(|&t| (first[t], t));
        for texture in by_start {
            let Texture::Transient(desc) = &self.textures[texture] else {
                unreachable!("filtered to transients")
            };
            let reuse = (0..slot_descs.len())
                .find(|&s| slot_free_after[s] < first[texture] && slot_descs[s].compatible(desc));
            let slot = reuse.unwrap_or_else(|| {
                slot_descs.push(*desc);
                slot_free_after.push(0);
                slot_descs.len() - 1
            });
            slot_free_after[slot] = last[texture];
            slots[texture] = Some(slot);
        }
        Ok(CompiledGraph {
            order,
            culled,
            slots,
            slot_descs,
        })
    }

    /// Compiles and runs the graph, recording into `encoder`.
    pub fn execute(
        self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        pool: &mut TexturePool,
    ) -> Result<CompiledGraph, GraphError> {
        self.execute_timed(device, encoder, pool, None)
    }

    /// [`RenderGraph::execute`], with `timer` bracketing every pass that runs.
    pub fn execute_timed(
        self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        pool: &mut TexturePool,
        mut timer: Option<&mut dyn PassTimer>,
    ) -> Result<CompiledGraph, GraphError> {
        let compiled = self.compile()?;
        pool.prepare(device, &compiled.slot_descs);
        pool.ensure_placeholder(device);
        let pool = &*pool;
        let placeholder = pool.placeholder.as_ref().expect("created above");
        let views: Vec<&wgpu::TextureView> = self
            .textures
            .iter()
            .zip(&compiled.slots)
            .map(|(texture, slot)| match (texture, slot) {
                (Texture::Imported { view, .. }, _) => view.expect("imports have views"),
                (Texture::Transient(_), Some(slot)) => pool.view(*slot),
                (Texture::Transient(_) | Texture::Declared { .. }, _) => placeholder,
            })
            .collect();
        let mut passes: Vec<Option<Pass<'a>>> = self.passes.into_iter().map(Some).collect();
        let mut context = PassContext {
            encoder,
            views: &views,
        };
        for &index in &compiled.order {
            let pass = passes[index].take().expect("each pass runs once");
            let _scope = ackee_core::profile::scope(pass.name);
            if let Some(timer) = timer.as_deref_mut() {
                timer.begin(context.encoder, pass.name);
            }
            (pass.run)(&mut context);
            if let Some(timer) = timer.as_deref_mut() {
                timer.end(context.encoder);
            }
        }
        Ok(compiled)
    }
}

/// Transient textures kept between frames. A slot is dropped when no frame used it for a
/// while (after a resize, say).
#[derive(Default)]
pub struct TexturePool {
    slots: Vec<PooledTexture>,
    frame: u64,
    placeholder: Option<wgpu::TextureView>,
}

struct PooledTexture {
    desc: TextureDesc,
    view: wgpu::TextureView,
    last_used: u64,
}

impl fmt::Debug for TexturePool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let descs: Vec<&TextureDesc> = self.slots.iter().map(|s| &s.desc).collect();
        f.debug_struct("TexturePool")
            .field("textures", &descs)
            .finish_non_exhaustive()
    }
}

impl TexturePool {
    /// Frames an unused texture is kept for.
    const KEEP_FRAMES: u64 = 60;

    pub fn new() -> Self {
        Self::default()
    }

    /// Textures currently held.
    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// Makes the first `descs.len()` slots hold textures matching `descs`, reusing held
    /// textures where they match.
    fn prepare(&mut self, device: &wgpu::Device, descs: &[TextureDesc]) {
        self.frame += 1;
        for (index, desc) in descs.iter().enumerate() {
            let matching = (index..self.slots.len()).find(|&s| self.slots[s].desc.compatible(desc));
            match matching {
                Some(found) => self.slots.swap(index, found),
                None => {
                    let texture = device.create_texture(&wgpu::TextureDescriptor {
                        label: Some(desc.label),
                        size: wgpu::Extent3d {
                            width: desc.width,
                            height: desc.height,
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: desc.format,
                        usage: desc.usage,
                        view_formats: &[],
                    });
                    let pooled = PooledTexture {
                        desc: *desc,
                        view: texture.create_view(&Default::default()),
                        last_used: self.frame,
                    };
                    self.slots.push(pooled);
                    let last = self.slots.len() - 1;
                    self.slots.swap(index, last);
                }
            }
            self.slots[index].last_used = self.frame;
        }
        let frame = self.frame;
        let used = descs.len();
        let mut index = 0;
        self.slots.retain(|slot| {
            index += 1;
            index <= used || frame - slot.last_used <= Self::KEEP_FRAMES
        });
    }

    fn view(&self, slot: usize) -> &wgpu::TextureView {
        &self.slots[slot].view
    }

    /// A 1×1 texture standing in for transients no kept pass uses.
    fn ensure_placeholder(&mut self, device: &wgpu::Device) {
        self.placeholder.get_or_insert_with(|| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some("ackee graph placeholder"),
                    size: wgpu::Extent3d {
                        width: 1,
                        height: 1,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desc(label: &'static str, width: u32) -> TextureDesc {
        TextureDesc {
            label,
            width,
            height: 4,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        }
    }

    #[test]
    fn passes_run_in_order_and_unused_ones_are_culled() {
        let mut graph = RenderGraph::new();
        let out = graph.import_unbound("output");
        let hdr = graph.create(desc("hdr", 8));
        let depth = graph.create(desc("depth", 8));
        let debug = graph.create(desc("debug", 8));
        graph.add_pass("forward", &[], &[hdr, depth], |_| {});
        graph.add_pass("debug view", &[depth], &[debug], |_| {});
        graph.add_pass("post", &[hdr], &[out], |_| {});
        graph.add_pass("ui", &[], &[out], |_| {});
        let compiled = graph.compile().unwrap();
        assert_eq!(compiled.order, [0, 2, 3]);
        assert_eq!(compiled.culled, ["debug view"]);
        assert_eq!(
            compiled.slots[debug.0], None,
            "culled passes' textures aren't allocated"
        );
        assert_ne!(
            compiled.slots[hdr.0], compiled.slots[depth.0],
            "used at the same time"
        );
    }

    #[test]
    fn declared_resources_order_passes_without_keeping_them() {
        let mut graph = RenderGraph::new();
        let out = graph.import_unbound("output");
        let clusters = graph.declare("light clusters");
        let unused = graph.declare("unused data");
        graph.add_pass("cull lights", &[], &[clusters], |_| {});
        graph.add_pass("fill unused", &[], &[unused], |_| {});
        graph.add_pass("forward", &[clusters], &[out], |_| {});
        let compiled = graph.compile().unwrap();
        assert_eq!(compiled.order, [0, 2]);
        assert_eq!(compiled.culled, ["fill unused"]);
        assert_eq!(compiled.slots[clusters.0], None, "no texture is allocated");
    }

    #[test]
    fn transients_with_separate_lifetimes_share_a_texture() {
        let mut graph = RenderGraph::new();
        let out = graph.import_unbound("output");
        let a = graph.create(desc("bloom a", 8));
        let b = graph.create(desc("bloom b", 8));
        let c = graph.create(desc("other size", 16));
        graph.add_pass("make a", &[], &[a], |_| {});
        graph.add_pass("a to c", &[a], &[c], |_| {});
        graph.add_pass("c to b", &[c], &[b], |_| {});
        graph.add_pass("b to out", &[b], &[out], |_| {});
        let compiled = graph.compile().unwrap();
        assert_eq!(compiled.order, [0, 1, 2, 3]);
        assert_eq!(compiled.slots[a.0], compiled.slots[b.0]);
        assert_ne!(compiled.slots[a.0], compiled.slots[c.0]);
        assert_eq!(compiled.slot_descs.len(), 2);
    }

    #[test]
    fn reading_a_transient_before_it_is_written_fails() {
        let mut graph = RenderGraph::new();
        let out = graph.import_unbound("output");
        let hdr = graph.create(desc("hdr", 8));
        graph.add_pass("post", &[hdr], &[out], |_| {});
        graph.add_pass("forward", &[], &[hdr], |_| {});
        assert_eq!(
            graph.compile().unwrap_err().to_string(),
            "pass `post` reads `hdr` before any pass writes it"
        );
    }
}
