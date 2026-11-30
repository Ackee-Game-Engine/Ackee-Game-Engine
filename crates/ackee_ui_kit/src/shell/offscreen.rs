//! An app drawn with no window, into a picture: for screenshot tests and for the pictures in
//! the book.

use super::gpu::{self, Painter};
use super::{ShellApp, ShellFrame};
use crate::Image;

/// egui writes gamma-encoded colors into a target without sRGB encoding, so the bytes read
/// back are ready for a PNG.
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// Which adapter [`render_offscreen_on`] draws with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OffscreenAdapter {
    /// A GPU where there is one, and a software adapter where there is not.
    #[default]
    Any,
    /// A software adapter only (WARP on Windows; lavapipe or llvmpipe on Linux): the same
    /// picture on every machine that has the same one, whatever its GPU. An error where the
    /// machine has none.
    Software,
}

/// Draws `frames` frames of an app with no window and returns the last, as an image of `size`
/// physical pixels at `pixels_per_point` (so the app lays out in `size / pixels_per_point`
/// points, as it would in a window of that size on a display of that scale).
///
/// The kit's theme and fonts are applied before `make` runs, as [`super::run`] applies them.
/// Frames are a sixtieth of a second apart on the app's clock, and nothing is read from the
/// machine's: two runs on one adapter give the same bytes. [`ShellFrame::close`] ends the run
/// early; what else the app asks of its window has no window to reach.
///
/// The device is opened as a window's is (`WGPU_BACKEND`, else
/// [`super::DEFAULT_BACKENDS`] in order), on a GPU where there is one and a software adapter
/// otherwise; [`render_offscreen_on`] chooses. Where the machine has neither, the error
/// starts `no suitable GPU adapter`.
pub fn render_offscreen<A: ShellApp>(
    size: [u32; 2],
    pixels_per_point: f32,
    frames: u32,
    make: impl FnOnce(&egui::Context) -> A,
) -> Result<Image, String> {
    render_offscreen_on(OffscreenAdapter::Any, size, pixels_per_point, frames, make)
}

/// [`render_offscreen`] on an adapter of the caller's choosing.
pub fn render_offscreen_on<A: ShellApp>(
    adapter: OffscreenAdapter,
    size: [u32; 2],
    pixels_per_point: f32,
    frames: u32,
    make: impl FnOnce(&egui::Context) -> A,
) -> Result<Image, String> {
    if size[0] == 0 || size[1] == 0 {
        return Err("a picture needs a width and a height".into());
    }
    if !(pixels_per_point.is_finite() && pixels_per_point > 0.0) {
        return Err(format!("{pixels_per_point} is not a scale to draw at"));
    }
    let kind = match adapter {
        OffscreenAdapter::Any => gpu::Kind::Any,
        OffscreenAdapter::Software => gpu::Kind::Software,
    };
    let opened = gpu::open(
        &gpu::backend_order(None),
        kind,
        gpu::picture_flags(),
        || None,
        |_| Ok(None),
    )?;
    let side = opened.device.limits().max_texture_dimension_2d;
    if size[0] > side || size[1] > side {
        return Err(format!(
            "a picture of {} by {} is larger than this adapter's {side}",
            size[0], size[1]
        ));
    }
    // Dithering off and filtering done in the shader: what depends on the adapter least.
    let mut painter = Painter::new(
        opened.device,
        opened.queue,
        FORMAT,
        egui_wgpu::RendererOptions::PREDICTABLE,
    );
    let target = painter.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("ackee ui offscreen"),
        size: wgpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());

    let context = egui::Context::default();
    super::style(&context);
    let mut app = make(&context);
    const STEP: f32 = 1.0 / 60.0;
    let screen = egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(size[0] as f32, size[1] as f32) / pixels_per_point,
    );
    for index in 0..frames.max(1) {
        let mut input = egui::RawInput {
            screen_rect: Some(screen),
            time: Some(f64::from(index) / 60.0),
            predicted_dt: STEP,
            focused: true,
            max_texture_side: Some(side as usize),
            ..Default::default()
        };
        input
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .native_pixels_per_point = Some(pixels_per_point);
        let mut frame = ShellFrame::new(&context, u64::from(index));
        let output = context.run_ui(input, |ui| app.ui(ui, &mut frame));
        painter.paint(
            &context,
            output.shapes,
            output.textures_delta,
            output.pixels_per_point,
            &view,
            size,
        );
        if frame.close {
            break;
        }
    }
    app.on_exit();
    read_back(&painter.device, &painter.queue, &target, size)
}

/// Copies `texture` to the CPU, blocking until the GPU has finished with it.
fn read_back(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    size: [u32; 2],
) -> Result<Image, String> {
    let [width, height] = size;
    let unpadded = width * 4;
    let padded =
        unpadded.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ackee ui readback"),
        size: u64::from(padded) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("ackee ui readback"),
    });
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: None,
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([encoder.finish()]);
    let (sender, receiver) = std::sync::mpsc::channel();
    buffer.map_async(wgpu::MapMode::Read, .., move |result| {
        let _ = sender.send(result);
    });
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .map_err(|e| format!("the picture could not be read back: {e}"))?;
    receiver
        .recv()
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("the picture could not be read back: {e}"))?;
    let data = buffer
        .get_mapped_range(..)
        .map_err(|e| format!("the picture could not be read back: {e}"))?;
    let mut rgba = Vec::with_capacity((unpadded * height) as usize);
    for row in data.chunks_exact(padded as usize) {
        rgba.extend_from_slice(&row[..unpadded as usize]);
    }
    drop(data);
    buffer.unmap();
    Ok(Image { size, rgba })
}
