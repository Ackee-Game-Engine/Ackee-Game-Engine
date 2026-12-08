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
//!
//! # Recording groups
//!
//! Passes belong to **recording groups** ([`RecordingGroup`], [`RenderGraph::begin_group`]):
//! the shadow views, the pre-pass, the forward pass and so on. Each run of kept passes of one
//! group records into a command encoder of its own and finishes it, which is where wgpu does
//! its validation and writes the commands for the GPU; groups made for the pool do both on the
//! worker pool at once, and the others on the thread running the graph, after them. The command
//! buffers go to the GPU in declaration order, so the GPU runs the same commands in the same
//! order whichever thread recorded them and however many there are: `ACKEE_THREADS=1` records
//! the groups one after another, and the picture is byte-identical. A pass whose work wgpu's
//! encoder cannot hold records it into an encoder of its own and splices it in
//! ([`PassContext::splice`]; RTX Mega Geometry's builds, DLSS's evaluations since 28e). A group
//! whose passes may submit the encoder they are handed (DLSS on D3D12 with an `ackee_ngx.dll`
//! older than interface 6, or with `ACKEE_DLSS_SPLICE=off`) is [`RecordingGroup::submitting`]:
//! everything before it is submitted first, and it and every pass after it record into one
//! encoder on the graph's thread, as the whole frame once did.

use std::fmt;
use std::sync::Mutex;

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

/// Whether a texture of `format` can be copied whole, to inspect it: not one with a stencil
/// aspect, nor a depth format with no defined layout (`Depth24Plus`).
pub fn copyable(format: wgpu::TextureFormat) -> bool {
    if format.has_stencil_aspect() {
        return false;
    }
    let aspect = format
        .has_depth_aspect()
        .then_some(wgpu::TextureAspect::DepthOnly);
    format.block_copy_size(aspect).is_some()
}

/// What a transient texture of `desc` takes on the GPU.
pub fn texture_desc_bytes(desc: &TextureDesc) -> u64 {
    let texel = desc
        .format
        .block_copy_size(None)
        .or_else(|| {
            desc.format
                .block_copy_size(Some(wgpu::TextureAspect::DepthOnly))
        })
        .unwrap_or(4);
    u64::from(desc.width) * u64::from(desc.height) * u64::from(texel)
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
    /// Not a texture: a buffer or other data that passes share. With the buffer, the frame
    /// debugger can show it ([`RenderGraph::declare_buffer`]).
    Declared {
        name: &'static str,
        buffer: Option<&'a wgpu::Buffer>,
    },
}

impl Texture<'_> {
    fn name(&self) -> &'static str {
        match self {
            Self::Imported { name, .. } | Self::Declared { name, .. } => name,
            Self::Transient(desc) => desc.label,
        }
    }
}

/// How many bytes of a buffer the frame debugger copies out at most.
pub const BUFFER_CAPTURE_LIMIT: u64 = 1 << 20;

/// Whether an imported texture can be copied out after a pass, or why not: it must allow
/// copies, hold one sample and have a format with a defined copy layout. Its first layer and
/// first mip are what is copied.
fn imported_copyable(view: &wgpu::TextureView) -> Result<(), &'static str> {
    let texture = view.texture();
    if !texture.usage().contains(wgpu::TextureUsages::COPY_SRC) {
        return Err("made without COPY_SRC, so it can't be copied out");
    }
    if texture.sample_count() != 1 {
        return Err("multisampled, so it can't be copied out");
    }
    if !copyable(texture.format()) {
        return Err("its format has no copy layout (a stencil aspect, or Depth24Plus)");
    }
    Ok(())
}

/// `Send` on native targets, where a pass may be recorded on a worker, and nothing on wasm32,
/// where wgpu's WebGPU objects live on one thread and the graph records on it.
#[cfg(not(target_arch = "wasm32"))]
pub trait MaybeSend: Send {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: Send + ?Sized> MaybeSend for T {}
/// `Send` on native targets and nothing on wasm32 (see the native definition).
#[cfg(target_arch = "wasm32")]
pub trait MaybeSend {}
#[cfg(target_arch = "wasm32")]
impl<T: ?Sized> MaybeSend for T {}

/// `Sync` on native targets and nothing on wasm32 (see [`MaybeSend`]).
#[cfg(not(target_arch = "wasm32"))]
pub trait MaybeSync: Sync {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: Sync + ?Sized> MaybeSync for T {}
/// `Sync` on native targets and nothing on wasm32 (see [`MaybeSend`]).
#[cfg(target_arch = "wasm32")]
pub trait MaybeSync {}
#[cfg(target_arch = "wasm32")]
impl<T: ?Sized> MaybeSync for T {}

/// A pass's closure, boxed: a `FnOnce` that can go to the thread recording its group.
trait RunPass: MaybeSend {
    fn run(self: Box<Self>, context: &mut PassContext<'_>);
}

impl<F: FnOnce(&mut PassContext<'_>) + MaybeSend> RunPass for F {
    fn run(self: Box<Self>, context: &mut PassContext<'_>) {
        (*self)(context);
    }
}

type PassFn<'a> = Box<dyn RunPass + 'a>;

/// Brackets each pass the graph runs (GPU timestamps, say).
///
/// The passes are laid out before any is recorded ([`PassTimer::plan`]), so each pass knows its
/// own slot, and passes recorded at the same time on different threads never share one.
pub trait PassTimer: MaybeSync {
    /// The passes that will run, in the order they run; pass `slot` is `passes[slot]`.
    fn plan(&mut self, passes: &[&'static str]);
    fn begin(&self, encoder: &mut wgpu::CommandEncoder, slot: usize);
    fn end(&self, encoder: &mut wgpu::CommandEncoder, slot: usize);
}

/// A group of passes recorded into a command encoder of their own (see the module's
/// *Recording groups*).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordingGroup {
    /// The encoder's label, and the group's scope in the profiler.
    pub name: &'static str,
    /// Recorded on the worker pool; otherwise on the thread running the graph, in order, once
    /// the pool's groups are recorded.
    pub on_pool: bool,
    /// Its passes may submit the encoder they are handed and carry on in a fresh one (DLSS's
    /// older path, which splicing replaced in 28e).
    pub submits: bool,
}

impl RecordingGroup {
    /// A group the worker pool records.
    pub const fn pool(name: &'static str) -> Self {
        Self {
            name,
            on_pool: true,
            submits: false,
        }
    }

