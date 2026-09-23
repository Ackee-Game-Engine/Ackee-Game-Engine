// A plain bilinear stretch from the render size to the output size (see bilinear.rs).

struct Params {
    source_scale: vec2<f32>,
    output_size: vec2<u32>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var colour: texture_2d<f32>;
@group(0) @binding(2) var linear_sampler: sampler;
@group(0) @binding(3) var output: texture_storage_2d<rgba16float, write>;

@compute @workgroup_size(8, 8)
fn cs_bilinear(@builtin(global_invocation_id) id: vec3<u32>) {
    if (any(id.xy >= params.output_size)) {
        return;
    }
    let uv = (vec2<f32>(id.xy) + 0.5) / vec2<f32>(params.output_size) * params.source_scale;
    let value = textureSampleLevel(colour, linear_sampler, uv, 0.0);
    textureStore(output, id.xy, value);
}
