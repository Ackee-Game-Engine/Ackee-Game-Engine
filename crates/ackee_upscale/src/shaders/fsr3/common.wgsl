// FSR 3.1 upscaler, WGSL port for Ackee: the constants, options and helpers every pass shares.
// Ported from ffx_fsr3upscaler_callbacks_hlsl.h (the constant buffer and its getters),
// ffx_fsr3upscaler_common.h and the parts of ffx_core_gpu_common.h the passes use, from the AMD
// FidelityFX SDK v1.1.4. See crates/ackee_upscale/LICENSES.md and src/fsr3/mod.rs for what
// differs from the HLSL and why. The original notice:
//
// This file is part of the FidelityFX SDK.
//
// Copyright (C) 2024 Advanced Micro Devices, Inc.
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files(the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and /or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions :
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.

// ---------------------------------------------------------------------------------------------
// Shader options. The SDK compiles these as permutations; Ackee's inputs fix them.
// ---------------------------------------------------------------------------------------------

// The colour is linear HDR (FFX_FSR3UPSCALER_ENABLE_HIGH_DYNAMIC_RANGE).
const FFX_FSR3UPSCALER_OPTION_HDR_COLOR_INPUT: bool = true;
// Motion is at the render size (no FFX_FSR3UPSCALER_ENABLE_DISPLAY_RESOLUTION_MOTION_VECTORS).
const FFX_FSR3UPSCALER_OPTION_LOW_RESOLUTION_MOTION_VECTORS: bool = true;
// The renderer removes the jitter from its motion.
const FFX_FSR3UPSCALER_OPTION_JITTERED_MOTION_VECTORS: bool = false;
// Depth is 0 at the near plane and 1 at the far plane.
const FFX_FSR3UPSCALER_OPTION_INVERTED_DEPTH: bool = false;

// ---------------------------------------------------------------------------------------------
// cbFSR3Upscaler, followed by cbSPD and cbRCAS (which the SDK binds as a second buffer) and the
// few values this port adds. The layout matches `Constants` in src/fsr3/constants.rs.
// ---------------------------------------------------------------------------------------------

struct Fsr3UpscalerConstants {
    iRenderSize: vec2<i32>,
    iPreviousFrameRenderSize: vec2<i32>,
    iUpscaleSize: vec2<i32>,
    iPreviousFrameUpscaleSize: vec2<i32>,
    iMaxRenderSize: vec2<i32>,
    iMaxUpscaleSize: vec2<i32>,
    fDeviceToViewDepth: vec4<f32>,
    fJitter: vec2<f32>,
    fPreviousFrameJitter: vec2<f32>,
    fMotionVectorScale: vec2<f32>,
    fDownscaleFactor: vec2<f32>,
    fMotionVectorJitterCancellation: vec2<f32>,
    fTanHalfFOV: f32,
    fJitterSequenceLength: f32,
    fDeltaTime: f32,
    fDeltaPreExposure: f32,
    fViewSpaceToMetersFactor: f32,
    fFrameIndex: f32,
    fVelocityFactor: f32,
    fReactivenessScale: f32,
    fShadingChangeScale: f32,
    fAccumulationAddedPerFrame: f32,
    fMinDisocclusionAccumulation: f32,
    // The SDK's r_input_exposure, a 1x1 texture, as a value.
    fExposure: f32,
    // cbSPD.
    uSpdMips: u32,
    uSpdNumWorkGroups: u32,
    uSpdWorkGroupOffset: vec2<u32>,
    uSpdRenderSize: vec2<u32>,
    // cbRCAS.
    uRcasConfig: vec4<u32>,
    // 1 on a frame that resets the history: the frame info reads as the SDK's clear value.
    uReset: u32,
    uPad0: u32,
    // The size of mip 5 of the SDK's SPD_MIPS, which the luma pyramid keeps in a buffer.
    uSpdMip5Size: vec2<u32>,
}

@group(0) @binding(0) var<uniform> cb: Fsr3UpscalerConstants;

fn RenderSize() -> vec2<i32> {
    return cb.iRenderSize;
}

fn PreviousFrameRenderSize() -> vec2<i32> {
    return cb.iPreviousFrameRenderSize;
}

fn MaxRenderSize() -> vec2<i32> {
    return cb.iMaxRenderSize;
}

fn UpscaleSize() -> vec2<i32> {
    return cb.iUpscaleSize;
}

fn PreviousFrameUpscaleSize() -> vec2<i32> {
    return cb.iPreviousFrameUpscaleSize;
}

fn MaxUpscaleSize() -> vec2<i32> {
    return cb.iMaxUpscaleSize;
}

fn Jitter() -> vec2<f32> {
    return cb.fJitter;
}

fn PreviousFrameJitter() -> vec2<f32> {
    return cb.fPreviousFrameJitter;
}

fn DeviceToViewSpaceTransformFactors() -> vec4<f32> {
    return cb.fDeviceToViewDepth;
}

fn MotionVectorScale() -> vec2<f32> {
    return cb.fMotionVectorScale;
}

fn DownscaleFactor() -> vec2<f32> {
    return cb.fDownscaleFactor;
}

fn MotionVectorJitterCancellation() -> vec2<f32> {
    return cb.fMotionVectorJitterCancellation;
}

fn TanHalfFoV() -> f32 {
    return cb.fTanHalfFOV;
}

fn JitterSequenceLength() -> f32 {
    return cb.fJitterSequenceLength;
}

fn DeltaTime() -> f32 {
    return cb.fDeltaTime;
}

fn DeltaPreExposure() -> f32 {
    return cb.fDeltaPreExposure;
}

fn ViewSpaceToMetersFactor() -> f32 {
    return cb.fViewSpaceToMetersFactor;
}

fn FrameIndex() -> f32 {
    return cb.fFrameIndex;
}

fn VelocityFactor() -> f32 {
    return cb.fVelocityFactor;
}

fn AccumulationAddedPerFrame() -> f32 {
    return cb.fAccumulationAddedPerFrame;
}

fn MinDisocclusionAccumulation() -> f32 {
    return cb.fMinDisocclusionAccumulation;
}

fn MipCount() -> u32 {
    return cb.uSpdMips;
}

fn NumWorkGroups() -> u32 {
    return cb.uSpdNumWorkGroups;
}

fn WorkGroupOffset() -> vec2<u32> {
    return cb.uSpdWorkGroupOffset;
}

fn RCASConfig() -> vec4<u32> {
    return cb.uRcasConfig;
}

// Exposure() from the callbacks: the exposure input, with 0 meaning 1.
fn Exposure() -> f32 {
    var exposure = cb.fExposure;
    if (exposure == 0.0) {
        exposure = 1.0;
    }
    return exposure;
}

// ---------------------------------------------------------------------------------------------
// ffx_core helpers.
// ---------------------------------------------------------------------------------------------

fn ffxSaturate(x: f32) -> f32 {
    return clamp(x, 0.0, 1.0);
}

fn ffxFract(x: vec2<f32>) -> vec2<f32> {
    return x - floor(x);
}

fn ffxMax3(x: f32, y: f32, z: f32) -> f32 {
    return max(x, max(y, z));
}

fn ffxMin3(x: f32, y: f32, z: f32) -> f32 {
    return min(x, min(y, z));
}

fn ffxBitfieldExtract(src: u32, off: u32, bits: u32) -> u32 {
    let mask = (1u << bits) - 1u;
    return (src >> off) & mask;
}

fn ffxBitfieldInsertMask(src: u32, ins: u32, bits: u32) -> u32 {
    let mask = (1u << bits) - 1u;
    return (ins & mask) | (src & (~mask));
}

fn ffxRemapForQuad(a: u32) -> vec2<u32> {
    return vec2<u32>(ffxBitfieldExtract(a, 1u, 3u), ffxBitfieldInsertMask(ffxBitfieldExtract(a, 3u, 3u), a, 1u));
}

fn ffxRemapForWaveReduction(a: u32) -> vec2<u32> {
    return vec2<u32>(
        ffxBitfieldInsertMask(ffxBitfieldExtract(a, 2u, 3u), a, 1u),
        ffxBitfieldInsertMask(ffxBitfieldExtract(a, 3u, 3u), ffxBitfieldExtract(a, 1u, 2u), 2u));
}

fn ffxApproximateReciprocalMedium(value: f32) -> f32 {
    let b = bitcast<f32>(0x7ef19fffu - bitcast<u32>(value));
    return b * (-b * value + 2.0);
}

// ---------------------------------------------------------------------------------------------
// Port helpers (not in the SDK).
// ---------------------------------------------------------------------------------------------

// D3D reads a texel outside a resource as zero and drops a write outside it. WGSL leaves both
// to the implementation, so every load and store below goes through these.
fn InBounds(pos: vec2<i32>, size: vec2<i32>) -> bool {
    return all(bitcast<vec2<u32>>(pos) < bitcast<vec2<u32>>(size));
}

fn TextureSize(dims: vec2<u32>) -> vec2<i32> {
    return vec2<i32>(dims);
}

// The engine's inputs may be larger than the render size (a pool); nothing outside the render
// size is read, as nothing outside a resource is.
fn InputSize(dims: vec2<u32>) -> vec2<i32> {
    return min(RenderSize(), TextureSize(dims));
}

// The sizes of the storage textures the passes write, which are the context's resources
// (fsr3/resources.rs) and the output. They come from the constants, never from
// textureDimensions on a storage texture: naga's HLSL backend wraps that query in one
// `NagaRWDimensions2D` function per storage format, but names and types the parameter after
// the HLSL element type, so two formats that share one (rg32float and rgba16float are both
// `RWTexture2D<float4>`) define the same function twice, and FXC and DXC both refuse the
// module. Sampled textures are all `Texture2D<float4>` here, so querying them is safe.

// The resources at the maximum render size (the colour texture's).
fn MaxRenderResourceSize() -> vec2<i32> {
    return MaxRenderSize();
}

// maxRenderSizeDiv2: the shading change and the farthest depth's mip 1.
fn MaxRenderSizeDiv2() -> vec2<i32> {
    return max(MaxRenderSize() / 2, vec2<i32>(1));
}

// A mip of the SPD texture, which is at least four texels a side at mip 0.
fn SpdMipSize(uMip: u32) -> vec2<i32> {
    return max(max(MaxRenderSizeDiv2(), vec2<i32>(4)) >> vec2<u32>(uMip), vec2<i32>(1));
}

// The internal upscaled colour, at the output size the context was made for.
fn MaxUpscaleResourceSize() -> vec2<i32> {
    return MaxUpscaleSize();
}

// The output texture may be larger than the output size (the frame refuses a smaller one);
// nothing outside the output size is written.
fn UpscaledOutputSize() -> vec2<i32> {
    return UpscaleSize();
}

// The reconstructed previous nearest depth: the SDK's R32_UINT texture, written with
// InterlockedMin, is a storage buffer here (WebGPU has no texture atomics).
const RECONSTRUCTED_DEPTH_FAR_BITS: u32 = 0x3f800000u;

fn ReconstructedDepthIndex(iPxPos: vec2<i32>) -> u32 {
    return u32(iPxPos.y) * u32(MaxRenderSize().x) + u32(iPxPos.x);
}

// The SDK keeps these values in 16-bit float formats that are not storage formats in WebGPU,
// so the port stores them in 32-bit formats rounded to what the 16-bit format would hold.
// The rounding is the hardware's float-to-half conversion, to nearest with ties to even, done
// with bit arithmetic (pack2x16float needs a capability not every WebGPU device has). Values
// beyond the half range saturate at +-65504 rather than becoming infinite.
fn QuantizeF16(v: f32) -> f32 {
    let x = clamp(v, -65504.0, 65504.0);
    let bits = bitcast<u32>(x);
    let sign = bits & 0x80000000u;
    let magnitude = bits & 0x7fffffffu;
    if (magnitude >= 0x38800000u) {
        // A normal half (2^-14 and up): keep ten mantissa bits.
        let rounded = (magnitude + 0x0fffu + ((magnitude >> 13u) & 1u)) & ~0x1fffu;
        return bitcast<f32>(sign | rounded);
    }
    // A subnormal half: a whole number of 2^-24 steps. round() is to nearest even.
    let steps = round(bitcast<f32>(magnitude) * 16777216.0);
    return bitcast<f32>(sign | bitcast<u32>(steps / 16777216.0));
}

fn QuantizeF16x2(v: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(QuantizeF16(v.x), QuantizeF16(v.y));
}

// pow(x, y) for x >= 0 and y > 0. The SDK's pow(0, y) is 0 on D3D; WGSL leaves pow at 0 to the
// implementation.
fn PowNonNegative(x: f32, y: f32) -> f32 {
    if (x <= 0.0) {
        return 0.0;
    }
    return pow(x, y);
}

// And R8_UNORM values kept in a buffer, rounded as the format would hold them.
fn QuantizeUnorm8(v: f32) -> f32 {
    return round(ffxSaturate(v) * 255.0) / 255.0;
}

// ---------------------------------------------------------------------------------------------
// ffx_fsr3upscaler_common.h
// ---------------------------------------------------------------------------------------------

const FSR3UPSCALER_FP16_MIN: f32 = 6.10e-05;
const FSR3UPSCALER_FP16_MAX: f32 = 65504.0;
const FSR3UPSCALER_EPSILON: f32 = FSR3UPSCALER_FP16_MIN;
const FSR3UPSCALER_TONEMAP_EPSILON: f32 = FSR3UPSCALER_FP16_MIN;
const FSR3UPSCALER_FP32_MAX: f32 = 3.402823466e+38;
const FSR3UPSCALER_FP32_MIN: f32 = 1.175494351e-38;

// Reconstructed depth usage
const fReconstructedDepthBilinearWeightThreshold: f32 = FSR3UPSCALER_EPSILON * 10.0;

fn ReconstructedDepthMvPxThreshold(fNearestDepthInMeters: f32) -> f32 {
    return mix(0.25, 0.75, ffxSaturate(fNearestDepthInMeters / 100.0));
}

// Accumulation
const fUpsampleLanczosWeightScale: f32 = 1.0 / 16.0;
const fAverageLanczosWeightPerFrame: f32 = 0.74 * fUpsampleLanczosWeightScale;
const fAccumulationMaxOnMotion: f32 = 3.0 * fUpsampleLanczosWeightScale;

const SHADING_CHANGE_SET_SIZE: i32 = 5;
const iShadingChangeMipStart: i32 = 0;
const fShadingChangeSamplePow: f32 = 1.0 / 1.0;

const fLockThreshold: f32 = 1.0;
const fLockMax: f32 = 2.0;

const REACTIVE: i32 = 0;
const DISOCCLUSION: i32 = 1;
const SHADING_CHANGE: i32 = 2;
const ACCUMULAION: i32 = 3;

const FRAME_INFO_EXPOSURE: i32 = 0;
const FRAME_INFO_LOG_LUMA: i32 = 1;
const FRAME_INFO_SCENE_AVERAGE_LUMA: i32 = 2;

fn ShadingChangeRenderSize() -> vec2<i32> {
    return vec2<i32>(vec2<f32>(RenderSize()) * 0.5);
}

fn ShadingChangeMaxRenderSize() -> vec2<i32> {
    return vec2<i32>(vec2<f32>(MaxRenderSize()) * 0.5);
}

fn PreviousFrameShadingChangeRenderSize() -> vec2<i32> {
    return vec2<i32>(vec2<f32>(PreviousFrameRenderSize()) * 0.5);
}

// The SDK divides by the previous frame's render size, which is zero on a context's first
// frame; the NaN that makes fails every IsUvInside test. The port asks the question directly.
fn HasPreviousFrame() -> bool {
    return all(PreviousFrameRenderSize() > vec2<i32>(0));
}

// Auto exposure
const resetAutoExposureAverageSmoothing: f32 = 1e4;

struct AccumulationPassCommonParams {
    iPxHrPos: vec2<i32>,
    fHrUv: vec2<f32>,
    fLrUvJittered: vec2<f32>,
    fLrUv_HwSampler: vec2<f32>,
    fMotionVector: vec2<f32>,
    fReprojectedHrUv: vec2<f32>,
    f4KVelocity: f32,
    fDisocclusion: f32,
    fReactiveMask: f32,
    fShadingChange: f32,
    fAccumulation: f32,
    fLumaInstabilityFactor: f32,
    fFarthestDepthInMeters: f32,
    bIsExistingSample: bool,
    bIsNewSample: bool,
}

fn Get4KVelocity(fMotionVector: vec2<f32>) -> f32 {
    return length(fMotionVector * vec2<f32>(3840.0, 2160.0));
}

struct RectificationBox {
    boxCenter: vec3<f32>,
    boxVec: vec3<f32>,
    aabbMin: vec3<f32>,
    aabbMax: vec3<f32>,
    fBoxCenterWeight: f32,
}

struct AccumulationPassData {
    clippingBox: RectificationBox,
    fUpsampledColor: vec3<f32>,
    fUpsampledWeight: f32,
    fHistoryColor: vec3<f32>,
    fHistoryWeight: f32,
    fLock: f32,
    fLockContributionThisFrame: f32,
}

// The SDK passes the box inout; WGSL cannot pass a pointer to a struct member to a function,
// so these take the box and return it.
fn RectificationBoxAddInitialSample(rectificationBoxIn: RectificationBox, colorSample: vec3<f32>, fSampleWeight: f32) -> RectificationBox {
    var rectificationBox = rectificationBoxIn;
    rectificationBox.aabbMin = colorSample;
    rectificationBox.aabbMax = colorSample;

    let weightedSample = colorSample * fSampleWeight;
    rectificationBox.boxCenter = weightedSample;
    rectificationBox.boxVec = colorSample * weightedSample;
    rectificationBox.fBoxCenterWeight = fSampleWeight;
    return rectificationBox;
}

fn RectificationBoxAddSample(bInitialSample: bool, rectificationBoxIn: RectificationBox, colorSample: vec3<f32>, fSampleWeight: f32) -> RectificationBox {
    var rectificationBox = rectificationBoxIn;
    if (bInitialSample) {
        rectificationBox = RectificationBoxAddInitialSample(rectificationBox, colorSample, fSampleWeight);
    } else {
        rectificationBox.aabbMin = min(rectificationBox.aabbMin, colorSample);
        rectificationBox.aabbMax = max(rectificationBox.aabbMax, colorSample);

        let weightedSample = colorSample * fSampleWeight;
        rectificationBox.boxCenter += weightedSample;
        rectificationBox.boxVec += colorSample * weightedSample;
        rectificationBox.fBoxCenterWeight += fSampleWeight;
    }
    return rectificationBox;
}

fn RectificationBoxComputeVarianceBoxData(rectificationBoxIn: RectificationBox) -> RectificationBox {
    var rectificationBox = rectificationBoxIn;
    let fWeight = rectificationBox.fBoxCenterWeight;
    rectificationBox.fBoxCenterWeight = select(1.0, fWeight, abs(fWeight) > FSR3UPSCALER_FP32_MIN);
    rectificationBox.boxCenter /= rectificationBox.fBoxCenterWeight;
    rectificationBox.boxVec /= rectificationBox.fBoxCenterWeight;
    let stdDev = sqrt(abs(rectificationBox.boxVec - rectificationBox.boxCenter * rectificationBox.boxCenter));
    rectificationBox.boxVec = stdDev;
    return rectificationBox;
}

fn MinDividedByMaxOr(v0: f32, v1: f32, fOnZeroReturnValue: f32) -> f32 {
    let m = max(v0, v1);
    return select(fOnZeroReturnValue, min(v0, v1) / m, m != 0.0);
}

fn MinDividedByMax(v0: f32, v1: f32) -> f32 {
    let m = max(v0, v1);
    return select(0.0, min(v0, v1) / m, m != 0.0);
}

fn YCoCgToRGB(fYCoCg: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        fYCoCg.x + fYCoCg.y - fYCoCg.z,
        fYCoCg.x + fYCoCg.z,
        fYCoCg.x - fYCoCg.y - fYCoCg.z);
}

