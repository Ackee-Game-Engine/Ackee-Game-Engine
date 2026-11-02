// Auto-exposure: metering the frame and adapting to it.
//
// The Full tier builds a 256-bin histogram of log luminance over the HDR scene in a compute
// shader and averages it; the Downlevel tier, which has no compute at all, averages the
// smallest bloom mip in a fragment shader instead. Both end at the same place: a 1 x 1
// Rgba16Float texture whose red channel is log2 of the exposure multiplier, which the
// composite reads.
//
// log2 rather than the multiplier itself because a bright outdoor scene wants a multiplier of
// a few times 1e-5, which is subnormal in a half float; its logarithm is about -15, which is
// not.
//
// Adaptation is advanced by the frame's clamped delta, so a replay stepped at a fixed rate
// settles on the same value every run.

struct ExposureParams {
    // x: lowest EV100 the meter may settle on, y: highest, z: speed adapting to a brighter
    // scene, w: speed adapting to a darker one
    bounds: vec4<f32>,
    // x: the frame's delta in seconds (clamped), y: 1 to snap straight to the target (the
    // first frame after a reset), z: the linear value a metered surface comes out at
    // (photographic middle grey), w: cd/m² per unit of the HDR buffer
    adapt: vec4<f32>,
    // x, y: the source's size in texels, z: log2 luminance the histogram's first bin holds,
    // w: how many stops the histogram spans
    source: vec4<f32>,
};

const HISTOGRAM_BINS: u32 = 256u;
// A luminance below this is black as far as the meter is concerned, and goes in bin 0.
const METER_BLACK: f32 = 1e-5;

