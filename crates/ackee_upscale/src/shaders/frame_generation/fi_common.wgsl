// FSR 3 frame generation, WGSL port for Ackee: the frame interpolation's constants and the
// helpers its passes share. Ported from ffx_frameinterpolation_callbacks_hlsl.h (the constant
// buffers and their getters) and ffx_frameinterpolation_common.h from the AMD FidelityFX SDK
// v1.1.4. The helpers that read the vector fields and the inpainting pyramid are in
// fi_vector_field.wgsl. See crates/ackee_upscale/LICENSES.md and src/frame_generation/mod.rs
// for what differs from the HLSL and why. The original notice:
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

// Depth is 0 at the near plane and 1 at the far plane.
const FFX_FRAMEINTERPOLATION_OPTION_INVERTED_DEPTH: bool = false;

// ---------------------------------------------------------------------------------------------
// cbFI, followed by the port's own values. The layout matches `FrameInterpolationConstants` in
// src/frame_generation/constants.rs.
// ---------------------------------------------------------------------------------------------

struct FrameInterpolationConstants {
    renderSize: vec2<i32>,
    displaySize: vec2<i32>,
    displaySizeRcp: vec2<f32>,
    cameraNear: f32,
    cameraFar: f32,
    upscalerTargetSize: vec2<i32>,
    Mode: i32,
    reset: i32,
    fDeviceToViewDepth: vec4<f32>,
    deltaTime: f32,
    HUDLessAttachedFactor: i32,
    distortionFieldSize: vec2<i32>,
    opticalFlowScale: vec2<f32>,
    opticalFlowBlockSize: i32,
    dispatchFlags: u32,
    maxRenderSize: vec2<i32>,
    opticalFlowHalfResMode: i32,
    NumInstances: i32,
    interpolationRectBase: vec2<i32>,
    interpolationRectSize: vec2<i32>,
    debugBarColor: vec3<f32>,
    backBufferTransferFunction: u32,
    minMaxLuminance: vec2<f32>,
    fTanHalfFOV: f32,
    _pad1: i32,
    fJitter: vec2<f32>,
    fMotionVectorScale: vec2<f32>,
    // Port additions. The optical flow's vectors: its level 0 size (the display size / 8,
    // rounded up).
    uOpticalFlowVectorSize: vec2<u32>,
    // The optical-flow vector field's allocation (the SDK allocates the maximum render size).
    uOpticalFlowFieldSize: vec2<u32>,
    // 1 when a UI texture is composited over the generated frame.
    uUiComposite: u32,
    // The levels of the output format the interpolated colour is rounded to before the
    // inpainting reads it (1023 for Rgb10a2Unorm), or 0 when the intermediate holds the format.
    fIntermediateSteps: f32,
    uPad2: vec2<u32>,
    // The inpainting pyramid's mips (the SDK's R16G16B16A16_FLOAT texture at half the display
    // size with every mip): width, height, first texel in the buffer, 0.
    uPyramidMips: array<vec4<u32>, 13>,
}

@group(0) @binding(0) var<uniform> cbFI: FrameInterpolationConstants;

fn Jitter() -> vec2<f32> {
    return cbFI.fJitter;
}

fn MotionVectorScale() -> vec2<f32> {
    return cbFI.fMotionVectorScale;
}

fn InterpolationRectBase() -> vec2<i32> {
    return cbFI.interpolationRectBase;
}

fn InterpolationRectSize() -> vec2<i32> {
    return cbFI.interpolationRectSize;
}

fn RenderSize() -> vec2<i32> {
    return cbFI.renderSize;
}

fn DisplaySize() -> vec2<i32> {
    return cbFI.displaySize;
}

fn Reset() -> bool {
    return cbFI.reset == 1;
}

fn DeviceToViewSpaceTransformFactors() -> vec4<f32> {
    return cbFI.fDeviceToViewDepth;
}

fn GetOpticalFlowSize() -> vec2<i32> {
    return vec2<i32>((1.0 / cbFI.opticalFlowScale) / vec2<f32>(f32(cbFI.opticalFlowBlockSize)));
}

fn GetOpticalFlowSize2() -> vec2<i32> {
    return GetOpticalFlowSize() * 1;
}