fn RGBToYCoCg(fRgb: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        0.25 * fRgb.r + 0.5 * fRgb.g + 0.25 * fRgb.b,
        0.5 * fRgb.r - 0.5 * fRgb.b,
        -0.25 * fRgb.r + 0.5 * fRgb.g - 0.25 * fRgb.b);
}

fn RGBToLuma(fLinearRgb: vec3<f32>) -> f32 {
    return dot(fLinearRgb, vec3<f32>(0.2126, 0.7152, 0.0722));
}

fn Tonemap(fRgb: vec3<f32>) -> vec3<f32> {
    return fRgb / vec3<f32>(max(max(0.0, fRgb.r), max(fRgb.g, fRgb.b)) + 1.0);
}

fn InverseTonemap(fRgb: vec3<f32>) -> vec3<f32> {
    return fRgb / vec3<f32>(max(FSR3UPSCALER_TONEMAP_EPSILON, 1.0 - max(fRgb.r, max(fRgb.g, fRgb.b))));
}

fn IsUvInside(fUv: vec2<f32>) -> bool {
    return (fUv.x >= 0.0 && fUv.x <= 1.0) && (fUv.y >= 0.0 && fUv.y <= 1.0);
}

fn ClampLoad(iPxSample: vec2<i32>, iPxOffset: vec2<i32>, iTextureSize: vec2<i32>) -> vec2<i32> {
    var result = iPxSample + iPxOffset;
    result.x = max(0, min(result.x, iTextureSize.x - 1));
    result.y = max(0, min(result.y, iTextureSize.y - 1));
    return result;
}

