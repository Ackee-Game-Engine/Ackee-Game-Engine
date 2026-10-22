//! The reference view on a GPU (Phase 48b): [`crate::reference`]'s image, accumulated a sample
//! a pixel per call, for the editor's Path Traced view.

use glam::Vec3;

use super::{Bindings, GpuBaker, Uploaded, WORKGROUP};
use crate::reference::ViewCamera;
use crate::scene::BakeScene;

/// An image converging on the GPU. Made for one scene and one camera; anything that moves
/// means a new one.
pub struct ReferenceView {
    /// Kept with the view: its bind groups read them.
    _scene: Uploaded,
    _params: wgpu::Buffer,
    view: wgpu::Buffer,
    accum: wgpu::Buffer,
    scene_group: wgpu::BindGroup,
    view_group: wgpu::BindGroup,
    camera: ViewCamera,
    bounces: u32,
    seed: u32,
    frames: u32,
}

impl std::fmt::Debug for ReferenceView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReferenceView")
            .field("camera", &self.camera)
            .field("samples", &self.frames)
            .finish_non_exhaustive()
    }
}

impl GpuBaker {
    /// A reference view of `scene` from `camera`, paths of up to `bounces` bounces, nothing
    /// accumulated yet.
    pub fn reference_view(
        &mut self,
        scene: &BakeScene,
        camera: ViewCamera,
        bounces: u32,
        seed: u32,
    ) -> Result<ReferenceView, String> {
        let uploaded = self.upload(scene, &[0; 8])?;
        let buffer = |label: &str, size: u64, usage: wgpu::BufferUsages| {
            self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size.max(16),
                usage,
                mapped_at_creation: false,
            })
        };
        let params = buffer(
            "reference params",
            80,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        let mut header = uploaded.header;
        header[3] = bounces;
        let mut bytes: Vec<u8> = bytemuck::cast_slice(&header).to_vec();
        bytes.extend_from_slice(bytemuck::cast_slice(&uploaded.sky));
        self.queue.write_buffer(&params, 0, &bytes);
        let pixels = u64::from(camera.width) * u64::from(camera.height);
        let accum = buffer(
            "reference accumulation",
            pixels * 16,
            wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
        );
        let view = buffer(
            "reference camera",
            64,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        // The scene's bindings, through the bake's own table of them.
        let unused = buffer("unused", 16, wgpu::BufferUsages::STORAGE);
        let bindings = Bindings {
            params: &params,
            scene: &uploaded,
            lengths: &unused,
            starts: &unused,
            records: &unused,
            sums: &unused,
        };
        let scene_group = bindings.group(&self.device, &self.pipelines.view, &[0, 1, 2, 3, 4]);
        let view_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("reference view"),
            layout: &self.pipelines.view.get_bind_group_layout(1),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: view.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: accum.as_entire_binding(),
                },
            ],
        });
        Ok(ReferenceView {
            _scene: uploaded,
            _params: params,
            view,
            accum,
            scene_group,
            view_group,
            camera,
            bounces,
            seed,
            frames: 0,
        })
    }

    /// Adds `samples` paths to every pixel, waiting for the GPU.
    pub fn accumulate(&self, view: &mut ReferenceView, samples: u32) -> Result<(), String> {
        let (forward, right, up) = view.camera.basis();
        let pixels = u64::from(view.camera.width) * u64::from(view.camera.height);
        let workgroups = pixels.div_ceil(u64::from(WORKGROUP));
        let width = workgroups.min(u64::from(
            self.device.limits().max_compute_workgroups_per_dimension,
        ));
        let height = workgroups.div_ceil(width.max(1));
        for _ in 0..samples {
            let words: [u32; 16] = [
                view.camera.position.x.to_bits(),
                view.camera.position.y.to_bits(),
                view.camera.position.z.to_bits(),
                view.camera.width,
                right.x.to_bits(),
                right.y.to_bits(),
                right.z.to_bits(),
                view.camera.height,
                up.x.to_bits(),
                up.y.to_bits(),
                up.z.to_bits(),
                view.frames,
                forward.x.to_bits(),
                forward.y.to_bits(),
                forward.z.to_bits(),
                view.seed,
            ];
            self.queue
                .write_buffer(&view.view, 0, bytemuck::cast_slice(&words));
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("reference view"),
                });
            {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
                pass.set_pipeline(&self.pipelines.view);
                pass.set_bind_group(0, &view.scene_group, &[]);
                pass.set_bind_group(1, &view.view_group, &[]);
                pass.dispatch_workgroups(width as u32, height as u32, 1);
            }
            self.queue.submit([encoder.finish()]);
            self.wait()?;
            view.frames += 1;
        }
        Ok(())
    }

    /// The mean radiance of each pixel so far, row by row from the top left.
    pub fn read_view(&self, view: &ReferenceView) -> Result<Vec<Vec3>, String> {
        let size = view.accum.size();
        let staging = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("reference readback"),
            size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("reference readback"),
            });
        encoder.copy_buffer_to_buffer(&view.accum, 0, &staging, 0, size);
        self.queue.submit([encoder.finish()]);
        let (sender, receiver) = std::sync::mpsc::channel();
        staging
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
        self.wait()?;
        receiver
            .recv()
            .map_err(|_| "the reference view's pixels never arrived".to_owned())?
            .map_err(|e| e.to_string())?;
        let mapped = staging
            .slice(..)
            .get_mapped_range()
            .map_err(|e| e.to_string())?;
        let floats: &[f32] = bytemuck::cast_slice(&mapped);
        let pixels = (view.camera.width * view.camera.height) as usize;
        let image = floats
            .as_chunks::<4>()
            .0
            .iter()
            .take(pixels)
            .map(|p| Vec3::new(p[0], p[1], p[2]) / p[3].max(1.0))
            .collect();
        drop(mapped);
        staging.unmap();
        Ok(image)
    }
}

impl ReferenceView {
    /// Samples a pixel so far.
    pub fn samples(&self) -> u32 {
        self.frames
    }

    pub fn camera(&self) -> &ViewCamera {
        &self.camera
    }

    pub fn bounces(&self) -> u32 {
        self.bounces
    }
}
