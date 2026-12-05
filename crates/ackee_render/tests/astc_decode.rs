//! ASTC on a GPU (Phase 100A11): blocks the cook's encoder writes decode on real hardware to
//! the texels `ackee_asset::astc::decode_block` says, in linear and sRGB formats, 4×4 and 8×8.
//! That holds the encoder to the format as GPUs read it, not only to its own decoder.
//!
//! Skips (passes with a message) on an adapter without ASTC, which is most desktop GPUs; Apple
//! silicon has it. Under `ACKEE_REQUIRE_ASTC` such an adapter is required.

use ackee_asset::astc::{self, AstcBlock};
use ackee_render::wgpu;

const SIZE: u32 = 64;

/// A picture with flat areas, edges, gradients and alpha, so most kinds of block are tried.
fn picture() -> Vec<u8> {
    let mut rgba = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let ring = ((x as i32 - 32).pow(2) + (y as i32 - 32).pow(2)) < 400;
            // The right half is a normal map's independent X and Y, which wants two planes.
            let wobble = ((x * 37 + y * 11) % 64) as u8;
            let r = if ring {
                230
            } else if x >= 48 {
                96 + wobble
            } else {
                (x * 4) as u8
            };
            let g = if x >= 48 {
                160 - ((y * 29 + x * 5) % 64) as u8
            } else {
                ((x * 7 + y * 3) % 256) as u8
            };
            let b = if (x / 8 + y / 8) % 2 == 0 { 40 } else { 200 };
            let a = if y < 32 { 255 } else { (255 - x * 3) as u8 };
            rgba.extend_from_slice(&[r, g, b, a]);
        }
    }
    rgba
}

fn device() -> Option<(wgpu::Device, wgpu::Queue)> {
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).ok()?;
    if !adapter
        .features()
        .contains(wgpu::Features::TEXTURE_COMPRESSION_ASTC)
    {
        return None;
    }
    pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: wgpu::Features::TEXTURE_COMPRESSION_ASTC,
        ..Default::default()
    }))
    .ok()
}

/// Draws every texel of `data` through `textureLoad` into an RGBA8 target of the same colour
/// space and reads it back.
fn decode_on_gpu(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    data: &[u8],
    block: AstcBlock,
    srgb: bool,
) -> Vec<u8> {
    let channel = if srgb {
        wgpu::AstcChannel::UnormSrgb
    } else {
        wgpu::AstcChannel::Unorm
    };
    let astc_block = match (block.width, block.height) {
        (4, 4) => wgpu::AstcBlock::B4x4,
        _ => wgpu::AstcBlock::B8x8,
    };
    let size = wgpu::Extent3d {
        width: SIZE,
        height: SIZE,
        depth_or_array_layers: 1,
    };
    let source = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("astc source"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Astc {
            block: astc_block,
            channel,
        },
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let (across, _) = block.blocks(SIZE, SIZE);
    queue.write_texture(
        source.as_image_copy(),
        data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(across * astc::BLOCK_BYTES as u32),
            rows_per_image: None,
        },
        size,
    );
    let target_format = if srgb {
        wgpu::TextureFormat::Rgba8UnormSrgb
    } else {
        wgpu::TextureFormat::Rgba8Unorm
    };
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("astc decoded"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: target_format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("astc load"),
        source: wgpu::ShaderSource::Wgsl(
            "@group(0) @binding(0) var source: texture_2d<f32>;
             @vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
                 let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
                 return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
             }
             @fragment fn fs(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
                 return textureLoad(source, vec2<i32>(at.xy), 0);
             }"
            .into(),
        ),
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("astc load"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &[Some(target_format.into())],
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    });
    let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(&source.create_view(&Default::default())),
        }],
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(SIZE * SIZE * 4),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let view = target.create_view(&Default::default());
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &bind, &[]);
        pass.draw(0..3, 0..1);
    }
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(SIZE * 4),
                rows_per_image: None,
            },
        },
        size,
    );
    queue.submit([encoder.finish()]);
    readback.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    readback.slice(..).get_mapped_range().unwrap().to_vec()
}

#[test]
fn the_gpu_decodes_the_encoders_blocks_as_its_decoder_does() {
    let Some((device, queue)) = device() else {
        assert!(
            std::env::var_os("ACKEE_REQUIRE_ASTC").is_none(),
            "ACKEE_REQUIRE_ASTC is set and no adapter has ASTC"
        );
        eprintln!("skipping: no adapter with ASTC");
        return;
    };
    let rgba = picture();
    for block in [AstcBlock::B4X4, AstcBlock::B8X8] {
        for srgb in [false, true] {
            let data = astc::encode_level(&rgba, SIZE, SIZE, block, srgb);
            let cpu = astc::decode_level(&data, SIZE, SIZE, block, srgb);
            let gpu = decode_on_gpu(&device, &queue, &data, block, srgb);
            let mut worst = 0;
            let mut magenta = 0;
            for (texel, (c, g)) in cpu.chunks(4).zip(gpu.chunks(4)).enumerate() {
                if c == [255, 0, 255, 255] {
                    magenta += 1;
                }
                for channel in 0..4 {
                    let difference = c[channel].abs_diff(g[channel]);
                    assert!(
                        difference <= 1,
                        "{block:?} srgb {srgb}: texel {texel} channel {channel}: CPU {c:?}, GPU {g:?}"
                    );
                    worst = worst.max(difference);
                }
            }
            assert_eq!(magenta, 0, "the encoder wrote blocks its decoder refuses");
            let dual = data
                .as_chunks::<{ astc::BLOCK_BYTES }>()
                .0
                .iter()
                .filter(|b| astc::is_dual_plane(b))
                .count();
            assert!(dual > 0, "{block:?}: no block tried two planes");
            eprintln!(
                "{block:?} srgb {srgb}: the GPU and the decoder agree within {worst} \
                 ({dual} blocks on two planes)"
            );
        }
    }
}