fn ClampUv(fUv: vec2<f32>, iTextureSize: vec2<i32>, iResourceSize: vec2<i32>) -> vec2<f32> {
    let fSampleLocation = fUv * vec2<f32>(iTextureSize);
    let fClampedLocation = max(vec2<f32>(0.5, 0.5), min(fSampleLocation, vec2<f32>(iTextureSize) - vec2<f32>(0.5, 0.5)));
    let fClampedUv = fClampedLocation / vec2<f32>(iResourceSize);

    return fClampedUv;
}

fn IsOnScreen(pos: vec2<i32>, size: vec2<i32>) -> bool {
    return all(bitcast<vec2<u32>>(pos) < bitcast<vec2<u32>>(size));
}

fn ComputeAutoExposureFromLavg(fLavg: f32) -> f32 {
    let Lavg = exp(fLavg);

    let S = 100.0; // ISO arithmetic speed
    let K = 12.5;
    let ExposureISO100 = log2((Lavg * S) / K);

    let q = 0.65;
    let Lmax = (78.0 / (q * S)) * pow(2.0, ExposureISO100);

    return 1.0 / Lmax;
}

fn ComputeHrPosFromLrPos(iPxLrPos: vec2<i32>) -> vec2<i32> {
    let fSrcJitteredPos = vec2<f32>(iPxLrPos) + 0.5 - Jitter();
    let fLrPosInHr = (fSrcJitteredPos / vec2<f32>(RenderSize())) * vec2<f32>(UpscaleSize());
    let iPxHrPos = vec2<i32>(floor(fLrPosInHr));
    return iPxHrPos;
}