    /// A group the thread running the graph records, in order, after the pool's.
    pub const fn in_order(name: &'static str) -> Self {
        Self {
            name,
            on_pool: false,
            submits: false,
        }
    }

    /// Whether its passes may submit their encoder, which makes everything before it go to the
    /// GPU first and everything from it on record into one encoder on the graph's thread.
    pub const fn submitting(self, submits: bool) -> Self {
        Self {
            submits: submits || self.submits,
            on_pool: self.on_pool && !submits,
            ..self
        }
    }
}

/// The group passes join until [`RenderGraph::begin_group`] names another: one encoder on the
/// graph's thread, which is how every frame was recorded before the groups.
const FIRST_GROUP: RecordingGroup = RecordingGroup::in_order("ackee frame");

struct Pass<'a> {
    name: &'static str,
    reads: Vec<TextureId>,
    writes: Vec<TextureId>,
    group: usize,
    run: PassFn<'a>,
}

/// What [`RenderGraph::audit_tiles`] found: memory bandwidth a tile-based GPU (every Apple GPU,
/// Mali, Adreno) spends on nothing (Phase 100A10). Textures that live past the frame are outside
/// it, and so are render passes into a view of one mip or layer.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TileWarning {
    /// A pass stores an attachment no later pass uses ([`PassContext::store`] says which).
    StoresUnused {
        pass: &'static str,
        texture: &'static str,
    },
    /// A pass loads an attachment nothing wrote this frame: a clear is what it means.
    LoadsUnwritten {
        pass: &'static str,
        texture: &'static str,
    },
    /// A pass draws into a frame texture it does not say it writes or reads, so the graph
    /// cannot tell how long its contents are needed.
    Undeclared {
        pass: &'static str,
        texture: &'static str,
    },
}

impl fmt::Display for TileWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::StoresUnused { pass, texture } => {
                write!(
                    f,
                    "\"{pass}\" stores \"{texture}\", which nothing after it uses"
                )
            }
            Self::LoadsUnwritten { pass, texture } => {
                write!(
                    f,
                    "\"{pass}\" loads \"{texture}\", which nothing has written"
                )
            }
            Self::Undeclared { pass, texture } => {
                write!(
                    f,
                    "\"{pass}\" draws into \"{texture}\" without declaring it"
                )
            }
        }
    }
}

/// One attachment of a render pass a graph pass began: whether it loaded what was there, and
/// whether it stored what it left. A depth attached read-only does neither.
#[derive(Debug, Clone)]
struct Attached {
    view: wgpu::TextureView,
    loads: bool,
    stores: bool,
}

thread_local! {
    /// What the pass being recorded on this thread has attached, while the graph is audited.
    static ATTACHED: std::cell::RefCell<Option<Vec<Attached>>> =
        const { std::cell::RefCell::new(None) };
}

/// How the renderer begins its render passes: as wgpu does, noting the attachments where the
/// graph is being audited ([`RenderGraph::audit_tiles`]).
pub trait BeginPass {
    fn begin_pass<'e>(&'e mut self, desc: &wgpu::RenderPassDescriptor<'_>) -> wgpu::RenderPass<'e>;
}

impl BeginPass for wgpu::CommandEncoder {
    fn begin_pass<'e>(&'e mut self, desc: &wgpu::RenderPassDescriptor<'_>) -> wgpu::RenderPass<'e> {
        ATTACHED.with_borrow_mut(|attached| {
            let Some(attached) = attached else { return };
            let colours = desc.color_attachments.iter().flatten().map(|a| Attached {
                view: a.view.clone(),
                loads: matches!(a.ops.load, wgpu::LoadOp::Load),
                stores: a.ops.store == wgpu::StoreOp::Store,
            });
            attached.extend(colours);
            if let Some(depth) = &desc.depth_stencil_attachment
                && let Some(ops) = &depth.depth_ops
            {
                attached.push(Attached {
                    view: depth.view.clone(),
                    loads: matches!(ops.load, wgpu::LoadOp::Load),
                    stores: ops.store == wgpu::StoreOp::Store,
                });
            }
        });
        self.begin_render_pass(desc)
    }
}

/// What the audit knows of one pass that ran.
#[derive(Debug)]
struct Audited {
    pass: &'static str,
    uses: Vec<TextureId>,
    writes: Vec<TextureId>,
    /// Filled as the pass records, whichever thread that is on.
    attached: Mutex<Vec<(TextureId, bool, bool)>>,
}