fn GetOpticalFlowScale() -> vec2<f32> {
    return cbFI.opticalFlowScale;
}

fn GetOpticalFlowBlockSize() -> i32 {
    return cbFI.opticalFlowBlockSize;
}

fn GetHUDLessAttachedFactor() -> i32 {
    return cbFI.HUDLessAttachedFactor;
}

fn GetDispatchFlags() -> u32 {
    return cbFI.dispatchFlags;
}

fn GetMaxRenderSize() -> vec2<i32> {
    return cbFI.maxRenderSize;
}

fn TanHalfFoV() -> f32 {
    return cbFI.fTanHalfFOV;
}

fn BackBufferTransferFunction() -> u32 {
    return cbFI.backBufferTransferFunction;
}

fn MinLuminance() -> f32 {
    return cbFI.minMaxLuminance[0];
}

fn MaxLuminance() -> f32 {
    return cbFI.minMaxLuminance[1];
}

const COUNTER_SPD: u32 = 0u;
const COUNTER_FRAME_INDEX_SINCE_LAST_RESET: u32 = 1u;

// ---------------------------------------------------------------------------------------------
// ffx_frameinterpolation_common.h
// ---------------------------------------------------------------------------------------------

const FFX_FRAMEINTERPOLATION_DISPATCH_DRAW_DEBUG_TEAR_LINES: u32 = 1u << 0u;
const FFX_FRAMEINTERPOLATION_DISPATCH_DRAW_DEBUG_RESET_INDICATORS: u32 = 1u << 1u;
const FFX_FRAMEINTERPOLATION_DISPATCH_DRAW_DEBUG_VIEW: u32 = 1u << 2u;

const FFX_FRAMEINTERPOLATION_EPSILON: f32 = 1e-03;
const FFX_FRAMEINTERPOLATION_FLT_MAX: f32 = 3.402823466e+38;
const FFX_FRAMEINTERPOLATION_FLT_MIN: f32 = 1.175494351e-38;

const fReconstructedDepthBilinearWeightThreshold: f32 = FFX_FRAMEINTERPOLATION_EPSILON;

fn RGBToLuma(fLinearRgb: vec3<f32>) -> f32 {
    return dot(fLinearRgb, vec3<f32>(0.2126, 0.7152, 0.0722));
}

fn LinearRec2020ToLuminance(linearRec2020RGB: vec3<f32>) -> f32 {
    return 0.2627 * linearRec2020RGB.x + 0.678 * linearRec2020RGB.y + 0.0593 * linearRec2020RGB.z;
}

fn ffxscRGBToLinear(value: vec3<f32>, minLuminance: f32, maxLuminance: f32) -> vec3<f32> {
    let p = value - vec3<f32>(minLuminance / 80.0);
    return p / vec3<f32>((maxLuminance - minLuminance) / 80.0);
}

fn RawRGBToLinear(fRawRgb: vec3<f32>) -> vec3<f32> {
    var fLinearRgb = vec3<f32>(0.0);

    switch (BackBufferTransferFunction()) {
        case 0u: {
            fLinearRgb = ffxLinearFromSrgb(fRawRgb);
        }
        case 1u: {
            fLinearRgb = ffxLinearFromPQ(fRawRgb) * (10000.0 / MaxLuminance());
        }
        case 2u: {
            fLinearRgb = ffxscRGBToLinear(fRawRgb, MinLuminance(), MaxLuminance());
        }
        default: {}
    }

    return fLinearRgb;
}

