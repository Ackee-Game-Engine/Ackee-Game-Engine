//! The highlight: an outline round an entity and everything under it, which can show through
//! whatever stands in front of it
//! ([ADR 0153](../../../docs/adr/0153-six-things-a-game-asked-for.md)).
//!
//! A game marks something for the player -- an objective behind a wall, a teammate in the fog,
//! the thing the cursor is on -- and until now had to draw the mark itself, as a sprite or a
//! second model, because the ink outline ([`crate::toon`]) is of the whole picture and stops at
//! the first surface. This is a silhouette of the entity's own meshes, lined at its edge, where
//! it is seen and where it is hidden, each or both.
//!
//! How it is drawn. The highlighted entities' meshes are drawn again into a mask the size of
//! the frame, through the pre-pass's own vertex stages (so a skinned, posed, morphing or
//! swaying mesh lands exactly where the pre-pass put it): once with no depth test, marking
//! where each is, and once over the pre-pass's depth, marking where it is the nearest surface.
//! A pass over the whole frame then lines the mask's edges and, where asked, fills what is
//! hidden. It goes over the lit scene after everything that blends and before the temporal
//! filter, which resolves the line like any other edge; nothing of it is in the frame graph
//! while no entity is highlighted.
//!
//! What it applies to: meshes and skinned meshes of the entity and its descendants, drawn by
//! the vertex path while they are highlighted. Not virtual geometry, terrain, foliage, crowds,
//! hair strands or particles, and nothing outside the pictures.

use std::borrow::Cow;
use std::collections::HashMap;

use ackee_ecs::{Component, Entity, World};
use bytemuck::{Pod, Zeroable};

/// The most looks one frame draws: every highlighted entity's (colour, width, mode, fill),
/// counted once each. A frame with more draws the rest with the last.
pub const MAX_HIGHLIGHT_STYLES: usize = 15;

/// The height a highlight's width is given at, in pixels: at 2160 lines it is twice as wide.
pub const HIGHLIGHT_REFERENCE_HEIGHT: f32 = 1080.0;

/// The widest a line can be, at [`HIGHLIGHT_REFERENCE_HEIGHT`]: the taps reach no further.
pub const MAX_HIGHLIGHT_WIDTH: f32 = 8.0;

/// Where a highlight shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u32)]
pub enum HighlightMode {
    /// Where the entity is seen and where it is hidden: its whole silhouette.
    #[default]
    Always = 0,
    /// Only where the entity is the nearest surface: an outline that walls cut off.
    Visible = 1,
    /// Only where something stands in front of the entity: nothing while it is in plain sight.
    Hidden = 2,
}

impl HighlightMode {
    /// From a number, as a field carries it; anything else is [`HighlightMode::Always`].
    pub fn from_raw(value: u32) -> Self {
        match value {
            1 => Self::Visible,
            2 => Self::Hidden,
            _ => Self::Always,
        }
    }
}

/// An outline round an entity and its descendants.
///
/// The nearest one wins: an entity's own, else its parent's, and so on up. A descendant that
/// wants none under a highlighted parent carries a default one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Highlight {
    /// The line's colour, linear RGB as the screen shows it (not lit, not fogged, not exposed),
    /// and how much of it there is: an alpha of 0 is no highlight at all.
    pub color: [f32; 4],
    /// The line's width in pixels at 1080 lines, outside the silhouette; scaled with the
    /// frame's height, up to [`MAX_HIGHLIGHT_WIDTH`].
    pub width: f32,
    /// Where it shows.
    pub mode: HighlightMode,
    /// How much of the colour fills the silhouette where it is hidden, 0 to 1: a ghost of the
    /// thing behind the wall, beside its outline. Never where the entity is seen.
    pub fill: f32,
}

impl Default for Highlight {
    fn default() -> Self {
        Self::NONE
    }
}

impl Component for Highlight {}

impl Highlight {
    /// What an entity has without one: no line.
    pub const NONE: Self = Self {
        color: [1.0, 1.0, 1.0, 0.0],
        width: 2.0,
        mode: HighlightMode::Always,
        fill: 0.0,
    };

    /// Whether this draws nothing: no alpha, or no width and no fill.
    pub fn is_none(&self) -> bool {
        let style = self.sanitized();
        style.color[3] <= 0.0 || (style.width <= 0.0 && style.fill <= 0.0)
    }

