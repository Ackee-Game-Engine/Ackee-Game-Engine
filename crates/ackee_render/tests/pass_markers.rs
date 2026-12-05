//! GPU debug markers (Phase 100A22): every render graph pass is a debug group named as the
//! graph names it, so a GPU capture (Xcode's Metal debugger and Instruments, PIX, RenderDoc)
//! shows the frame pass by pass. A pass that splices in a command buffer of its own (DLSS,
//! Mega Geometry) closes its group with the old encoder and opens it on the new one, so no
//! command buffer ends with a group open, which the backends refuse.
//!
//! Skips (passes with a message) without an adapter; under `ACKEE_REQUIRE_GPU` one is required.

use ackee_render::graph::{RenderGraph, TextureDesc, TexturePool};
use ackee_render::{RenderError, Renderer, wgpu};

#[test]
fn passes_are_debug_groups_that_survive_a_splice() {
    let renderer = match pollster::block_on(Renderer::offscreen(
        &Renderer::create_instance(),
        None,
        16,
        16,
    )) {
        Ok(renderer) => renderer,
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            return;
        }
        Err(e) => panic!("failed to create a renderer: {e}"),
    };
    let (device, queue) = (renderer.device(), renderer.queue());
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("marker target"),
        size: wgpu::Extent3d {
            width: 16,
            height: 16,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());

    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut graph = RenderGraph::new();
    let out = graph.import("output", &view);
    let scratch = graph.create(TextureDesc {
        label: "marker scratch",
        width: 16,
        height: 16,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
    });
    let clear = |ctx: &mut ackee_render::graph::PassContext<'_>, view: &wgpu::TextureView| {
        drop(ctx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("marker clear"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        }));
    };
    graph.add_pass("marked first", &[], &[scratch], move |ctx| {
        let view = ctx.view(scratch);
        clear(ctx, view);
        // What an upscaler records into an encoder of its own, spliced in mid-pass.
        let own = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("spliced"),
        });
        ctx.splice(own.finish());
        clear(ctx, view);
    });
    graph.add_pass("marked second", &[scratch], &[out], move |ctx| {
        let view = ctx.view(out);
        clear(ctx, view);
    });
    let mut pool = TexturePool::new();
    let recorded = graph
        .record(device, queue, &mut pool, None, Vec::new())
        .expect("the graph records");
    let names: Vec<&str> = recorded.passes.iter().map(|pass| pass.name).collect();
    assert_eq!(names, ["marked first", "marked second"]);
    assert!(
        recorded.commands.len() >= 3,
        "the splice ended one command buffer and started another"
    );
    queue.submit(recorded.commands);
    let error = pollster::block_on(scope.pop());
    assert!(error.is_none(), "unbalanced debug groups: {error:?}");
}