fn RawRGBToLuminance(fRawRgb: vec3<f32>) -> f32 {
    var fLuminance = 0.0;

    switch (BackBufferTransferFunction()) {
        case 0u: {
            fLuminance = RGBToLuma(RawRGBToLinear(fRawRgb));
        }
        case 1u: {
            fLuminance = LinearRec2020ToLuminance(RawRGBToLinear(fRawRgb));
        }
        case 2u: {
            fLuminance = RGBToLuma(RawRGBToLinear(fRawRgb));
        }
        default: {}
    }

    return fLuminance;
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

fn ConvertFromDeviceDepthToViewSpace(fDeviceDepth: f32) -> f32 {
    let deviceToViewDepth = DeviceToViewSpaceTransformFactors();
    return deviceToViewDepth[1] / (fDeviceDepth - deviceToViewDepth[0]);
}

fn ComputeNdc(fPxPos: vec2<f32>, iSize: vec2<i32>) -> vec2<f32> {
    return fPxPos / vec2<f32>(iSize) * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
}

fn GetViewSpacePosition(iViewportPos: vec2<i32>, iViewportSize: vec2<i32>, fDeviceDepth: f32) -> vec3<f32> {
    let fDeviceToViewDepth = DeviceToViewSpaceTransformFactors();

    let Z = ConvertFromDeviceDepthToViewSpace(fDeviceDepth);

    let fNdcPos = ComputeNdc(vec2<f32>(iViewportPos), iViewportSize);
    let X = fDeviceToViewDepth[2] * fNdcPos.x * Z;
    let Y = fDeviceToViewDepth[3] * fNdcPos.y * Z;

    return vec3<f32>(X, Y, Z);
}

fn IsOnScreen(pos: vec2<i32>, size: vec2<i32>) -> bool {
    return all(bitcast<vec2<u32>>(pos) < bitcast<vec2<u32>>(size));
}

fn IsUvInside(fUv: vec2<f32>) -> bool {
    return (fUv.x > 0.0 && fUv.x < 1.0) && (fUv.y > 0.0 && fUv.y < 1.0);
}

fn IsInRect(pos: vec2<i32>, iRectCorner: vec2<i32>, iRectSize: vec2<i32>) -> bool {
    return (pos.x >= iRectCorner.x && pos.x < (iRectSize.x + iRectCorner.x) && pos.y >= iRectCorner.y && pos.y < (iRectSize.y + iRectCorner.y));
}

fn MinDividedByMax(v0: f32, v1: f32) -> f32 {
    let m = max(v0, v1);
    return select(0.0, min(v0, v1) / m, m != 0.0);
}

fn NormalizedDot3(v0: vec3<f32>, v1: vec3<f32>) -> f32 {
    let fMaxLength = max(length(v0), length(v1));

    return select(1.0, dot(v0 / fMaxLength, v1 / fMaxLength), fMaxLength > 0.0);
}

//
// MOTION VECTOR FIELD
//

const MOTION_VECTOR_FIELD_ENTRY_BIT_COUNT: u32 = 32u;

// Make sure all bit counts add up to MOTION_VECTOR_FIELD_ENTRY_BIT_COUNT
const MOTION_VECTOR_FIELD_VECTOR_COEFFICIENT_BIT_COUNT: u32 = 16u;
const MOTION_VECTOR_FIELD_PRIORITY_LOW_BIT_COUNT: u32 = 5u;
const MOTION_VECTOR_FIELD_PRIORITY_HIGH_BIT_COUNT: u32 = 10u;
const MOTION_VECTOR_PRIMARY_VECTOR_INDICATION_BIT_COUNT: u32 = 1u;

const MOTION_VECTOR_FIELD_PRIMARY_VECTOR_INDICATION_BIT: u32 = 1u << (MOTION_VECTOR_FIELD_ENTRY_BIT_COUNT - 1u);

const PRIORITY_LOW_MAX: u32 = (1u << MOTION_VECTOR_FIELD_PRIORITY_LOW_BIT_COUNT) - 1u;
const PRIORITY_HIGH_MAX: u32 = (1u << MOTION_VECTOR_FIELD_PRIORITY_HIGH_BIT_COUNT) - 1u;

const PRIORITY_LOW_OFFSET: u32 = MOTION_VECTOR_FIELD_VECTOR_COEFFICIENT_BIT_COUNT;
const PRIORITY_HIGH_OFFSET: u32 = PRIORITY_LOW_OFFSET + MOTION_VECTOR_FIELD_PRIORITY_LOW_BIT_COUNT;
const PRIMARY_VECTOR_INDICATION_OFFSET: u32 = PRIORITY_HIGH_OFFSET + MOTION_VECTOR_FIELD_PRIORITY_HIGH_BIT_COUNT;

struct VectorFieldEntry {
    fMotionVector: vec2<f32>,
    uHighPriorityFactor: f32,
    uLowPriorityFactor: f32,
    bValid: bool,
    bPrimary: bool,
    bSecondary: bool,
    bInPainted: bool,
    fVelocity: f32,
    bNegOutside: bool,
    bPosOutside: bool,
}

fn NewVectorFieldEntry() -> VectorFieldEntry {
    var vfe: VectorFieldEntry;
    vfe.fMotionVector = vec2<f32>(0.0, 0.0);
    vfe.uHighPriorityFactor = 0.0;
    vfe.uLowPriorityFactor = 0.0;
    vfe.bValid = false;
    vfe.bPrimary = false;
    vfe.bSecondary = false;
    vfe.bInPainted = false;
    vfe.fVelocity = 0.0;
    vfe.bNegOutside = false;
    vfe.bPosOutside = false;
    return vfe;
}

fn PackedVectorFieldEntryIsPrimary(packedEntry: u32) -> bool {
    return ((packedEntry & MOTION_VECTOR_FIELD_PRIMARY_VECTOR_INDICATION_BIT) != 0u);
}

fn PackVectorFieldEntries(bIsPrimary: bool, uHighPriorityFactor: u32, uLowPriorityFactor: u32, fMotionVector: vec2<f32>) -> vec2<u32> {
    let uPriority =
        (select(0u, 1u, bIsPrimary) * MOTION_VECTOR_FIELD_PRIMARY_VECTOR_INDICATION_BIT)
        | ((uHighPriorityFactor & PRIORITY_HIGH_MAX) << PRIORITY_HIGH_OFFSET)
        | ((uLowPriorityFactor & PRIORITY_LOW_MAX) << PRIORITY_LOW_OFFSET);

    let packedX = uPriority | F32ToF16Bits(fMotionVector.x);
    let packedY = uPriority | F32ToF16Bits(fMotionVector.y);

    return vec2<u32>(packedX, packedY);
}

fn UnpackVectorFieldEntries(packed: vec2<u32>) -> VectorFieldEntry {
    var vfElement = NewVectorFieldEntry();
    vfElement.uHighPriorityFactor = f32((packed.x >> PRIORITY_HIGH_OFFSET) & PRIORITY_HIGH_MAX) / f32(PRIORITY_HIGH_MAX);
    vfElement.uLowPriorityFactor = f32((packed.x >> PRIORITY_LOW_OFFSET) & PRIORITY_LOW_MAX) / f32(PRIORITY_LOW_MAX);

    vfElement.bPrimary = PackedVectorFieldEntryIsPrimary(packed.x);
    vfElement.bValid = (vfElement.uHighPriorityFactor > 0.0);
    vfElement.bSecondary = vfElement.bValid && !vfElement.bPrimary;

    // Reverse priority factor for secondary vectors
    if (vfElement.bSecondary) {
        vfElement.uHighPriorityFactor = 1.0 - vfElement.uHighPriorityFactor;
    }

    vfElement.fMotionVector.x = F16BitsToF32(packed.x);
    vfElement.fMotionVector.y = F16BitsToF32(packed.y);
    vfElement.bInPainted = false;
    return vfElement;
}

// ---------------------------------------------------------------------------------------------
// Port helpers: where an entry of a vector field or a depth lives in its buffer.
// ---------------------------------------------------------------------------------------------

// The game vector field and the reconstructed depths are maximum-render-size surfaces in the SDK.
fn MaxRenderIndex(iPxPos: vec2<i32>) -> u32 {
    return u32(iPxPos.y) * u32(GetMaxRenderSize().x) + u32(iPxPos.x);
}

fn OpticalFlowFieldIndex(iPxPos: vec2<i32>) -> u32 {
    return u32(iPxPos.y) * cbFI.uOpticalFlowFieldSize.x + u32(iPxPos.x);
}

// The reconstructed depths: the SDK's R32_UINT surfaces, written with InterlockedMin of the
// depth's bits over a clear to 1.0, are buffers holding the distance below asuint(1.0), written
// with atomicMax, so a zeroed buffer is the clear value.
const RECONSTRUCTED_DEPTH_FAR_BITS: u32 = 0x3f800000u;

fn DecodeReconstructedDepth(stored: u32) -> f32 {
    return bitcast<f32>(RECONSTRUCTED_DEPTH_FAR_BITS - stored);
}