    /// The same highlight with every value in its range: a colour at or above zero, an alpha
    /// and a fill from 0 to 1, a width from 0 to [`MAX_HIGHLIGHT_WIDTH`]; anything that is not
    /// a number is 0.
    pub fn sanitized(&self) -> Self {
        let number = |v: f32| if v.is_finite() { v } else { 0.0 };
        let [r, g, b, a] = self.color.map(number);
        Self {
            color: [r.max(0.0), g.max(0.0), b.max(0.0), a.clamp(0.0, 1.0)],
            width: number(self.width).clamp(0.0, MAX_HIGHLIGHT_WIDTH),
            mode: self.mode,
            fill: number(self.fill).clamp(0.0, 1.0),
        }
    }
}

/// Every entity drawn with a highlight, and the highlight: the nearest [`Highlight`] at or
/// above it in the hierarchy, where that is not [none](Highlight::is_none).
pub fn resolved(world: &World) -> HashMap<Entity, Highlight> {
    let mut found: Vec<(usize, Entity, Highlight)> = world
        .query_ref::<(Entity, &Highlight)>()
        .map(|(entity, highlight)| (depth(world, entity), entity, *highlight))
        .collect();
    let mut out = HashMap::new();
    if found.iter().all(|(_, _, h)| h.is_none()) {
        return out;
    }
    // Shallowest first, so a deeper one is written over the subtree its ancestor's reached;
    // ties by entity so the result does not depend on the query's order.
    found.sort_by_key(|(depth, entity, _)| (*depth, entity.to_bits()));
    for (_, entity, highlight) in found {
        let none = highlight.is_none();
        for e in ackee_scene::hierarchy::with_descendants(world, entity) {
            match none {
                true => {
                    out.remove(&e);
                }
                false => {
                    out.insert(e, highlight.sanitized());
                }
            }
        }
    }
    out
}

/// How many parents an entity has above it.
fn depth(world: &World, entity: Entity) -> usize {
    let mut depth = 0;
    let mut at = entity;
    while let Some(parent) = world.get::<ackee_scene::hierarchy::Parent>(at) {
        depth += 1;
        at = parent.0;
        // A cycle is not a hierarchy; stop rather than spin.
        if depth > 4096 {
            break;
        }
    }
    depth
}

/// The frame's highlights as the passes draw them: its looks, numbered, and each highlighted
/// entity's number.
#[derive(Debug, Clone, Default)]
pub(crate) struct HighlightStyles {
    /// The looks, in the order they are numbered: by colour, width, mode and fill, so the
    /// numbering does not depend on which entity was met first.
    pub styles: Vec<Highlight>,
    /// Each highlighted entity's look, as an index into `styles`.
    pub of: HashMap<Entity, u8>,
}

impl HighlightStyles {
    pub fn new(resolved: &HashMap<Entity, Highlight>) -> Self {
        let key = |h: &Highlight| {
            (
                h.color.map(f32::to_bits),
                h.width.to_bits(),
                h.mode as u32,
                h.fill.to_bits(),
            )
        };
        let mut styles: Vec<Highlight> = Vec::new();
        for highlight in resolved.values() {
            if !styles.iter().any(|s| key(s) == key(highlight)) {
                styles.push(*highlight);
            }
        }
        styles.sort_by_key(key);
        // One look too many draws as the last that fits: a wrong colour, not a missing line.
        let last = MAX_HIGHLIGHT_STYLES - 1;
        let of = resolved
            .iter()
            .map(|(entity, highlight)| {
                let index = styles
                    .iter()
                    .position(|s| key(s) == key(highlight))
                    .unwrap_or(0)
                    .min(last);
                (*entity, index as u8)
            })
            .collect();
        styles.truncate(MAX_HIGHLIGHT_STYLES);
        Self { styles, of }
    }

    pub fn is_empty(&self) -> bool {
        self.of.is_empty()
    }
}

/// What a look writes into the mask where its entity is hidden (`visible` false) and where it
/// is seen: its number, one up, twice, and one more where seen. Zero is no highlight.
pub(crate) fn mask_code(style: u8, visible: bool) -> u8 {
    (style + 1) * 2 + u8::from(visible)
}

/// The mask's format: one byte a pixel, a look's [`mask_code`].
pub(crate) const HIGHLIGHT_MASK_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;

