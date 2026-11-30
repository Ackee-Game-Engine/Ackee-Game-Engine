//! The shell's own small GPU device, and egui drawn with it.
//!
//! Opening it is most of a start, so it asks for as little as it can: one backend at a time,
//! in an order, taking the first that has an adapter. An instance over every backend
//! enumerates every backend's adapters, and on Windows D3D12's enumeration alone was about
//! 2.8 s of the editor's start (`docs/perf.md`, "The editor's start").

use wgpu::Backends;

/// The backends tried when neither the caller nor `WGPU_BACKEND` names one, first to last.
///
/// Windows: in the order they reached a window's first frame on the development machine
/// (`docs/perf.md`, "The UI shell's start"): OpenGL in about 0.7 s, Vulkan in about 1.0 s, and
/// Direct3D 12 in nearly 10 s, almost all of it wgpu opening a device on every adapter to list
/// them. OpenGL's present did not wait for the display there, so the shell paces its
/// animations itself; a program that would rather have Vulkan's says so in
/// [`ShellOptions::backends`](super::ShellOptions::backends).
#[cfg(windows)]
pub const DEFAULT_BACKENDS: &[Backends] = &[Backends::GL, Backends::VULKAN, Backends::DX12];
/// The backends tried when neither the caller nor `WGPU_BACKEND` names one, first to last.
#[cfg(target_vendor = "apple")]
pub const DEFAULT_BACKENDS: &[Backends] = &[Backends::METAL];
/// The backends tried when neither the caller nor `WGPU_BACKEND` names one, first to last.
/// Not measured here yet: wgpu's own order.
#[cfg(not(any(windows, target_vendor = "apple")))]
pub const DEFAULT_BACKENDS: &[Backends] = &[Backends::VULKAN, Backends::GL];

/// The backends to try, in order: what the caller asked for and nothing else; else what
/// `WGPU_BACKEND` names, as one instance; else [`DEFAULT_BACKENDS`] one at a time.
pub(crate) fn backend_order(asked: Option<Backends>) -> Vec<Backends> {
    backend_order_from(asked, Backends::from_env())
}

fn backend_order_from(asked: Option<Backends>, environment: Option<Backends>) -> Vec<Backends> {
    match asked
        .or(environment)
        .filter(|backends| !backends.is_empty())
    {
        Some(backends) => vec![backends],
        None => DEFAULT_BACKENDS.to_vec(),
    }
}

/// Which adapters will do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A GPU, the one the system lists first; a software adapter only where there is no GPU.
    Any,
    /// A software adapter and nothing else: WARP, lavapipe, llvmpipe.
    Software,
}

/// An open device, with the surface it was chosen for.
pub(crate) struct Opened {
    pub(crate) surface: Option<wgpu::Surface<'static>>,
    pub(crate) adapter: wgpu::Adapter,
    pub(crate) device: wgpu::Device,
    pub(crate) queue: wgpu::Queue,
}

/// wgpu's checks as a window's device has them: on in a debug build, off in a release one, and
/// either way what `WGPU_DEBUG` and `WGPU_VALIDATION` say.
pub(crate) fn window_flags() -> wgpu::InstanceFlags {
    wgpu::InstanceFlags::from_build_config().with_env()
}

/// wgpu's checks as a picture's device has them: off unless the environment turns them on.
/// With them on, D3D12 compiles egui's shader unoptimised, and the arithmetic that comes out
/// rounds a few pixels in a thousand the other way: a debug build's picture would not be a
/// release build's.
pub(crate) fn picture_flags() -> wgpu::InstanceFlags {
    wgpu::InstanceFlags::empty().with_env()
}

fn instance_descriptor(
    backends: Backends,
    flags: wgpu::InstanceFlags,
    display: Option<Box<dyn wgpu::wgt::WgpuHasDisplayHandle>>,
) -> wgpu::InstanceDescriptor {
    let mut backend_options = wgpu::BackendOptions::from_env_or_default();
    // egui's one shader needs nothing FXC lacks, and FXC is part of Windows. wgpu's default
    // looks for `dxcompiler.dll` first, a 20 MiB library to load where the engine's programs
    // have it beside them, and one that cannot sign its output where `dxil.dll` is missing.
    if wgpu::Dx12Compiler::from_env().is_none() {
        backend_options.dx12.shader_compiler = wgpu::Dx12Compiler::Fxc;
    }
    wgpu::InstanceDescriptor {
        backends,
        flags,
        memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
        backend_options,
        display,
    }
}