/// The warnings for passes in run order; `names` are the frame-only textures' names.
fn tile_warnings(passes: &[Audited], names: &[Option<&'static str>]) -> Vec<TileWarning> {
    let mut warnings = Vec::new();
    for (step, audited) in passes.iter().enumerate() {
        let pass = audited.pass;
        let attached = audited.attached.lock().expect("not poisoned");
        let mut seen = Vec::new();
        for &(id, loads, _) in attached.iter() {
            let Some(texture) = names[id.0].filter(|_| !seen.contains(&id)) else {
                continue;
            };
            // A pass may begin several render passes over one attachment: what it loads is
            // what the first loads, and what it stores is what the last stores.
            seen.push(id);
            let stores = attached
                .iter()
                .rfind(|(other, ..)| *other == id)
                .is_some_and(|(.., stores)| *stores);
            if !audited.uses.contains(&id) {
                warnings.push(TileWarning::Undeclared { pass, texture });
                continue;
            }
            if loads && !passes[..step].iter().any(|p| p.writes.contains(&id)) {
                warnings.push(TileWarning::LoadsUnwritten { pass, texture });
            }
            if stores && !passes[step + 1..].iter().any(|p| p.uses.contains(&id)) {
                warnings.push(TileWarning::StoresUnused { pass, texture });
            }
        }
    }
    warnings
}

/// What a pass closure gets: the command encoder and its textures' views.
pub struct PassContext<'f> {
    pub encoder: &'f mut wgpu::CommandEncoder,
    views: &'f [&'f wgpu::TextureView],
    device: &'f wgpu::Device,
    label: &'static str,
    /// Command buffers this pass's group has finished so far ([`PassContext::splice`]).
    finished: &'f mut Vec<wgpu::CommandBuffer>,
    /// The pass being recorded, open as a debug group on the encoder (Phase 100A22).
    pass: &'static str,
    /// Its place in the run order, and each texture's last use in it ([`PassContext::store`]).
    slot: usize,
    last_use: &'f [usize],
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

    /// What to do with an attachment as this pass ends (Phase 100A10): store it where a later
    /// pass uses it or it outlives the frame, and otherwise discard it, which saves a tile GPU
    /// writing it out to memory. Only for the last render pass of the pass that draws into it.
    pub fn store(&self, texture: TextureId) -> wgpu::StoreOp {
        match self.last_use[texture.0] > self.slot {
            true => wgpu::StoreOp::Store,
            false => wgpu::StoreOp::Discard,
        }
    }

    /// Puts `commands` in the frame's submission straight after what this group has recorded
    /// so far, and carries on recording into a fresh encoder: for commands wgpu's own encoder
    /// cannot hold (RTX Mega Geometry's raw Vulkan builds and DLSS's NGX evaluations, which a
    /// wgpu 30 encoder takes only if it takes nothing else).
    pub fn splice(&mut self, commands: wgpu::CommandBuffer) {
        let fresh = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some(self.label),
            });
        // A debug group cannot span command buffers: the pass's closes with the old encoder
        // and opens again on the fresh one.
        self.encoder.pop_debug_group();
        let before = std::mem::replace(self.encoder, fresh);
        self.finished.push(before.finish());
        self.finished.push(commands);
        self.encoder.push_debug_group(self.pass);
    }
}

/// A pass hands itself to an upscaler or frame generator, which records into its encoder and
/// splices in what wgpu's encoder cannot hold (DLSS, 28e).
impl ackee_upscale::FrameCommands for PassContext<'_> {
    fn encoder(&mut self) -> &mut wgpu::CommandEncoder {
        self.encoder
    }

    fn splice(&mut self, commands: wgpu::CommandBuffer) {
        PassContext::splice(self, commands);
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
pub struct RenderGraph<'a> {
    textures: Vec<Texture<'a>>,
    passes: Vec<Pass<'a>>,
    /// The groups named so far; passes join the last.
    groups: Vec<RecordingGroup>,
    /// The imported textures whose contents end with the frame.
    scratch: Vec<TextureId>,
    /// Whether to check what the passes load and store ([`RenderGraph::audit_tiles`]).
    audit: bool,
    /// A texture to copy out after a pass, for the frame debugger (Phase 47c).
    inspect: Option<PassInspect>,
}

impl Default for RenderGraph<'_> {
    fn default() -> Self {
        Self {
            textures: Vec::new(),
            passes: Vec::new(),
            groups: vec![FIRST_GROUP],
            scratch: Vec::new(),
            audit: false,
            inspect: None,
        }
    }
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

/// What [`RenderGraph::record`] leaves: the compiled graph, and the command buffers still to
/// submit, in order.
#[derive(Debug)]
pub struct Recorded {
    pub compiled: CompiledGraph,
    pub commands: Vec<wgpu::CommandBuffer>,
    /// Whether a submitting group made the graph submit what came before it.
    pub submitted_early: bool,
    /// The passes that ran, in order ([`RenderGraph::describe`]).
    pub passes: Vec<PassInfo>,
    /// What [`RenderGraph::audit_tiles`] found, if it was asked for.
    pub tile_warnings: Vec<TileWarning>,
    /// The texture [`RenderGraph::inspect`] asked for, copied after its pass, once the
    /// commands are submitted; `None` when nothing was asked or the pass did not run.
    pub capture: Option<PassCapture>,
}

/// What a resource a pass reads or writes is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ResourceKind {
    /// A texture the graph made from its pool for the frame.
    Transient,
    /// A long-lived texture the frame imported (the output, a shadow map, the depth buffer).
    Imported,
    /// A buffer a pass fills, declared with it ([`RenderGraph::declare_buffer`]).
    Buffer,
    /// Data passes share for ordering only, with nothing to show.
    Declared,
}

/// A texture or buffer a pass reads or writes, as the frame debugger lists it (Phase 47c).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PassTexture {
    pub name: &'static str,
    pub kind: ResourceKind,
    /// Whether it can be copied out after the pass ([`RenderGraph::inspect`]): a transient or
    /// imported texture of a copyable format (an imported one made to allow copies), or a
    /// buffer that allows copies.
    pub inspectable: bool,
    /// Why it can't be, when it can't.
    pub why_not: Option<&'static str>,
}

