// Global material parameters (MAX_MATERIAL_PARAMETERS in parameters.rs): one small uniform
// that every material bind group points at, so writing a parameter writes four floats and
// nothing is rebuilt.
//
// The rasterized path binds it beside the material (group 1, binding 7); the ray-traced path
// binds it beside the ray scene's tables at the same slot. Either way it is the same buffer.
//
// A material names a parameter by its slot plus one, so zero is "no parameter"; a slot nobody
// has set reads one, which is a material that has not changed.

struct MaterialParameters {
    values: array<vec4<f32>, 32>,
    // The engine's own slot (EngineParameters in parameters.rs), never named: x the texture
    // mip bias an upscaler asks for, y 2^bias, which scales a sampling gradient by the bias.
    engine: vec4<f32>,
};

// The ray path's group 1 holds a binding array, and a bind group may not have both a binding
// array and a uniform buffer, so there it is a read-only storage buffer instead. Same buffer,
// same contents: it is created with both usages.
@if(PARAMETERS_STORAGE)
@group(1) @binding(7) var<storage, read> material_parameters: MaterialParameters;
@if(!PARAMETERS_STORAGE && PARAMETERS_TERRAIN)
@group(1) @binding(9) var<uniform> material_parameters: MaterialParameters;
@if(!PARAMETERS_STORAGE && !PARAMETERS_TERRAIN)
@group(1) @binding(7) var<uniform> material_parameters: MaterialParameters;

// The value a material's parameter code names (0: no parameter).
fn material_parameter(code: u32) -> vec4<f32> {
    if code == 0u {
        return vec4<f32>(1.0);
    }
    return material_parameters.values[code - 1u];
}

// A sampling gradient moved by the engine's mip bias: sharper textures while an upscaler draws
// below the output's size. At a bias of zero the scale is exactly one and the gradient is
// returned untouched, so a frame with no upscaler samples exactly what it always did.
fn material_bias_gradient(gradient: vec2<f32>) -> vec2<f32> {
    @if(NO_MIP_BIAS)
    return gradient;
    @if(!NO_MIP_BIAS)
    let scale = material_parameters.engine.y;
    @if(!NO_MIP_BIAS)
    return select(gradient * scale, gradient, scale == 1.0);
}