fn ComputeNdc(fPxPos: vec2<f32>, iSize: vec2<i32>) -> vec2<f32> {
    return fPxPos / vec2<f32>(iSize) * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
}

fn GetViewSpaceDepth(fDeviceDepth: f32) -> f32 {
    let fDeviceToViewDepth = DeviceToViewSpaceTransformFactors();

    // fDeviceToViewDepth details found in ffx_fsr3upscaler.cpp
    return (fDeviceToViewDepth[1] / (fDeviceDepth - fDeviceToViewDepth[0]));
}

fn GetViewSpaceDepthInMeters(fDeviceDepth: f32) -> f32 {
    return GetViewSpaceDepth(fDeviceDepth) * ViewSpaceToMetersFactor();
}

fn GetMaxDistanceInMeters() -> f32 {
    if (FFX_FSR3UPSCALER_OPTION_INVERTED_DEPTH) {
        return GetViewSpaceDepth(0.0) * ViewSpaceToMetersFactor();
    }
    return GetViewSpaceDepth(1.0) * ViewSpaceToMetersFactor();
}

struct BilinearSamplingData {
    iOffsets: array<vec2<i32>, 4>,
    fWeights: array<f32, 4>,
    iBasePos: vec2<i32>,
}

fn GetBilinearSamplingData(fUv: vec2<f32>, iSize: vec2<i32>) -> BilinearSamplingData {
    var data: BilinearSamplingData;

    let fPxSample = (fUv * vec2<f32>(iSize)) - vec2<f32>(0.5, 0.5);
    data.iBasePos = vec2<i32>(floor(fPxSample));
    let fPxFrac = ffxFract(fPxSample);

    data.iOffsets[0] = vec2<i32>(0, 0);
    data.iOffsets[1] = vec2<i32>(1, 0);
    data.iOffsets[2] = vec2<i32>(0, 1);
    data.iOffsets[3] = vec2<i32>(1, 1);

    data.fWeights[0] = (1.0 - fPxFrac.x) * (1.0 - fPxFrac.y);
    data.fWeights[1] = (fPxFrac.x) * (1.0 - fPxFrac.y);
    data.fWeights[2] = (1.0 - fPxFrac.x) * (fPxFrac.y);
    data.fWeights[3] = (fPxFrac.x) * (fPxFrac.y);

    return data;
}