/// One pass that ran: its name, its recording group and what it reads and writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PassInfo {
    pub name: &'static str,
    pub group: &'static str,
    pub reads: Vec<PassTexture>,
    pub writes: Vec<PassTexture>,
}

/// Which texture to copy out, after which pass.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PassInspect {
    pub pass: String,
    pub texture: String,
}

/// A texture or buffer as a pass left it: a copy, ready to read back once the frame's commands
/// are submitted.
#[derive(Debug)]
pub struct PassCapture {
    pub inspect: PassInspect,
    pub content: CaptureContent,
}

/// What a capture copied.
#[derive(Debug)]
pub enum CaptureContent {
    /// A texture's first layer and mip, in its own format.
    Texture {
        desc: TextureDesc,
        texture: wgpu::Texture,
    },
    /// A buffer's first bytes (at most [`BUFFER_CAPTURE_LIMIT`]), and how large it is.
    Buffer {
        buffer: wgpu::Buffer,
        copied: u64,
        size: u64,
    },
}

/// Where a capture copies from, after which pass.
#[derive(Clone, Copy)]
enum CaptureSource<'r> {
    Texture(&'r wgpu::Texture),
    Buffer(&'r wgpu::Buffer),
}

/// A run of kept passes of one group: one encoder.
struct Segment<'a> {
    group: RecordingGroup,
    /// Each pass with its slot, its place in the run order.
    passes: Vec<(usize, Pass<'a>)>,
}

impl<'a> RenderGraph<'a> {
    pub fn new() -> Self {
        Self::default()
    }

    /// Puts the passes added from here on in `group`, until another is begun. Groups record in
    /// the order they were begun, and a group begun again later is a separate encoder.
    /// Copies `inspect.texture` out after `inspect.pass` runs ([`Recorded::capture`]). The
    /// frame is drawn as without it: the copy reads the texture after the pass and nothing
    /// reads the copy.
    pub fn inspect(&mut self, inspect: Option<PassInspect>) {
        self.inspect = inspect;
    }

    /// The passes that run, in order, with what they read and write.
    pub fn describe(&self, compiled: &CompiledGraph) -> Vec<PassInfo> {
        let texture = |id: &TextureId| {
            let (kind, why_not) = match &self.textures[id.0] {
                Texture::Transient(desc) => (
                    ResourceKind::Transient,
                    if !copyable(desc.format) {
                        Some("its format has no copy layout (a stencil aspect, or Depth24Plus)")
                    } else if compiled.slots[id.0].is_none() {
                        Some("no kept pass uses it")
                    } else {
                        None
                    },
                ),
                Texture::Imported { view, .. } => (
                    ResourceKind::Imported,
                    match view {
                        Some(view) => imported_copyable(view).err(),
                        None => Some("bound to nothing (a test graph)"),
                    },
                ),
                Texture::Declared {
                    buffer: Some(buffer),
                    ..
                } => (
                    ResourceKind::Buffer,
                    (!buffer.usage().contains(wgpu::BufferUsages::COPY_SRC))
                        .then_some("made without COPY_SRC, so it can't be copied out"),
                ),
                Texture::Declared { buffer: None, .. } => (
                    ResourceKind::Declared,
                    Some("declared for ordering only, with no buffer to show"),
                ),
            };
            PassTexture {
                name: self.textures[id.0].name(),
                kind,
                inspectable: why_not.is_none(),
                why_not,
            }
        };
        compiled
            .order
            .iter()
            .map(|&index| {
                let pass = &self.passes[index];
                PassInfo {
                    name: pass.name,
                    group: self.groups[pass.group].name,
                    reads: pass.reads.iter().map(texture).collect(),
                    writes: pass.writes.iter().map(texture).collect(),
                }
            })
            .collect()
    }

    pub fn begin_group(&mut self, group: RecordingGroup) {
        self.groups.push(group);
    }

    /// The groups the kept passes of a compiled graph fall into, as (group name, pass names)
    /// in run order: what [`RenderGraph::record`] makes an encoder of each.
    pub fn segments(&self, compiled: &CompiledGraph) -> Vec<(&'static str, Vec<&'static str>)> {
        let mut segments: Vec<(usize, &'static str, Vec<&'static str>)> = Vec::new();
        for &index in &compiled.order {
            let pass = &self.passes[index];
            match segments.last_mut() {
                Some((group, _, names)) if *group == pass.group => names.push(pass.name),
                _ => segments.push((pass.group, self.groups[pass.group].name, vec![pass.name])),
            }
        }
        segments
            .into_iter()
            .map(|(_, name, passes)| (name, passes))
            .collect()
    }

    /// Adds a texture that lives outside the graph.
    pub fn import(&mut self, name: &'static str, view: &'a wgpu::TextureView) -> TextureId {
        self.textures.push(Texture::Imported {
            name,
            view: Some(view),
        });
        TextureId(self.textures.len() - 1)
    }

    /// Adds a texture that lives outside the graph and holds nothing past the frame: a pass
    /// that nothing later uses it after may discard it ([`PassContext::store`]).
    pub fn import_scratch(&mut self, name: &'static str, view: &'a wgpu::TextureView) -> TextureId {
        let id = self.import(name, view);
        self.scratch.push(id);
        id
    }

    #[cfg(test)]
    fn import_unbound(&mut self, name: &'static str) -> TextureId {
        self.textures.push(Texture::Imported { name, view: None });
        TextureId(self.textures.len() - 1)
    }

    /// Adds a resource that isn't a texture (a buffer that compute passes fill, say), so
    /// passes can declare they read or write it. Its view in a pass is a placeholder.
    pub fn declare(&mut self, name: &'static str) -> TextureId {
        self.textures.push(Texture::Declared { name, buffer: None });
        TextureId(self.textures.len() - 1)
    }

    /// Declares data passes share, as [`RenderGraph::declare`] does, with the buffer that holds
    /// it, so the frame debugger can copy it out after a pass (Phase 47c).
    pub fn declare_buffer(&mut self, name: &'static str, buffer: &'a wgpu::Buffer) -> TextureId {
        self.textures.push(Texture::Declared {
            name,
            buffer: Some(buffer),
        });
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
        run: impl FnOnce(&mut PassContext<'_>) + MaybeSend + 'a,
    ) {
        self.passes.push(Pass {
            name,
            reads: reads.to_vec(),
            writes: writes.to_vec(),
            group: self.groups.len() - 1,
            run: Box::new(run),
        });
    }

    /// Checks what the frame's passes load and store as they are recorded
    /// ([`Recorded::tile_warnings`]).
    pub fn audit_tiles(&mut self) {
        self.audit = true;
    }

    /// The names of the passes added, culled ones included.
    pub fn pass_names(&self) -> impl Iterator<Item = &'static str> {
        self.passes.iter().map(|pass| pass.name)
    }

    /// Whether a texture's contents end with the frame.
    fn frame_only(&self, texture: TextureId) -> bool {
        matches!(self.textures[texture.0], Texture::Transient(_)) || self.scratch.contains(&texture)
    }

    /// Each texture's last use: the place in the run order of the last pass that reads or
    /// writes it, or past them all for one that outlives the frame.
    fn last_uses(&self, compiled: &CompiledGraph) -> Vec<usize> {
        (0..self.textures.len())
            .map(TextureId)
            .map(|texture| match self.frame_only(texture) {
                false => usize::MAX,
                true => compiled
                    .order
                    .iter()
                    .rposition(|&index| {
                        let pass = &self.passes[index];
                        pass.reads.contains(&texture) || pass.writes.contains(&texture)
                    })
                    .unwrap_or(0),
            })
            .collect()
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

    /// Compiles the graph and records it, group by group (see the module's *Recording groups*):
    /// the pool's groups at once on the worker pool, then the others in order on this thread.
    ///
    /// `before` is what the frame recorded ahead of the graph, and goes to the GPU ahead of it.
    /// What comes back is every command buffer still to submit, in order: `before` and the
    /// groups', unless a submitting group made the graph submit those itself
    /// ([`Recorded::submitted_early`]). `timer` brackets every pass that runs.
    pub fn record(
        self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pool: &mut TexturePool,
        timer: Option<&mut dyn PassTimer>,
        before: Vec<wgpu::CommandBuffer>,
    ) -> Result<Recorded, GraphError> {
        self.record_submitting(device, pool, timer, before, &mut |commands| {
            queue.submit(commands);
        })
    }

    /// [`RenderGraph::record`], with what a submitting group has submitted before it going
    /// through `submit` rather than straight to the queue: the render thread's generating
    /// window submits around the copies of the thread that presents its images (Phase 23).
    pub fn record_submitting(
        self,
        device: &wgpu::Device,
        pool: &mut TexturePool,
        timer: Option<&mut dyn PassTimer>,
        before: Vec<wgpu::CommandBuffer>,
        submit: &mut dyn FnMut(Vec<wgpu::CommandBuffer>),
    ) -> Result<Recorded, GraphError> {
        let mut compiled = self.compile()?;
        let passes_run = self.describe(&compiled);
        let mut last_use = self.last_uses(&compiled);
        if let Some(inspect) = &self.inspect {
            // The frame debugger copies it out after its pass, so it is kept whoever uses it.
            for (last, texture) in last_use.iter_mut().zip(&self.textures) {
                if texture.name() == inspect.texture {
                    *last = usize::MAX;
                }
            }
        }
        let frame_names: Vec<Option<&'static str>> = (0..self.textures.len())
            .map(|i| {
                self.frame_only(TextureId(i))
                    .then(|| self.textures[i].name())
            })
            .collect();
        let audited: Option<Vec<Audited>> = self.audit.then(|| {
            let passes = compiled.order.iter().map(|&index| &self.passes[index]);
            passes
                .map(|pass| Audited {
                    pass: pass.name,
                    uses: pass.reads.iter().chain(&pass.writes).copied().collect(),
                    writes: pass.writes.clone(),
                    attached: Mutex::default(),
                })
                .collect()
        });
        // The inspected resource: its pass and what it is. A pool texture's slot is made
        // copyable; an imported texture or a buffer is copied as it is, when it allows copies.
        enum Inspected<'b> {
            Slot(usize),
            Imported(&'b wgpu::Texture),
            Buffer(&'b wgpu::Buffer),
        }
        let inspect = self.inspect.as_ref().and_then(|inspect| {
            let pass = compiled
                .order
                .iter()
                .map(|&index| &self.passes[index])
                .find(|pass| pass.name == inspect.pass)?;
            let id = pass
                .writes
                .iter()
                .chain(&pass.reads)
                .find(|id| self.textures[id.0].name() == inspect.texture)?;
            let what = match &self.textures[id.0] {
                Texture::Transient(_) => {
                    let slot = compiled.slots[id.0]?;
                    copyable(compiled.slot_descs[slot].format).then_some(Inspected::Slot(slot))?
                }
                Texture::Imported {
                    view: Some(view), ..
                } => {
                    imported_copyable(view).ok()?;
                    Inspected::Imported(view.texture())
                }
                Texture::Declared {
                    buffer: Some(buffer),
                    ..
                } if buffer.usage().contains(wgpu::BufferUsages::COPY_SRC) => {
                    Inspected::Buffer(buffer)
                }
                _ => return None,
            };
            Some((inspect.clone(), pass.name, what))
        });
        let mut slot_descs = compiled.slot_descs.clone();
        if let Some((_, _, Inspected::Slot(slot))) = &inspect {
            slot_descs[*slot].usage |= wgpu::TextureUsages::COPY_SRC;
        }
        pool.prepare(device, &slot_descs);
        compiled.slot_descs = slot_descs;
        pool.ensure_placeholder(device);
        let copy_of = |desc: &TextureDesc| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some("ackee pass capture"),
                size: wgpu::Extent3d {
                    width: desc.width,
                    height: desc.height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: desc.format,
                usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            })
        };
        let pool = &*pool;
        let capture = inspect.map(|(inspect, pass, what)| match what {
            Inspected::Slot(slot) => {
                let desc = compiled.slot_descs[slot];
                let texture = copy_of(&desc);
                (
                    pass,
                    CaptureSource::Texture(&pool.slots[slot].texture),
                    PassCapture {
                        inspect,
                        content: CaptureContent::Texture { desc, texture },
                    },
                )
            }
            Inspected::Imported(source) => {
                let desc = TextureDesc {
                    label: "ackee pass capture",
                    width: source.width(),
                    height: source.height(),
                    format: source.format(),
                    usage: source.usage(),
                };
                let texture = copy_of(&desc);
                (
                    pass,
                    CaptureSource::Texture(source),
                    PassCapture {
                        inspect,
                        content: CaptureContent::Texture { desc, texture },
                    },
                )
            }
            Inspected::Buffer(source) => {
                let copied = source.size().min(BUFFER_CAPTURE_LIMIT) & !3;
                let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("ackee pass capture"),
                    size: copied.max(4),
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                });
                (
                    pass,
                    CaptureSource::Buffer(source),
                    PassCapture {
                        inspect,
                        content: CaptureContent::Buffer {
                            buffer,
                            copied,
                            size: source.size(),
                        },
                    },
                )
            }
        });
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
        let RenderGraph { passes, groups, .. } = self;
        let capture_copy = capture.as_ref().map(|(pass, source, capture)| {
            let target = match &capture.content {
                CaptureContent::Texture { texture, .. } => CaptureSource::Texture(texture),
                CaptureContent::Buffer { buffer, .. } => CaptureSource::Buffer(buffer),
            };
            (*pass, *source, target)
        });
        let mut passes: Vec<Option<Pass<'a>>> = passes.into_iter().map(Some).collect();
        // The timer's slots, laid out before anything records: a pass's slot is its place in
        // the run order, whichever thread records it.
        let timer: Option<&dyn PassTimer> = timer.map(|timer| {
            let names: Vec<&'static str> = compiled
                .order
                .iter()
                .map(|&index| passes[index].as_ref().expect("each pass runs once").name)
                .collect();
            timer.plan(&names);
            &*timer
        });
        let mut segments: Vec<(usize, Segment<'a>)> = Vec::new();
        for (slot, &index) in compiled.order.iter().enumerate() {
            let pass = passes[index].take().expect("each pass runs once");
            match segments.last_mut() {
                Some((group, segment)) if *group == pass.group => segment.passes.push((slot, pass)),
                _ => segments.push((
                    pass.group,
                    Segment {
                        group: groups[pass.group],
                        passes: vec![(slot, pass)],
                    },
                )),
            }
        }
        let segments: Vec<Segment<'a>> = segments.into_iter().map(|(_, s)| s).collect();
        let recorder = Recorder {
            device,
            views: &views,
            timer,
            filed: ackee_core::profile::filed_under(),
            capture: capture_copy,
            last_use: &last_use,
            audited: audited.as_deref(),
        };
        // From the first group that submits on, everything records into one encoder on this
        // thread, as the frame did before it had groups: a pass that submits its encoder then
        // submits exactly what it always did, after everything before it.
        let serial_from = segments
            .iter()
            .position(|segment| segment.group.submits)
            .unwrap_or(segments.len());
        let mut segments: Vec<Option<Segment<'a>>> = segments.into_iter().map(Some).collect();
        let outputs: Vec<Mutex<Vec<wgpu::CommandBuffer>>> =
            (0..segments.len()).map(|_| Mutex::default()).collect();
        let mut pooled: Vec<(usize, Segment<'a>)> = Vec::new();
        for (index, segment) in segments.iter_mut().enumerate().take(serial_from) {
            if segment.as_ref().is_some_and(|s| s.group.on_pool) {
                pooled.push((index, segment.take().expect("taken once")));
            }
        }
        recorder.record_pooled(pooled, &outputs);
        for (index, segment) in segments.iter_mut().enumerate().take(serial_from) {
            if let Some(segment) = segment.take() {
                *outputs[index].lock().expect("not poisoned") = recorder.record(segment);
            }
        }
        let mut commands = before;
        for output in outputs.iter().take(serial_from) {
            commands.append(&mut output.lock().expect("not poisoned"));
        }
        let submitted_early = serial_from < segments.len();
        if submitted_early {
            {
                ackee_core::profile_scope!("render submit before the upscaler");
                submit(std::mem::take(&mut commands));
            }
            let rest: Vec<Segment<'a>> = segments
                .iter_mut()
                .skip(serial_from)
                .map(|segment| segment.take().expect("taken once"))
                .collect();
            commands = recorder.record_serial(rest);
        }
        let tile_warnings =
            audited.map_or_else(Vec::new, |passes| tile_warnings(&passes, &frame_names));
        Ok(Recorded {
            tile_warnings,
            compiled,
            commands,
            submitted_early,
            passes: passes_run,
            capture: capture.map(|(_, _, capture)| capture),
        })
    }
}

/// What every group's recording shares: read-only, so the pool's threads share one.
struct Recorder<'r> {
    device: &'r wgpu::Device,
    views: &'r [&'r wgpu::TextureView],
    timer: Option<&'r dyn PassTimer>,
    /// The profiler frame the graph's thread files under, which its workers file under too.
    filed: Option<u64>,
    /// The pass after which to copy a texture or buffer into the frame debugger's capture.
    capture: Option<(&'static str, CaptureSource<'r>, CaptureSource<'r>)>,
    last_use: &'r [usize],
    /// The audit of each pass that runs, in order ([`RenderGraph::audit_tiles`]).
    audited: Option<&'r [Audited]>,
}

