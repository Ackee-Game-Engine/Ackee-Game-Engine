//! FSR 3, its frame generation and FSR 1 build their pipelines on D3D12 with FXC, the shader
//! compiler wgpu falls back to when no `dxcompiler.dll` sits beside the executable, and with DXC
//! when one can be found.
//!
//! Every pipeline is created on a D3D12 device told which compiler to use, under validation and
//! internal error scopes (a compile error is a validation error of the pipeline).
//!
//! Skips (passes with a message) when there is no D3D12 adapter: on other platforms, and on
//! Windows machines without one. The DXC tests also skip when no `dxcompiler.dll` is found:
//! `ACKEE_DXC_PATH` names one, or the Windows SDK's is used.

use ackee_upscale::frame_generation::Fsr3FrameGeneration;
use ackee_upscale::fsr1::Fsr1;
use ackee_upscale::fsr3::Fsr3;

/// A `dxcompiler.dll`: `ACKEE_DXC_PATH`, or the newest Windows SDK's.
fn dxc_path() -> Option<String> {
    if let Some(path) = std::env::var_os("ACKEE_DXC_PATH") {
        return Some(path.to_string_lossy().into_owned());
    }
    let bin = std::path::Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut versions: Vec<_> = std::fs::read_dir(bin)
        .ok()?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.join(r"x64\dxcompiler.dll").is_file())
        .collect();
    versions.sort();
    let path = versions.pop()?.join(r"x64\dxcompiler.dll");
    Some(path.to_string_lossy().into_owned())
}

fn d3d12_device(compiler: wgpu::Dx12Compiler) -> Option<(wgpu::Adapter, wgpu::Device)> {
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::DX12;
    descriptor.backend_options.dx12.shader_compiler = compiler;
    let instance = wgpu::Instance::new(descriptor);
    let adapter = match pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
    })) {
        Ok(adapter) => adapter,
        Err(error) => {
            println!("skipping: no D3D12 adapter ({error})");
            return None;
        }
    };
    // The engine's limits: eight storage buffers a stage where the adapter has them (the frame
    // generation's passes bind up to five).
    let mut limits = wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits());
    limits.max_storage_buffers_per_shader_stage = limits
        .max_storage_buffers_per_shader_stage
        .max(adapter.limits().max_storage_buffers_per_shader_stage.min(8));
    let (device, _queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("dx12 pipelines test"),
        required_limits: limits,
        ..Default::default()
    }))
    .expect("device");
    Some((adapter, device))
}

fn fxc_device() -> Option<(wgpu::Adapter, wgpu::Device)> {
    d3d12_device(wgpu::Dx12Compiler::Fxc)
}

fn dxc_device() -> Option<(wgpu::Adapter, wgpu::Device)> {
    let Some(dxc_path) = dxc_path() else {
        println!("skipping: no dxcompiler.dll (set ACKEE_DXC_PATH)");
        return None;
    };
    println!("dxc: {dxc_path}");
    d3d12_device(wgpu::Dx12Compiler::DynamicDxc { dxc_path })
}

/// Runs `create` under a validation and an internal error scope and fails with what they caught.
fn without_errors<T>(device: &wgpu::Device, what: &str, create: impl FnOnce() -> T) -> T {
    let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let value = create();
    let validation = pollster::block_on(validation.pop());
    let internal = pollster::block_on(internal.pop());
    if let Some(error) = validation.or(internal) {
        panic!("{what} on D3D12: {error}");
    }
    value
}

fn build_fsr3(device: &wgpu::Device) {
    without_errors(device, "Fsr3::new", || Fsr3::new(device));
}

fn build_frame_generation(device: &wgpu::Device) {
    without_errors(device, "Fsr3FrameGeneration::new", || {
        Fsr3FrameGeneration::new(device)
    });
}

fn build_fsr1(device: &wgpu::Device) {
    for format in [
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        wgpu::TextureFormat::Bgra8Unorm,
        wgpu::TextureFormat::Bgra8UnormSrgb,
        wgpu::TextureFormat::Rgba16Float,
    ] {
        without_errors(device, &format!("Fsr1::new({format:?})"), || {
            Fsr1::new(device, format)
        });
    }
}

#[test]
fn fsr3_builds_with_fxc() {
    if let Some((adapter, device)) = fxc_device() {
        println!("adapter: {:?}", adapter.get_info());
        build_fsr3(&device);
    }
}

#[test]
fn frame_generation_builds_with_fxc() {
    if let Some((_, device)) = fxc_device() {
        build_frame_generation(&device);
    }
}

#[test]
fn fsr1_builds_with_fxc() {
    if let Some((_, device)) = fxc_device() {
        build_fsr1(&device);
    }
}

#[test]
fn fsr3_builds_with_dxc() {
    if let Some((_, device)) = dxc_device() {
        build_fsr3(&device);
    }
}

#[test]
fn frame_generation_builds_with_dxc() {
    if let Some((_, device)) = dxc_device() {
        build_frame_generation(&device);
    }
}

#[test]
fn fsr1_builds_with_dxc() {
    if let Some((_, device)) = dxc_device() {
        build_fsr1(&device);
    }
}