/// The composite pass's uniform. Must match `HighlightParams` in `highlight.wesl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct HighlightUniform {
    /// Each look's colour before the exposure, and its alpha.
    pub colors: [[f32; 4]; 16],
    /// Each look's x: width in this frame's pixels, y: mode, z: fill.
    pub looks: [[f32; 4]; 16],
    /// x: the widest look's width in pixels, y: 1 when the exposure is metered, z: the
    /// exposure multiplier where it is not, w: how many looks there are
    pub frame: [f32; 4],
    /// xy: the frame's size in pixels, z: how many of `rings` there are
    pub size: [f32; 4],
    /// The distances the lines are searched at, in pixels, nearest first
    /// ([`search_rings`]).
    pub rings: [[f32; 4]; MAX_HIGHLIGHT_RINGS / 4],
}

/// The most distances one frame's lines are searched at: room for every look's own width.
pub(crate) const MAX_HIGHLIGHT_RINGS: usize = 16;

/// How many distances a width is searched at when it has them all: its quarters.
const RINGS_PER_WIDTH: u32 = 4;

/// The most distances a frame is searched at while any of them is a width's inner quarter.
/// Two widths have every quarter of both; a frame with more keeps each width's own distance
/// and gives the quarters to the widest first.
const INNER_RING_BUDGET: usize = 8;

/// The distances from a pixel at which the pass looks for a silhouette, in pixels, nearest
/// first, for looks of these widths (in this frame's pixels).
///
/// A pixel is on a look's line where a tap within that look's width of it lands on the look's
/// silhouette, so every width needs a distance of its own: searched only at quarters of the
/// widest, a look under a quarter as wide was never found and one exactly a quarter was found
/// only on its fading edge. Each distinct width is here itself, and its three inner quarters
/// with it while there is room, which find a silhouette too thin for the outer ring to land
/// on. One width gives its four quarters.
pub(crate) fn search_rings(widths: impl IntoIterator<Item = f32>) -> Vec<f32> {
    let mut distinct: Vec<f32> = widths.into_iter().filter(|w| *w > 0.0).collect();
    distinct.sort_by(|a, b| b.total_cmp(a));
    distinct.dedup_by(|a, b| a.to_bits() == b.to_bits());
    distinct.truncate(MAX_HIGHLIGHT_RINGS);
    let mut rings = distinct.clone();
    'quarters: for width in &distinct {
        for step in (1..RINGS_PER_WIDTH).rev() {
            if rings.len() >= INNER_RING_BUDGET {
                break 'quarters;
            }
            let ring = width * step as f32 / RINGS_PER_WIDTH as f32;
            if !rings.iter().any(|r| r.to_bits() == ring.to_bits()) {
                rings.push(ring);
            }
        }
    }
    rings.sort_by(f32::total_cmp);
    rings
}

impl HighlightUniform {
    /// `inked` turns a look's colour into the one that comes out as that colour once the
    /// frame is tonemapped and graded ([`crate::toon::ink_before_tonemap`]).
    pub fn new(
        styles: &[Highlight],
        inked: impl Fn([f32; 3]) -> [f32; 3],
        metered: bool,
        exposure: f32,
        size: (u32, u32),
    ) -> Self {
        let scale = size.1 as f32 / HIGHLIGHT_REFERENCE_HEIGHT;
        let mut colors = [[0.0; 4]; 16];
        let mut looks = [[0.0; 4]; 16];
        let mut widest = 0.0f32;
        for (i, style) in styles.iter().take(MAX_HIGHLIGHT_STYLES).enumerate() {
            let [r, g, b, a] = style.color;
            let [r, g, b] = inked([r, g, b]);
            colors[i] = [r, g, b, a];
            // A line asked for is at least a pixel wide, however small the frame.
            let width = match style.width > 0.0 {
                true => (style.width * scale).max(1.0),
                false => 0.0,
            };
            looks[i] = [width, style.mode as u32 as f32, style.fill, 0.0];
            widest = widest.max(width);
        }
        let found = search_rings(looks.iter().map(|look| look[0]));
        let mut rings = [[0.0; 4]; MAX_HIGHLIGHT_RINGS / 4];
        for (i, ring) in found.iter().enumerate() {
            rings[i / 4][i % 4] = *ring;
        }
        Self {
            colors,
            looks,
            frame: [
                widest,
                f32::from(u8::from(metered)),
                exposure.max(1e-6),
                styles.len().min(MAX_HIGHLIGHT_STYLES) as f32,
            ],
            size: [size.0 as f32, size.1 as f32, found.len() as f32, 0.0],
            rings,
        }
    }
}