fn meter_luminance(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

// The exposure that puts a surface of this average luminance at middle grey, as log2, with the
// EV100 bounds applied.
//
// `average` is in the renderer's HDR unit; the EV bounds are a photographer's, so the average
// crosses into cd/m² (LUMINANCE_PER_UNIT in exposure.rs) to be clamped and crosses back to
// give a multiplier the composite can apply to the buffer it has. EV100 of a luminance is
// log2(L * 100 / 12.5).
fn target_log_exposure(average: f32, params: ExposureParams) -> f32 {
    let scale = max(params.adapt.w, 1e-6);
    let ev100 = clamp(
        log2(max(average, METER_BLACK) * scale * 8.0),
        params.bounds.x,
        params.bounds.y,
    );
    let bounded = exp2(ev100) / 8.0 / scale;
    return log2(params.adapt.z / bounded);
}

// This frame's exposure, from the last one: an exponential approach whose rate depends on
// which way it is going, because an eye opens up more slowly than it stops down.
fn adapt_log_exposure(previous: f32, wanted: f32, params: ExposureParams) -> f32 {
    if params.adapt.y > 0.5 {
        return wanted;
    }
    // A wanted value below the previous one is less exposure, which is adapting to a brighter
    // scene.
    let speed = select(params.bounds.w, params.bounds.z, wanted < previous);
    let t = 1.0 - exp(-max(params.adapt.x, 0.0) * max(speed, 0.0));
    return previous + (wanted - previous) * t;
}


@if(EXPOSURE_COMPUTE)
@group(0) @binding(0) var<uniform> exposure_params: ExposureParams;
@if(EXPOSURE_COMPUTE)
@group(0) @binding(1) var scene: texture_2d<f32>;
@if(EXPOSURE_COMPUTE)
@group(0) @binding(2) var<storage, read_write> histogram: array<atomic<u32>, 256>;
// One float: the last frame's log2 exposure, so adaptation has a history a compute shader can
// read (the result texture is write-only).
@if(EXPOSURE_COMPUTE)
@group(0) @binding(3) var<storage, read_write> exposure_state: array<f32, 2>;
@if(EXPOSURE_COMPUTE)
@group(0) @binding(4) var exposure_result: texture_storage_2d<rgba16float, write>;

@if(EXPOSURE_COMPUTE)
var<workgroup> bins: array<atomic<u32>, 256>;

// A luminance's bin: 0 for black, else its place in the [first, first + span] stop range.
@if(EXPOSURE_COMPUTE)
fn luminance_bin(l: f32, params: ExposureParams) -> u32 {
    if l < METER_BLACK {
        return 0u;
    }
    let t = (log2(l) - params.source.z) / params.source.w;
    return u32(clamp(t, 0.0, 1.0) * 254.0 + 1.0);
}

@if(EXPOSURE_COMPUTE)
@compute @workgroup_size(16, 16)
fn cs_histogram(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(local_invocation_index) local: u32,
) {
    atomicStore(&bins[local], 0u);
    workgroupBarrier();
    let size = vec2<u32>(exposure_params.source.xy);
    if id.x < size.x && id.y < size.y {
        let color = textureLoad(scene, vec2<i32>(id.xy), 0).rgb;
        let bin = luminance_bin(meter_luminance(color), exposure_params);
        atomicAdd(&bins[bin], 1u);
    }
    workgroupBarrier();
    let count = atomicLoad(&bins[local]);
    if count > 0u {
        atomicAdd(&histogram[local], count);
    }
}

// One workgroup: the histogram's weighted average, the adaptation step, and the result.
@if(EXPOSURE_COMPUTE)
@compute @workgroup_size(256)
fn cs_average(@builtin(local_invocation_index) local: u32) {
    let count = atomicLoad(&histogram[local]);
    // Bin 0 is black and carries no luminance of its own; it still counts as area, or a dark
    // sky would pull the whole frame up.
    atomicStore(&bins[local], count * local);
    // Clear for the next frame while the sum is being taken.
    atomicStore(&histogram[local], 0u);
    workgroupBarrier();
    var stride = 128u;
    loop {
        if stride == 0u {
            break;
        }
        if local < stride {
            atomicAdd(&bins[local], atomicLoad(&bins[local + stride]));
        }
        workgroupBarrier();
        stride = stride >> 1u;
    }
    if local != 0u {
        return;
    }
    let weighted = f32(atomicLoad(&bins[0]));
    let params = exposure_params;
    let texels = max(params.source.x * params.source.y, 1.0);
    // The mean bin, back to a luminance.
    let mean_bin = weighted / texels;
    var average = METER_BLACK;
    if mean_bin >= 1.0 {
        average = exp2((mean_bin - 1.0) / 254.0 * params.source.w + params.source.z);
    }
    let wanted = target_log_exposure(average, params);
    let value = adapt_log_exposure(exposure_state[0], wanted, params);
    exposure_state[0] = value;
    exposure_state[1] = average;
    textureStore(exposure_result, vec2<i32>(0, 0), vec4<f32>(value, average, 0.0, 1.0));
}


// The Downlevel path: one fragment, sampling the HDR scene on a grid and the 1 x 1 result of
// the frame before it.
//
// It samples the scene and not the bloom chain's smallest mip, which was the plan: that chain
// begins with a bright pass, so its mips hold only what is above the bloom threshold, and the
// average of that is not the average of the frame. A grid of taps over the scene is what a
// spot-averaging meter does anyway.
@if(!EXPOSURE_COMPUTE)
@group(0) @binding(0) var<uniform> exposure_params: ExposureParams;
@if(!EXPOSURE_COMPUTE)
@group(0) @binding(1) var scene: texture_2d<f32>;
@if(!EXPOSURE_COMPUTE)
@group(0) @binding(2) var scene_sampler: sampler;
@if(!EXPOSURE_COMPUTE)
@group(0) @binding(3) var previous: texture_2d<f32>;

@if(!EXPOSURE_COMPUTE)
struct ExposureOut {
    @builtin(position) position: vec4<f32>,
};

@if(!EXPOSURE_COMPUTE)
@vertex
fn vs_exposure(@builtin(vertex_index) index: u32) -> ExposureOut {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    var out: ExposureOut;
    out.position = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    return out;
}

// Taps across the frame, in each direction.
@if(!EXPOSURE_COMPUTE)
const METER_TAPS: i32 = 16;

@if(!EXPOSURE_COMPUTE)
@fragment
fn fs_exposure() -> @location(0) vec4<f32> {
    // The log average, which is what a histogram's mean bin is: a few bright texels do not
    // decide the frame.
    var sum = 0.0;
    for (var y = 0; y < METER_TAPS; y++) {
        for (var x = 0; x < METER_TAPS; x++) {
            let uv = (vec2<f32>(f32(x), f32(y)) + 0.5) / f32(METER_TAPS);
            let color = textureSampleLevel(scene, scene_sampler, uv, 0.0).rgb;
            sum += log2(max(meter_luminance(color), METER_BLACK));
        }
    }
    let average = exp2(sum / f32(METER_TAPS * METER_TAPS));
    let params = exposure_params;
    let wanted = target_log_exposure(average, params);
    let value = adapt_log_exposure(textureLoad(previous, vec2<i32>(0, 0), 0).r, wanted, params);
    return vec4<f32>(value, average, 0.0, 1.0);
}

