//! Drawing egui with wgpu, and showing the scene renderer's output inside egui.

use ackee_engine::render::{Renderer, wgpu};

/// egui's GPU state plus the texture id of the scene view.
pub struct UiPainter {
    renderer: egui_wgpu::Renderer,
    device: wgpu::Device,
    queue: wgpu::Queue,
    viewport_texture: Option<(egui::TextureId, u64)>,
}

impl std::fmt::Debug for UiPainter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UiPainter")
            .field("viewport_texture", &self.viewport_texture)
            .finish_non_exhaustive()
    }
}

impl UiPainter {
    pub fn new(scene: &Renderer, output_format: wgpu::TextureFormat) -> Self {
        Self {
            renderer: egui_wgpu::Renderer::new(
                scene.device(),
                output_format,
                egui_wgpu::RendererOptions::default(),
            ),
            device: scene.device().clone(),
            queue: scene.queue().clone(),
            viewport_texture: None,
        }
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    /// The egui texture showing the scene renderer's target, re-registered when the
    /// renderer recreates it (on resize).
    pub fn viewport_texture(&mut self, scene: &Renderer) -> Option<egui::TextureId> {
        let view = scene.target_view()?;
        let generation = scene.target_generation();
        match self.viewport_texture {
            Some((id, seen)) if seen == generation => Some(id),
            Some((id, _)) => {
                self.renderer.update_egui_texture_from_wgpu_texture(
                    &self.device,
                    view,
                    wgpu::FilterMode::Linear,
                    id,
                );
                self.viewport_texture = Some((id, generation));
                Some(id)
            }
            None => {
                let id = self.renderer.register_native_texture(
                    &self.device,
                    view,
                    wgpu::FilterMode::Linear,
                );
                self.viewport_texture = Some((id, generation));
                Some(id)
            }
        }
    }

    /// Uploads egui's textures and draws its shapes into `target`.
    pub fn paint(
        &mut self,
        context: &egui::Context,
        mut output: egui::FullOutput,
        target: &wgpu::TextureView,
        size_in_pixels: [u32; 2],
    ) {
        let mut textures = std::mem::take(&mut output.textures_delta);
        let jobs = context.tessellate(output.shapes, output.pixels_per_point);
        for (id, deltas) in &textures.set {
            for delta in deltas {
                self.renderer
                    .update_texture(&self.device, &self.queue, *id, delta);
            }
        }
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels,
            pixels_per_point: output.pixels_per_point,
        };
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("ackee editor ui"),
            });
        let buffers =
            self.renderer
                .update_buffers(&self.device, &self.queue, &mut encoder, &jobs, &screen);
        {
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ackee editor ui"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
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
        for id in &textures.free {
            self.renderer.free_texture(id);
        }
        textures.clear();
    }
}
