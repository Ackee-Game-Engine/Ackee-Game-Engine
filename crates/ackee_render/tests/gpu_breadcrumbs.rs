//! GPU crash breadcrumbs (Phase 85e): a D3D12 device removed on purpose
//! (`ID3D12Device5::RemoveDevice`, D3D12's own simulation of a driver reset) with DRED on leaves
//! a crash report with the GPU's breadcrumbs in it.
//!
//! DRED's settings are process-wide and must come before the device, so this file holds one
//! test, in a process of its own. Skips (passes with a message) off Windows and without a
//! D3D12 adapter; under `ACKEE_REQUIRE_GPU` the adapter is required.

use ackee_render::{RenderError, Renderer, gpu_breadcrumbs, wgpu};

#[test]
fn a_removed_d3d12_device_leaves_a_report_with_breadcrumbs() {
    if !cfg!(windows) {
        eprintln!("skipping: D3D12 is Windows only");
        return;
    }
    assert!(
        gpu_breadcrumbs::enable_dred(),
        "DRED's settings are there on Windows 10 and later"
    );
    let dir = std::env::temp_dir().join("ackee_gpu_breadcrumbs");
    let _ = std::fs::remove_dir_all(&dir);
    ackee_report::install(ackee_report::Settings {
        dir: dir.clone(),
        log: None,
        log_file: None,
    });

    let instance = Renderer::create_instance_on(wgpu::Backends::DX12);
    let renderer = match pollster::block_on(Renderer::offscreen(&instance, None, 64, 64)) {
        Ok(renderer) => renderer,
        Err(RenderError::NoAdapter(error)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping: no D3D12 adapter ({error})");
            return;
        }
        Err(error) => panic!("the D3D12 renderer: {error}"),
    };
    let device = renderer.device();
    let queue = renderer.queue();

    // Some marked work, as the render graph's passes are marked.
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("breadcrumb target"),
        size: wgpu::Extent3d {
            width: 64,
            height: 64,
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
    let submit = |label: &str| {
        let mut encoder =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some(label) });
        encoder.push_debug_group(label);
        drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(label),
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
        }));
        encoder.pop_debug_group();
        queue.submit([encoder.finish()]);
    };
    // Work in flight when the device goes: several submissions, not waited for.
    for _ in 0..16 {
        submit("GPU shadow cascades");
    }
    submit("GPU forward");
    assert!(gpu_breadcrumbs::simulate_device_removed(device));

    let crumbs = gpu_breadcrumbs::read(device).expect("DRED answers once the device is removed");
    eprintln!("{crumbs:#?}");
    assert_eq!(crumbs.source, "D3D12 DRED");
    assert!(crumbs.aftermath.contains("GFSDK_Aftermath_Lib.x64.dll"));
    for list in &crumbs.command_lists {
        assert!(list.completed <= list.operations, "{list:?}");
    }

    // wgpu 30's D3D12 backend does not call its device-lost callback for a removal until a
    // fence wait gives up, minutes later; the renderer is told as that callback tells it.
    renderer.report_device_lost_for_test("DXGI_ERROR_DEVICE_REMOVED (RemoveDevice)");
    let report = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path().join(ackee_report::REPORT_FILE))
        .find(|path| path.is_file())
        .map(|path| std::fs::read_to_string(path).unwrap())
        .unwrap_or_else(|| panic!("no report under {}", dir.display()));
    let report: ackee_report::Report = serde_json::from_str(&report).unwrap();
    assert_eq!(report.kind, ackee_report::ReportKind::DeviceLost);
    let breadcrumbs = report
        .gpu_breadcrumbs
        .expect("the report carries the GPU's breadcrumbs");
    assert_eq!(breadcrumbs.source, "D3D12 DRED");
    let _ = std::fs::remove_dir_all(&dir);
    // Dropping a renderer on a removed device waits for a GPU that will never answer; the
    // process ends instead.
    std::mem::forget(renderer);
    std::mem::forget(instance);
}
