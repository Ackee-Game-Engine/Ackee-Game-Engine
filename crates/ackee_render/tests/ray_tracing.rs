//! Hardware ray tracing: the capability, the acceleration structures and the traced
//! reflections.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1`
//! is set. Tests that need ray queries skip on a GPU without them — in wgpu 30 that is
//! everything but the Vulkan backend — and say so, since the fallback paths they compare
//! against are tested elsewhere.

use ackee_render::{RenderCaps, RenderError, Renderer};
use wgpu::util::DeviceExt;

fn headless_renderer(width: u32, height: u32) -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(width, height)) {
        Ok(renderer) => Some(renderer),
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

/// A renderer whose device traces, or `None` with a message when this GPU can't.
fn traced_renderer(width: u32, height: u32) -> Option<Renderer> {
    let renderer = headless_renderer(width, height)?;
    if !renderer.caps().ray_query {
        eprintln!(
            "skipping ray-tracing test: {} on {} has no ray queries",
            renderer.info().adapter_name,
            renderer.info().backend
        );
        return None;
    }
    Some(renderer)
}

/// The capability is an axis on top of Full, never a tier of its own, and the shader define
/// follows it.
#[test]
fn the_capability_is_reported_and_can_be_turned_off() {
    let Some(mut renderer) = headless_renderer(64, 64) else {
        return;
    };
    let caps = *renderer.caps();
    assert_eq!(
        caps.ray_query,
        renderer.info().ray_query,
        "the info and the caps agree"
    );
    if !caps.ray_query {
        // Nothing to turn off, and asking for it says why rather than pretending.
        assert!(renderer.set_ray_tracing(true).is_err());
        return;
    }
    assert_eq!(caps.tier, ackee_render::Tier::Full, "ray queries need Full");
    assert!(
        caps.bindless_materials,
        "a traced hit reads its material through the bindless table"
    );

    renderer.set_ray_tracing(false).unwrap();
    assert!(!renderer.ray_tracing() && !renderer.caps().ray_query);
    assert!(!renderer.info().ray_query);
    renderer.set_ray_tracing(true).unwrap();
    assert!(renderer.ray_tracing());

    // Forcing the Downlevel tier takes ray queries with it; coming back restores them.
    renderer.set_tier(ackee_render::Tier::Downlevel).unwrap();
    assert!(!renderer.caps().ray_query && !renderer.info().ray_query);
    renderer.set_tier(ackee_render::Tier::Full).unwrap();
    assert!(renderer.caps().ray_query && renderer.info().ray_query);
}

/// The smoke test the phase rests on: one triangle in a BLAS, one instance in a TLAS, and a
/// compute shader that traces a ray at it and writes back the distance it travelled. If this
/// passes, the device, the limits, the `enable` directive and the binding type all line up.
#[test]
fn a_compute_shader_traces_one_ray_at_one_triangle() {
    let Some(renderer) = traced_renderer(64, 64) else {
        return;
    };
    let device = renderer.device();
    let queue = renderer.queue();

    // A triangle in the z = 2 plane, big enough that a ray down -Z from the origin lands well
    // inside it.
    let vertices: [[f32; 3]; 3] = [[-1.0, -1.0, -2.0], [1.0, -1.0, -2.0], [0.0, 1.5, -2.0]];
    let indices: [u32; 3] = [0, 1, 2];
    let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("ray smoke vertices"),
        contents: bytemuck::cast_slice(&vertices),
        usage: wgpu::BufferUsages::BLAS_INPUT,
    });
    let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("ray smoke indices"),
        contents: bytemuck::cast_slice(&indices),
        usage: wgpu::BufferUsages::BLAS_INPUT,
    });
    let size = wgpu::BlasTriangleGeometrySizeDescriptor {
        vertex_format: wgpu::VertexFormat::Float32x3,
        vertex_count: vertices.len() as u32,
        index_format: Some(wgpu::IndexFormat::Uint32),
        index_count: Some(indices.len() as u32),
        flags: wgpu::AccelerationStructureGeometryFlags::OPAQUE,
    };
    let blas = device.create_blas(
        &wgpu::CreateBlasDescriptor {
            label: Some("ray smoke blas"),
            flags: wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE,
            update_mode: wgpu::AccelerationStructureUpdateMode::Build,
        },
        wgpu::BlasGeometrySizeDescriptors::Triangles {
            descriptors: vec![size.clone()],
        },
    );
    let mut tlas = device.create_tlas(&wgpu::CreateTlasDescriptor {
        label: Some("ray smoke tlas"),
        max_instances: 1,
        flags: wgpu::AccelerationStructureFlags::PREFER_FAST_BUILD,
        update_mode: wgpu::AccelerationStructureUpdateMode::Build,
    });
    #[rustfmt::skip]
    let identity: [f32; 12] = [
        1.0, 0.0, 0.0, 0.0,
        0.0, 1.0, 0.0, 0.0,
        0.0, 0.0, 1.0, 0.0,
    ];
    tlas[0] = Some(wgpu::TlasInstance::new(&blas, identity, 7, 0xff));

    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ray smoke output"),
        size: 16,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ray smoke readback"),
        size: 16,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });

    // The `enable` is written where the source asks for it; the engine's preprocessor hoists
    // it, but this shader is handed to wgpu as it stands, so it sits at the top here.
    let source = r"