impl Recorder<'_> {
    /// One segment into an encoder of its own, finished: the command buffers it made.
    fn record(&self, segment: Segment<'_>) -> Vec<wgpu::CommandBuffer> {
        let _group = ackee_core::profile::scope(segment.group.name);
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some(segment.group.name),
            });
        let mut finished = Vec::new();
        self.run(segment, &mut encoder, &mut finished);
        {
            ackee_core::profile_scope!("finish encoder");
            finished.push(encoder.finish());
        }
        finished
    }

    /// Segments one after another into one encoder, on this thread.
    fn record_serial(&self, segments: Vec<Segment<'_>>) -> Vec<wgpu::CommandBuffer> {
        let label = segments.first().map_or("ackee frame", |s| s.group.name);
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some(label) });
        let mut finished = Vec::new();
        for segment in segments {
            let _group = ackee_core::profile::scope(segment.group.name);
            self.run(segment, &mut encoder, &mut finished);
        }
        {
            ackee_core::profile_scope!("finish encoder");
            finished.push(encoder.finish());
        }
        finished
    }

    fn run(
        &self,
        segment: Segment<'_>,
        encoder: &mut wgpu::CommandEncoder,
        finished: &mut Vec<wgpu::CommandBuffer>,
    ) {
        let mut context = PassContext {
            encoder,
            views: self.views,
            device: self.device,
            label: segment.group.name,
            finished,
            pass: "",
            slot: 0,
            last_use: self.last_use,
        };
        for (slot, pass) in segment.passes {
            let _scope = ackee_core::profile::scope(pass.name);
            // Each pass is a debug group named as the graph names it, so a GPU capture
            // (Xcode's Metal debugger, PIX, RenderDoc) shows the frame pass by pass.
            context.pass = pass.name;
            context.slot = slot;
            context.encoder.push_debug_group(pass.name);
            if let Some(timer) = self.timer {
                timer.begin(context.encoder, slot);
            }
            let name = pass.name;
            if self.audited.is_some() {
                ATTACHED.set(Some(Vec::new()));
            }
            pass.run.run(&mut context);
            if let Some(audited) = self.audited {
                let found = ATTACHED.take().unwrap_or_default();
                let found = found.into_iter().filter_map(|attached| {
                    let id = self.views.iter().position(|view| **view == attached.view)?;
                    Some((TextureId(id), attached.loads, attached.stores))
                });
                let mut slot = audited[slot].attached.lock().expect("not poisoned");
                slot.extend(found);
            }
            if let Some(timer) = self.timer {
                timer.end(context.encoder, slot);
            }
            context.encoder.pop_debug_group();
            match self.capture.filter(|(after, ..)| *after == name) {
                Some((_, CaptureSource::Texture(source), CaptureSource::Texture(copy))) => {
                    context.encoder.copy_texture_to_texture(
                        source.as_image_copy(),
                        copy.as_image_copy(),
                        copy.size(),
                    );
                }
                Some((_, CaptureSource::Buffer(source), CaptureSource::Buffer(copy))) => {
                    let bytes = copy.size().min(source.size()) & !3;
                    if bytes > 0 {
                        context
                            .encoder
                            .copy_buffer_to_buffer(source, 0, copy, 0, bytes);
                    }
                }
                _ => {}
            }
        }
    }

    /// The pool's segments into `outputs` at their indices: this thread and as many workers as
    /// there are segments left take the next one in declaration order until none is left. With
    /// one thread this thread records them all, in order.
    #[cfg(not(target_arch = "wasm32"))]
    fn record_pooled(
        &self,
        segments: Vec<(usize, Segment<'_>)>,
        outputs: &[Mutex<Vec<wgpu::CommandBuffer>>],
    ) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        if segments.is_empty() {
            return;
        }
        let count = segments.len();
        let queue: Vec<Mutex<Option<(usize, Segment<'_>)>>> =
            segments.into_iter().map(|s| Mutex::new(Some(s))).collect();
        let next = AtomicUsize::new(0);
        let work = || {
            while let Some(slot) = queue.get(next.fetch_add(1, Ordering::Relaxed)) {
                let (index, segment) = slot
                    .lock()
                    .expect("not poisoned")
                    .take()
                    .expect("each segment is taken once");
                *outputs[index].lock().expect("not poisoned") = self.record(segment);
            }
        };
        let filed = self.filed;
        let work = &work;
        // One thread is no pool at all; otherwise every worker may help, this thread being
        // one more.
        let helpers = match ackee_core::tasks::thread_count() {
            1 => 0,
            workers => (count - 1).min(workers),
        };
        ackee_core::tasks::scope_here(|scope| {
            for _ in 0..helpers {
                scope.spawn(move || {
                    // Filed under the frame being drawn, whichever worker this is.
                    let before = ackee_core::profile::filed_under();
                    ackee_core::profile::file_thread_under(filed);
                    work();
                    ackee_core::profile::file_thread_under(before);
                });
            }
            work();
        });
    }

    /// wasm32 has no pool: the segments record here, in order.
    #[cfg(target_arch = "wasm32")]
    fn record_pooled(
        &self,
        segments: Vec<(usize, Segment<'_>)>,
        outputs: &[Mutex<Vec<wgpu::CommandBuffer>>],
    ) {
        for (index, segment) in segments {
            *outputs[index].lock().expect("not poisoned") = self.record(segment);
        }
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
    texture: wgpu::Texture,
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
                        texture,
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

    /// What the held textures take on the GPU (Phase 47b), the placeholder aside.
    pub fn bytes(&self) -> u64 {
        self.slots
            .iter()
            .map(|slot| texture_desc_bytes(&slot.desc))
            .sum()
    }

    /// The labels the held textures were made under, which the GPU allocator files them by
    /// (Phase 47b).
    pub fn labels(&self) -> Vec<&'static str> {
        self.slots.iter().map(|slot| slot.desc.label).collect()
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

    /// The audit of passes given as name, reads, writes and what each attaches (the texture,
    /// whether it loads, whether it stores).
    fn audited(
        pass: &'static str,
        reads: &[TextureId],
        writes: &[TextureId],
        attached: &[(TextureId, bool, bool)],
    ) -> Audited {
        Audited {
            pass,
            uses: reads.iter().chain(writes).copied().collect(),
            writes: writes.to_vec(),
            attached: Mutex::new(attached.to_vec()),
        }
    }

    #[test]
    fn the_tile_audit_catches_what_a_tile_gpu_pays_for_nothing() {
        let [hdr, depth, out] = [0, 1, 2].map(TextureId);
        // The output outlives the frame.
        let names = [Some("hdr"), Some("depth"), None];
        let frame = |loads_hdr, stores_depth| {
            [
                audited(
                    "forward",
                    &[],
                    &[hdr, depth],
                    &[(hdr, loads_hdr, true), (depth, false, stores_depth)],
                ),
                // Drawing over what the forward pass left: a load that is worth it.
                audited("transparent", &[], &[hdr], &[(hdr, true, true)]),
                audited("post", &[hdr], &[out], &[(out, true, true)]),
            ]
        };
        assert_eq!(tile_warnings(&frame(false, false), &names), []);
        assert_eq!(
            tile_warnings(&frame(false, true), &names),
            [TileWarning::StoresUnused {
                pass: "forward",
                texture: "depth"
            }]
        );
        assert_eq!(
            tile_warnings(&frame(true, false), &names),
            [TileWarning::LoadsUnwritten {
                pass: "forward",
                texture: "hdr"
            }]
        );
        // A second render pass of the same pass loads what the first stored, and only what the
        // last one stores leaves the tile.
        let cut = [audited(
            "forward",
            &[],
            &[depth],
            &[(depth, false, true), (depth, true, false)],
        )];
        assert_eq!(tile_warnings(&cut, &names), []);
        let secret = [audited("ink", &[], &[out], &[(depth, true, true)])];
        assert_eq!(
            tile_warnings(&secret, &names),
            [TileWarning::Undeclared {
                pass: "ink",
                texture: "depth"
            }]
        );
    }

    #[test]
    fn a_texture_is_kept_until_the_last_pass_that_uses_it() {
        let mut graph = RenderGraph::new();
        let out = graph.import_unbound("output");
        let hdr = graph.create(desc("hdr", 8));
        let depth = graph.create(desc("depth", 8));
        graph.add_pass("forward", &[], &[hdr, depth], |_| {});
        graph.add_pass("water", &[hdr, depth], &[hdr], |_| {});
        graph.add_pass("post", &[hdr], &[out], |_| {});
        let compiled = graph.compile().unwrap();
        let last = graph.last_uses(&compiled);
        assert_eq!([last[depth.0], last[hdr.0]], [1, 2]);
        assert_eq!(last[out.0], usize::MAX, "it outlives the frame");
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
    fn kept_passes_record_in_runs_of_their_group_in_declaration_order() {
        let mut graph = RenderGraph::new();
        let out = graph.import_unbound("output");
        let shadow = graph.create(desc("shadow", 8));
        let unused = graph.create(desc("unused", 8));
        graph.add_pass("skinning", &[], &[out], |_| {});
        graph.begin_group(RecordingGroup::pool("shadows"));
        graph.add_pass("cascades", &[], &[shadow], |_| {});
        graph.add_pass("local lights", &[], &[shadow], |_| {});
        graph.begin_group(RecordingGroup::pool("forward"));
        graph.add_pass("debug view", &[], &[unused], |_| {});
        graph.add_pass("forward", &[shadow], &[out], |_| {});
        graph.begin_group(RecordingGroup::in_order("ui"));
        graph.add_pass("ui", &[], &[out], |_| {});
        // A group begun again is an encoder of its own, after the one between.
        graph.begin_group(RecordingGroup::pool("shadows"));
        graph.add_pass("late", &[], &[out], |_| {});
        let compiled = graph.compile().unwrap();
        assert_eq!(compiled.culled, ["debug view"]);
        assert_eq!(
            graph.segments(&compiled),
            [
                ("ackee frame", vec!["skinning"]),
                ("shadows", vec!["cascades", "local lights"]),
                ("forward", vec!["forward"]),
                ("ui", vec!["ui"]),
                ("shadows", vec!["late"]),
            ]
        );
    }

    #[test]
    fn a_submitting_group_is_recorded_in_order() {
        let upscale = RecordingGroup::pool("upscale").submitting(true);
        assert!(upscale.submits && !upscale.on_pool);
        let fsr = RecordingGroup::in_order("upscale").submitting(false);
        assert!(!fsr.submits && !fsr.on_pool);
        assert!(RecordingGroup::pool("post").submitting(false).on_pool);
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