/// The composite pass: its pipeline, its uniform and the bind group over the frame's mask.
pub(crate) struct HighlightGpu {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    /// The bind group, and the size of the mask it was made over.
    group: Option<((u32, u32), wgpu::BindGroup)>,
}

impl HighlightGpu {
    pub(crate) fn new(
        device: &wgpu::Device,
        source: &str,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee highlight shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(source)),
        });
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee highlight layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                texture(1),
                texture(2),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee highlight pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee highlight"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_highlight"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_highlight"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::post::HDR_FORMAT,
                    // Over the scene by the line's coverage; the scene's own alpha is kept.
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::SrcAlpha,
                            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::Zero,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache,
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee highlight uniform"),
            size: size_of::<HighlightUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            layout,
            pipeline,
            uniform,
            group: None,
        }
    }

    /// Writes this frame's uniform and makes the bind group over `mask` (of `size`), if the
    /// last one was over another.
    pub(crate) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        uniform: &HighlightUniform,
        size: (u32, u32),
        mask: &wgpu::TextureView,
        exposure: &wgpu::TextureView,
    ) {
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(uniform));
        if self.group.as_ref().is_some_and(|(made, _)| *made == size) {
            return;
        }
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee highlight"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(mask),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(exposure),
                },
            ],
        });
        self.group = Some((size, group));
    }

    /// Forgets the bind group: the mask it was over is gone.
    pub(crate) fn mask_changed(&mut self) {
        self.group = None;
    }

    /// Draws the lines over `hdr`.
    pub(crate) fn record(&self, encoder: &mut wgpu::CommandEncoder, hdr: &wgpu::TextureView) {
        let Some((_, group)) = &self.group else {
            return;
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ackee highlight"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: hdr,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: crate::gpu_timing::stamp().render(),
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, group, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_scene::hierarchy::set_parent;

    fn red() -> Highlight {
        Highlight {
            color: [1.0, 0.0, 0.0, 1.0],
            ..Highlight::NONE
        }
    }

    #[test]
    fn no_alpha_or_nothing_to_draw_is_no_highlight() {
        assert!(Highlight::NONE.is_none());
        assert!(!red().is_none());
        assert!(
            Highlight {
                width: 0.0,
                ..red()
            }
            .is_none(),
            "no line and no fill"
        );
        assert!(
            !Highlight {
                width: 0.0,
                fill: 0.5,
                ..red()
            }
            .is_none(),
            "a fill alone is something"
        );
        let wild = Highlight {
            color: [f32::NAN, -1.0, 2.0, 7.0],
            width: 99.0,
            mode: HighlightMode::Hidden,
            fill: f32::INFINITY,
        }
        .sanitized();
        assert_eq!(wild.color, [0.0, 0.0, 2.0, 1.0]);
        assert_eq!(wild.width, MAX_HIGHLIGHT_WIDTH);
        assert_eq!(wild.fill, 0.0, "not a number is none");
        assert_eq!(HighlightMode::from_raw(2), HighlightMode::Hidden);
        assert_eq!(HighlightMode::from_raw(9), HighlightMode::Always);
    }

    #[test]
    fn the_nearest_highlight_up_the_hierarchy_wins() {
        let mut world = World::new();
        let parent = world.spawn_bundle((red(),));
        let child = world.spawn_bundle(());
        let plain = world.spawn_bundle((Highlight::NONE,));
        let under_plain = world.spawn_bundle(());
        let blue = Highlight {
            color: [0.0, 0.0, 1.0, 1.0],
            ..Highlight::NONE
        };
        let own = world.spawn_bundle((blue,));
        let alone = world.spawn_bundle(());
        for (child, parent) in [
            (child, parent),
            (plain, parent),
            (under_plain, plain),
            (own, child),
        ] {
            set_parent(&mut world, child, Some(parent), false).unwrap();
        }
        let found = resolved(&world);
        assert_eq!(found.get(&parent), Some(&red()));
        assert_eq!(found.get(&child), Some(&red()), "its parent's");
        assert_eq!(found.get(&plain), None, "a default one under a parent's");
        assert_eq!(found.get(&under_plain), None, "and what is under that");
        assert_eq!(found.get(&own), Some(&blue), "its own, nearer");
        assert_eq!(found.get(&alone), None);
    }

    #[test]
    fn looks_are_numbered_the_same_whoever_is_met_first() {
        let mut world = World::new();
        let blue = Highlight {
            color: [0.0, 0.0, 1.0, 1.0],
            ..Highlight::NONE
        };
        let a = world.spawn_bundle((red(),));
        let b = world.spawn_bundle((blue,));
        let c = world.spawn_bundle((red(),));
        let styles = HighlightStyles::new(&resolved(&world));
        assert_eq!(styles.styles.len(), 2, "two looks among three entities");
        assert_eq!(styles.of[&a], styles.of[&c]);
        assert_ne!(styles.of[&a], styles.of[&b]);
        // Blue sorts first: its red is 0.
        assert_eq!(styles.styles[usize::from(styles.of[&b])], blue);
        assert_eq!(styles.of[&b], 0);
        assert_eq!((mask_code(0, false), mask_code(0, true)), (2, 3));
        assert_eq!(mask_code(14, true), 31);
        // One look too many draws as the last that fits.
        let mut many = HashMap::new();
        for i in 0..20u32 {
            let entity = world.spawn_bundle(());
            many.insert(
                entity,
                Highlight {
                    width: 1.0 + i as f32 * 0.25,
                    ..red()
                },
            );
        }
        let styles = HighlightStyles::new(&many);
        assert_eq!(styles.styles.len(), MAX_HIGHLIGHT_STYLES);
        assert!(
            styles
                .of
                .values()
                .all(|&i| usize::from(i) < MAX_HIGHLIGHT_STYLES)
        );
    }

    #[test]
    fn a_width_is_given_at_1080_lines_and_is_never_under_a_pixel() {
        let style = Highlight {
            width: 3.0,
            ..red()
        };
        let at = |height| {
            HighlightUniform::new(&[style], |c| c, false, 1.0, (height * 16 / 9, height)).looks[0]
                [0]
        };
        assert_eq!(at(1080), 3.0);
        assert_eq!(at(2160), 6.0);
        assert_eq!(at(180), 1.0, "half a pixel asked for is one");
    }

    /// Whether a look of `width` is found at all: some ring is within its width.
    fn reached(rings: &[f32], width: f32) -> bool {
        rings.iter().any(|ring| *ring <= width)
    }

    #[test]
    fn every_look_is_searched_at_its_own_width_whatever_else_is_on_screen() {
        // One width: its four quarters, as a frame with one look always had.
        assert_eq!(search_rings([8.0]), [2.0, 4.0, 6.0, 8.0]);
        assert_eq!(search_rings([3.0, 3.0, 0.0]), [0.75, 1.5, 2.25, 3.0]);
        assert!(
            search_rings([0.0, 0.0]).is_empty(),
            "no line, nothing to look for"
        );
        // A thin line beside a wide one: searched only at the wide one's quarters (2, 4, 6
        // and 8) the thin one was never found. Both have every quarter of their own.
        let pair = search_rings([8.0, 1.5]);
        assert_eq!(pair, [0.375, 0.75, 1.125, 1.5, 2.0, 4.0, 6.0, 8.0]);
        assert!(reached(&pair, 1.5) && pair.contains(&1.5) && pair.contains(&8.0));
        // The default width beside the widest shares the ring at 2 and still has its own
        // inner ones, so it is not found only on its fading edge.
        let shared = search_rings([8.0, 2.0]);
        assert_eq!(shared, [0.5, 1.0, 1.5, 2.0, 4.0, 6.0, 8.0]);
        // More widths than the quarters have room for: each still has its own distance.
        let widths: Vec<f32> = (0..MAX_HIGHLIGHT_STYLES).map(|i| 1.0 + i as f32).collect();
        let many = search_rings(widths.iter().copied());
        assert_eq!(many.len(), MAX_HIGHLIGHT_STYLES);
        assert!(widths.iter().all(|w| many.contains(w)));
        assert!(many.is_sorted(), "nearest first");
        // And the uniform carries them, with their count.
        let styles = [
            Highlight {
                width: 8.0,
                ..red()
            },
            Highlight {
                width: 1.5,
                ..red()
            },
        ];
        let uniform = HighlightUniform::new(&styles, |c| c, false, 1.0, (1920, 1080));
        assert_eq!(uniform.size[2], 8.0);
        assert_eq!(uniform.rings[0], [0.375, 0.75, 1.125, 1.5]);
        assert_eq!(uniform.rings[1], [2.0, 4.0, 6.0, 8.0]);
    }
}
