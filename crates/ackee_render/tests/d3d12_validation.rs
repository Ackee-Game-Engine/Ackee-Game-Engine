//! D3D12 validates where the debug layer of the runtime in use is there (`backend`'s module
//! documentation; `third_party/PATCHES.md`, wgpu-hal change 9).
//!
//! The Agility SDK's runtime takes its debug layer from its own directory and from nowhere
//! else: with `D3D12Core.dll` alone in `D3D12\`, a debug build opens D3D12 and nothing checks
//! how the engine uses it, whatever Windows' "Graphics Tools" holds. With the same SDK's
//! `d3d12SDKLayers.dll` beside it (`scripts/fetch-agility.ps1 -DebugLayer`), the layer must
//! come on, and this holds that it does: an instance equipped as the renderer equips its own
//! and asking for validation ends with [`D3d12Validation::On`] and a device that opens.
//!
//! Skips (passes with a message) off Windows, without an Agility SDK that has its debug layer
//! beside the test binary or in `ACKEE_AGILITY_DIR`, and without a D3D12 adapter (which fails
//! instead under `ACKEE_REQUIRE_GPU`).

use ackee_render::backend::{self, D3d12Validation};

/// A D3D12 adapter from an instance equipped as the renderer equips its own and asking for
/// validation, or `None` (after a message) where the machine has none.
fn validated_adapter() -> Option<wgpu::Adapter> {
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::DX12;
    descriptor.flags = wgpu::InstanceFlags::VALIDATION;
    backend::equip_d3d12(&mut descriptor);
    let instance = wgpu::Instance::new(descriptor);
    match pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
    })) {
        Ok(adapter) => Some(adapter),
        Err(error) => {
            assert!(
                std::env::var_os("ACKEE_REQUIRE_GPU").is_none(),
                "ACKEE_REQUIRE_GPU is set and D3D12 has no adapter: {error}"
            );
            println!("skipping: no D3D12 adapter ({error})");
            None
        }
    }
}

/// The other half: the runtime alone, as `scripts/fetch-agility.ps1` leaves it without
/// `-DebugLayer`. D3D12 must still open, and where it is not validating the engine says what
/// to run.
#[test]
fn an_agility_sdk_without_its_debug_layer_still_opens_d3d12() {
    if !cfg!(windows) {
        println!("skipping: D3D12 is Windows only");
        return;
    }
    let equipment = backend::d3d12_equipment();
    let Some(agility) = equipment
        .agility
        .as_ref()
        .filter(|found| !found.debug_layer)
    else {
        println!("skipping: no Agility SDK without its debug layer in ACKEE_AGILITY_DIR");
        return;
    };
    let Some(adapter) = validated_adapter() else {
        return;
    };
    let validation = backend::d3d12_validation();
    println!(
        "the Agility SDK {} without its debug layer on {}: {validation:?}",
        agility.version,
        adapter.get_info().name
    );
    assert_ne!(validation, D3d12Validation::NotAsked);
    if validation != D3d12Validation::On {
        let remedy = validation.remedy(equipment).expect("validation is off");
        assert!(remedy.contains("fetch-agility.ps1 -DebugLayer"), "{remedy}");
    }
    pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
        .expect("a D3D12 device opens");
}

#[test]
fn the_agility_sdks_own_debug_layer_validates() {
    if !cfg!(windows) {
        println!("skipping: D3D12 is Windows only");
        return;
    }
    let equipment = backend::d3d12_equipment();
    let Some(agility) = equipment.agility.as_ref().filter(|found| found.debug_layer) else {
        println!(
            "skipping: no Agility SDK with its debug layer beside the test binary or in \
             ACKEE_AGILITY_DIR (scripts/fetch-agility.ps1 -DebugLayer)"
        );
        return;
    };
    assert_eq!(
        backend::d3d12_validation(),
        D3d12Validation::NotAsked,
        "nothing has asked yet"
    );

    let Some(adapter) = validated_adapter() else {
        return;
    };

    let validation = backend::d3d12_validation();
    assert_eq!(
        validation,
        D3d12Validation::On,
        "the Agility SDK {} in {} has its debug layer beside its runtime, so D3D12 must \
         validate on {}; it reports {validation:?} ({})",
        agility.version,
        agility.dir.display(),
        adapter.get_info().name,
        validation.remedy(equipment).unwrap_or(
            "if the system's runtime is the newer one the Agility SDK is not loaded, and the \
             layer that counts is then Windows' own"
        ),
    );
    assert_eq!(validation.remedy(equipment), None);

    // The layer is on for the devices this instance makes, and one opens under it.
    pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
        .expect("a D3D12 device opens with the debug layer on");
}
