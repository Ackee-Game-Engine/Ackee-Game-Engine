//! Drawing egui with wgpu, and showing the scene renderer's output inside egui.

use ackee_engine::render::{Renderer, wgpu};

/// egui's GPU state plus the texture id of the scene view.
pub struct UiPainter {
    renderer: egui_wgpu::Renderer,
    device: wgpu::Device,
    queue: wgpu::Queue,
    viewport_texture: Option<(egui::TextureId, u64)>,
    /// The client viewports' textures in networked play, by client.
    client_textures: Vec<Option<(egui::TextureId, u64)>>,
    /// The material editor's preview.
    material_texture: Option<(egui::TextureId, u64)>,
    /// The Preview tab's picture of the selected asset.
    asset_texture: Option<(egui::TextureId, u64)>,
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
            client_textures: Vec::new(),
            material_texture: None,
            asset_texture: None,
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
        let mut slot = self.viewport_texture;
        let id = self.sync_texture(&mut slot, scene);
        self.viewport_texture = slot;
        id
    }

    /// The egui texture showing the material editor's preview.
    pub fn material_texture(&mut self, preview: &Renderer) -> Option<egui::TextureId> {
        let mut slot = self.material_texture;
        let id = self.sync_texture(&mut slot, preview);
        self.material_texture = slot;
        id
    }

    /// The egui texture showing the Preview tab's picture.
    pub fn asset_texture(&mut self, preview: &Renderer) -> Option<egui::TextureId> {
        let mut slot = self.asset_texture;
        let id = self.sync_texture(&mut slot, preview);
        self.asset_texture = slot;
        id
    }

    /// The egui texture showing a client world's renderer target (networked play).
    pub fn client_texture(&mut self, index: usize, scene: &Renderer) -> Option<egui::TextureId> {
        if self.client_textures.len() <= index {
            self.client_textures.resize(index + 1, None);
        }
        let mut slot = self.client_textures[index];
        let id = self.sync_texture(&mut slot, scene);
        self.client_textures[index] = slot;
        id
    }

    /// Frees the client textures from `count` on (their worlds are gone).
    pub fn release_client_textures(&mut self, count: usize) {
        for (id, _) in self
            .client_textures
            .drain(count.min(self.client_textures.len())..)
            .flatten()
        {
            self.renderer.free_texture(&id);
        }
    }

    fn sync_texture(
        &mut self,
        slot: &mut Option<(egui::TextureId, u64)>,
        scene: &Renderer,
    ) -> Option<egui::TextureId> {
        let view = scene.target_view()?;
        let generation = scene.target_generation();
        match *slot {
            Some((id, seen)) if seen == generation => Some(id),
            Some((id, _)) => {
                self.renderer.update_egui_texture_from_wgpu_texture(
                    &self.device,
                    view,
                    wgpu::FilterMode::Linear,
                    id,
                );
                *slot = Some((id, generation));
                Some(id)
            }
            None => {
                let id = self.renderer.register_native_texture(
                    &self.device,
                    view,
                    wgpu::FilterMode::Linear,
                );
                *slot = Some((id, generation));
                Some(id)
            }
        }
    }

    /// Takes a frame's texture changes without drawing it: a frame the window had no image
    /// for (on macOS, often while it is shown or resized). egui insists the changes are
    /// applied before they are dropped, and the next frame draws with them.
    pub fn keep_textures(&mut self, mut output: egui::FullOutput) {
        let mut textures = std::mem::take(&mut output.textures_delta);
        for (id, deltas) in &textures.set {
            for delta in deltas {
                self.renderer
                    .update_texture(&self.device, &self.queue, *id, delta);
            }
        }
        for id in &textures.free {
            self.renderer.free_texture(id);
        }
        textures.clear();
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