enable wgpu_ray_query;

@group(0) @binding(0) var scene: acceleration_structure;
@group(0) @binding(1) var<storage, read_write> out: vec4<f32>;

@compute @workgroup_size(1)
fn cs_main() {
    var rq: ray_query;
    rayQueryInitialize(&rq, scene, RayDesc(0u, 0xffu, 0.01, 100.0, vec3<f32>(0.0), vec3<f32>(0.0, 0.0, -1.0)));
    rayQueryProceed(&rq);
    let hit = rayQueryGetCommittedIntersection(&rq);
    out = vec4<f32>(f32(hit.kind), hit.t, f32(hit.instance_custom_data), f32(hit.primitive_index));
}
";
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("ray smoke"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("ray smoke layout"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::AccelerationStructure {
                    vertex_return: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: false },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
        ],
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("ray smoke"),
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("ray smoke"),
        layout: Some(&pipeline_layout),
        module: &module,
        entry_point: Some("cs_main"),
        compilation_options: Default::default(),
        cache: None,
    });

    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.build_acceleration_structures(
        [&wgpu::BlasBuildEntry {
            blas: &blas,
            geometry: wgpu::BlasGeometries::TriangleGeometries(vec![wgpu::BlasTriangleGeometry {
                size: &size,
                vertex_buffer: &vertex_buffer,
                first_vertex: 0,
                vertex_stride: 12,
                index_buffer: Some(&index_buffer),
                first_index: Some(0),
                transform_buffer: None,
                transform_buffer_offset: None,
            }]),
        }],
        [&tlas],
    );
    // The bind group is made after the build, so the TLAS it names has been built.
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("ray smoke"),
        layout: &layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: tlas.as_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: output.as_entire_binding(),
            },
        ],
    });
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(1, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, 16);
    queue.submit([encoder.finish()]);

    readback.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let hit: [f32; 4] = *bytemuck::from_bytes(&readback.get_mapped_range(..).unwrap());
    readback.unmap();

    assert_eq!(hit[0], 1.0, "the ray committed a triangle hit");
    assert!(
        (hit[1] - 2.0).abs() < 1e-4,
        "the triangle is 2 m down -Z, the ray reports {}",
        hit[1]
    );
    assert_eq!(hit[2], 7.0, "the instance's custom data comes back");
    assert_eq!(hit[3], 0.0, "the one triangle is primitive 0");
}

/// `ACKEE_RAY_TRACING=off` is what the tests and the parity harness use to take the fallback
/// on a GPU that traces. It is read when the renderer is built, so this checks the reading
/// rather than a second renderer's capabilities.
#[test]
fn the_environment_variable_forces_the_fallback() {
    // SAFETY: this test reads the variable it sets and no other test in this file reads it;
    // Rust's test harness runs the file's tests on threads of one process, so the variable is
    // set and cleared around a call that touches nothing else.
    let read_with = |value: Option<&str>| unsafe {
        match value {
            Some(value) => std::env::set_var("ACKEE_RAY_TRACING", value),
            None => std::env::remove_var("ACKEE_RAY_TRACING"),
        }
        let forced = RenderCaps::ray_tracing_forced_off();
        std::env::remove_var("ACKEE_RAY_TRACING");
        forced
    };
    assert!(read_with(Some("off")));
    assert!(read_with(Some("OFF")));
    assert!(read_with(Some("0")));
    assert!(read_with(Some("false")));
    assert!(!read_with(Some("on")));
    assert!(!read_with(Some("1")));
    assert!(!read_with(None));
}