/// Opens a device on the first backend of `order` that has an adapter of `kind` which can
/// draw to the surface `surface` makes for it (`None` for no surface: an offscreen device).
///
/// The error names every backend tried and why it would not do, and starts with
/// `no suitable GPU adapter`, the words the engine's tests look for to skip without a GPU.
pub(crate) fn open(
    order: &[Backends],
    kind: Kind,
    flags: wgpu::InstanceFlags,
    display: impl Fn() -> Option<Box<dyn wgpu::wgt::WgpuHasDisplayHandle>>,
    mut surface: impl FnMut(&wgpu::Instance) -> Result<Option<wgpu::Surface<'static>>, String>,
) -> Result<Opened, String> {
    let mut problems = Vec::new();
    // A GPU on any backend before a software adapter on the first.
    let passes: &[bool] = match kind {
        Kind::Any => &[false, true],
        Kind::Software => &[true],
    };
    for &software in passes {
        for &backends in order {
            let said = |problem: String| format!("{backends:?}: {problem}");
            let started = std::time::Instant::now();
            let instance = wgpu::Instance::new(instance_descriptor(backends, flags, display()));
            let instance_ms = started.elapsed().as_millis() as u64;
            let surface = match surface(&instance) {
                Ok(surface) => surface,
                Err(error) => {
                    problems.push(said(error));
                    continue;
                }
            };
            let adapter = pick_adapter(&instance, surface.as_ref(), software);
            let adapter_ms = started.elapsed().as_millis() as u64;
            let adapter = match adapter {
                Ok(adapter) => adapter,
                Err(error) if software => {
                    problems.push(said(format!("no software adapter ({error})")));
                    continue;
                }
                Err(error) => {
                    problems.push(said(error.to_string()));
                    continue;
                }
            };
            if !software && adapter.get_info().device_type == wgpu::DeviceType::Cpu {
                // Left for the second pass, so that a GPU on a later backend is taken first.
                continue;
            }
            let device = pollster::block_on(request_device(&adapter));
            // Where a start's time goes, for whoever is trimming one: each figure counts from
            // this backend's turn.
            tracing::debug!(
                backends = ?backends,
                adapter = %adapter.get_info().name,
                instance_ms,
                adapter_ms,
                device_ms = started.elapsed().as_millis() as u64,
                "the UI's device"
            );
            match device {
                Ok((device, queue)) => {
                    return Ok(Opened {
                        surface,
                        adapter,
                        device,
                        queue,
                    });
                }
                Err(error) => problems.push(said(error.to_string())),
            }
        }
    }
    problems.dedup();
    Err(format!("no suitable GPU adapter: {}", problems.join("; ")))
}

/// The adapter of `instance` to draw on: the first the system lists, unless `WGPU_POWER_PREF`
/// (`low`, `high`) asks for another.
///
/// The first is the adapter the desktop is drawn on, where a window is presented without a
/// copy between GPUs; on a laptop it is the integrated one, which is also the one that draws
/// least power. Asking for least power outright is the wrong question on a desktop with an
/// integrated GPU beside its card: on the development machine that picked the integrated one,
/// whose Vulkan driver then took ten seconds to make a swapchain on the card's display
/// (`docs/perf.md`, "The UI shell's start").
fn pick_adapter(
    instance: &wgpu::Instance,
    surface: Option<&wgpu::Surface<'static>>,
    software: bool,
) -> Result<wgpu::Adapter, wgpu::RequestAdapterError> {
    let request = |power_preference| {
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference,
            force_fallback_adapter: software,
            compatible_surface: surface,
            apply_limit_buckets: false,
        }))
    };
    if let Some(asked) = wgpu::PowerPreference::from_env() {
        return request(asked);
    }
    let first = request(wgpu::PowerPreference::None)?;
    if software || first.get_info().device_type != wgpu::DeviceType::Cpu {
        return Ok(first);
    }
    // A software adapter listed first: a GPU listed after it is sorted ahead of it by this.
    request(wgpu::PowerPreference::HighPerformance)
}

/// A device that can do what egui needs and no more, on any adapter down to WebGL2's level.
async fn request_device(
    adapter: &wgpu::Adapter,
) -> Result<(wgpu::Device, wgpu::Queue), wgpu::RequestDeviceError> {
    adapter
        .request_device(&wgpu::DeviceDescriptor {
            label: Some("ackee ui"),
            required_features: wgpu::Features::empty(),
            // The adapter's own texture sizes: a window can be wider than the downlevel 2,048.
            required_limits: wgpu::Limits::downlevel_webgl2_defaults()
                .using_resolution(adapter.limits()),
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            ..Default::default()
        })
        .await
}

/// The format a window's surface or an offscreen target is drawn in: eight bits without sRGB
/// encoding where there is one, since egui blends in gamma space and writes encoded colors.
pub(crate) fn pick_format(formats: &[wgpu::TextureFormat]) -> Option<wgpu::TextureFormat> {
    use wgpu::TextureFormat::{Bgra8Unorm, Rgba8Unorm};
    formats
        .iter()
        .copied()
        .find(|format| matches!(format, Bgra8Unorm | Rgba8Unorm))
        .or(formats.iter().copied().find(|format| !format.is_srgb()))
        .or(formats.first().copied())
}

/// egui's GPU state on the shell's device.
pub(crate) struct Painter {
    renderer: egui_wgpu::Renderer,
    pub(crate) device: wgpu::Device,
    pub(crate) queue: wgpu::Queue,
    clear: wgpu::Color,
}

