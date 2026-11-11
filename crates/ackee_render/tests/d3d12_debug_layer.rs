//! A machine whose D3D12 debug layer does not match its D3D12 runtime still opens D3D12 when
//! validation is asked for (`third_party/PATCHES.md`, wgpu-hal change 9).
//!
//! The debug layer (`d3d12SDKLayers.dll`, Windows' optional feature "Graphics Tools") has to
//! match the runtime. After a Windows update that moves one and not the other, no device opens
//! with the layer on, and a debug build, which asks for validation, would find no D3D12 adapter
//! at all: every D3D12 test would skip and a game would fall back to another backend or fail.
//! The vendored wgpu-hal checks, and carries on without the layer where it has to.
//!
//! What this holds on any machine: an instance that asks for validation finds a D3D12 adapter
//! wherever one that does not ask finds one. On a machine with a matching layer that is the
//! check that the fallback's probe took nothing away; on one without, it is the fallback.
//!
//! Skips (passes with a message) where there is no D3D12 adapter either way.

fn d3d12_adapter(flags: wgpu::InstanceFlags) -> Option<String> {
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::DX12;
    descriptor.flags = flags;
    let instance = wgpu::Instance::new(descriptor);
    pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
    }))
    .ok()
    .map(|adapter| adapter.get_info().name)
}

#[test]
fn asking_for_validation_never_costs_the_d3d12_adapter() {
    // Without the layer first, and its adapter dropped before the layer is turned on: the debug
    // layer may only be enabled while the process holds no D3D12 device.
    let Some(plain) = d3d12_adapter(wgpu::InstanceFlags::empty()) else {
        println!("skipping: no D3D12 adapter");
        return;
    };
    let validated = d3d12_adapter(wgpu::InstanceFlags::VALIDATION);
    assert_eq!(
        validated.as_deref(),
        Some(plain.as_str()),
        "D3D12 opens `{plain}` without validation; with validation asked for it must open it \
         too, with the debug layer or (where the layer does not match the runtime) without"
    );
    // And again, now that the process has been through it once.
    assert_eq!(
        d3d12_adapter(wgpu::InstanceFlags::VALIDATION).as_deref(),
        Some(plain.as_str()),
        "a second instance in the same process"
    );
    // And the engine can say which of the two it was.
    let validation = ackee_render::backend::d3d12_validation();
    println!("D3D12 validation on this machine's own runtime: {validation:?}");
    assert_ne!(
        validation,
        ackee_render::backend::D3d12Validation::NotAsked,
        "validation was asked for, so what came of the debug layer is known"
    );
}