impl Painter {
    pub(crate) fn new(
        device: wgpu::Device,
        queue: wgpu::Queue,
        format: wgpu::TextureFormat,
        options: egui_wgpu::RendererOptions,
    ) -> Self {
        Self {
            renderer: egui_wgpu::Renderer::new(&device, format, options),
            device,
            queue,
            clear: clear_color(format),
        }
    }

    /// Uploads the textures egui changed and draws its shapes into `target`, over the theme's
    /// window color.
    pub(crate) fn paint(
        &mut self,
        context: &egui::Context,
        shapes: Vec<egui::epaint::ClippedShape>,
        textures: egui::TexturesDelta,
        pixels_per_point: f32,
        target: &wgpu::TextureView,
        size_in_pixels: [u32; 2],
    ) {
        let jobs = context.tessellate(shapes, pixels_per_point);
        self.upload(&textures);
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels,
            pixels_per_point,
        };
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("ackee ui"),
            });
        let buffers =
            self.renderer
                .update_buffers(&self.device, &self.queue, &mut encoder, &jobs, &screen);
        {
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ackee ui"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(self.clear),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            self.renderer
                .render(&mut pass.forget_lifetime(), &jobs, &screen);
        }
        self.queue
            .submit(buffers.into_iter().chain([encoder.finish()]));
        self.free(textures);
    }

    /// Takes a frame's texture changes without drawing it: a frame behind a minimised window.
    pub(crate) fn keep_textures(&mut self, textures: egui::TexturesDelta) {
        self.upload(&textures);
        self.free(textures);
    }

    fn upload(&mut self, textures: &egui::TexturesDelta) {
        for (id, deltas) in &textures.set {
            for delta in deltas {
                self.renderer
                    .update_texture(&self.device, &self.queue, *id, delta);
            }
        }
    }

    /// Frees what the frame let go of, once it has been drawn with. The changes are then all
    /// applied, which egui insists on hearing before they are dropped.
    fn free(&mut self, mut textures: egui::TexturesDelta) {
        for id in &textures.free {
            self.renderer.free_texture(id);
        }
        textures.clear();
    }
}

/// The theme's window color as a clear color for `format`: the bytes themselves where the
/// target stores what it is given, and their linear values where it encodes sRGB on the way in.
fn clear_color(format: wgpu::TextureFormat) -> wgpu::Color {
    let [r, g, b, _] = crate::theme::WINDOW.to_array();
    let channel = |value: u8| {
        let encoded = f64::from(value) / 255.0;
        if !format.is_srgb() {
            encoded
        } else if encoded <= 0.04045 {
            encoded / 12.92
        } else {
            ((encoded + 0.055) / 1.055).powf(2.4)
        }
    };
    wgpu::Color {
        r: channel(r),
        g: channel(g),
        b: channel(b),
        a: 1.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_caller_then_the_environment_then_the_default() {
        let (vulkan, dx12) = (Backends::VULKAN, Backends::DX12);
        assert_eq!(backend_order_from(Some(dx12), Some(vulkan)), vec![dx12]);
        assert_eq!(backend_order_from(None, Some(vulkan)), vec![vulkan]);
        // Several named at once are one instance, as they are everywhere else in the engine.
        assert_eq!(
            backend_order_from(None, Some(vulkan | dx12)),
            vec![vulkan | dx12]
        );
        assert_eq!(backend_order_from(None, None), DEFAULT_BACKENDS.to_vec());
        // `WGPU_BACKEND=nonsense` names nothing; the default is better than no window.
        assert_eq!(
            backend_order_from(None, Some(Backends::empty())),
            DEFAULT_BACKENDS.to_vec()
        );
    }

    #[test]
    fn the_default_tries_one_backend_at_a_time() {
        assert!(!DEFAULT_BACKENDS.is_empty());
        for backends in DEFAULT_BACKENDS {
            assert_eq!(backends.bits().count_ones(), 1, "{backends:?}");
        }
    }

    #[test]
    fn eight_bits_without_srgb_where_there_is_one() {
        use wgpu::TextureFormat::*;
        assert_eq!(
            pick_format(&[Bgra8UnormSrgb, Rgba16Float, Bgra8Unorm]),
            Some(Bgra8Unorm)
        );
        assert_eq!(
            pick_format(&[Bgra8UnormSrgb, Rgba16Float]),
            Some(Rgba16Float)
        );
        assert_eq!(pick_format(&[Bgra8UnormSrgb]), Some(Bgra8UnormSrgb));
        assert_eq!(pick_format(&[]), None);
    }

    #[test]
    fn the_window_color_is_cleared_as_its_own_bytes() {
        let [r, ..] = crate::theme::WINDOW.to_array();
        let plain = clear_color(wgpu::TextureFormat::Rgba8Unorm);
        assert!((plain.r * 255.0 - f64::from(r)).abs() < 1e-9);
        // An sRGB target encodes on the way in, so it is given less.
        let encoded = clear_color(wgpu::TextureFormat::Rgba8UnormSrgb);
        assert!(encoded.r < plain.r);
    }
}
