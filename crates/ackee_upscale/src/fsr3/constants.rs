//! The FSR 3.1 context's per-frame host arithmetic, ported from `fsr3upscalerDispatch`,
//! `fsr3upscalerCreate` and `setupDeviceDepthToViewSpaceDepthParams` in the SDK's
//! `ffx_fsr3upscaler.cpp`, and `ffxSpdSetup` and `FsrRcasCon`, plus the conversions from the
//! engine's conventions to FSR's.

use bytemuck::{Pod, Zeroable};

/// The constant buffer every pass binds at `@group(0) @binding(0)`: the SDK's `cbFSR3Upscaler`
/// followed by `cbSPD`, `cbRCAS` and the port's own values. It matches `Fsr3UpscalerConstants`
/// in `shaders/fsr3/common.wgsl`, field for field.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub(crate) struct Constants {
    pub render_size: [i32; 2],
    pub previous_frame_render_size: [i32; 2],
    pub upscale_size: [i32; 2],
    pub previous_frame_upscale_size: [i32; 2],
    pub max_render_size: [i32; 2],
    pub max_upscale_size: [i32; 2],
    pub device_to_view_depth: [f32; 4],
    pub jitter: [f32; 2],
    pub previous_frame_jitter: [f32; 2],
    pub motion_vector_scale: [f32; 2],
    pub downscale_factor: [f32; 2],
    pub motion_vector_jitter_cancellation: [f32; 2],
    pub tan_half_fov: f32,
    pub jitter_sequence_length: f32,
    pub delta_time: f32,
    pub delta_pre_exposure: f32,
    pub view_space_to_meters_factor: f32,
    pub frame_index: f32,
    pub velocity_factor: f32,
    pub reactiveness_scale: f32,
    pub shading_change_scale: f32,
    pub accumulation_added_per_frame: f32,
    pub min_disocclusion_accumulation: f32,
    pub exposure: f32,
    pub spd_mips: u32,
    pub spd_num_work_groups: u32,
    pub spd_work_group_offset: [u32; 2],
    pub spd_render_size: [u32; 2],
    pub rcas_config: [u32; 4],
    pub reset: u32,
    pub pad0: u32,
    pub spd_mip5_size: [u32; 2],
}

/// The size of [`Constants`], as the shaders declare it.
pub(crate) const CONSTANTS_SIZE: u64 = std::mem::size_of::<Constants>() as u64;

/// One frame's parameters, already in FSR's conventions (see [`FrameParams::from_engine`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FrameParams {
    pub render_size: [u32; 2],
    pub upscale_size: [u32; 2],
    /// FSR's jitter: render pixels, +y down.
    pub jitter: [f32; 2],
    /// The jitter sequence's length, which the SDK's `jitterPhaseCount` steps towards.
    pub jitter_phases: u32,
    pub reset: bool,
    /// 0 to 1; RCAS runs above 0.
    pub sharpness: f32,
    /// The SDK's `frameTimeDelta`, in milliseconds.
    pub frame_time_delta_ms: f32,
    pub camera_near: f32,
    pub camera_far: f32,
    pub camera_fov_angle_vertical: f32,
    /// The exposure input (`r_input_exposure`).
    pub exposure: f32,
    /// The SDK's `preExposure`: what the colour has already been multiplied by.
    pub pre_exposure: f32,
}

impl FrameParams {
    /// Converts the engine's inputs (see the crate documentation) to FSR's:
    ///
    /// - The jitter is the same offset in the same pixels, but FSR's +y is down: FSR turns
    ///   its jitter into the projection offset `(2 * x / width, -2 * y / height)` (the SDK's
    ///   "Camera jitter" guide), where the engine's offset is `2 * jitter / size` with +y up.
    /// - The colour is not pre-exposed, so the pre-exposure is 1, and the engine's exposure,
    ///   which the tonemapper will apply, is FSR's exposure input. FSR multiplies by it for its
    ///   internal tonemapping and divides it out again before it writes.
    /// - `delta_seconds` becomes the SDK's milliseconds.
    pub fn from_engine(
        inputs: &crate::UpscaleInputs<'_>,
        render_size: [u32; 2],
        upscale_size: [u32; 2],
    ) -> Self {
        let exposure = if inputs.exposure.is_finite() && inputs.exposure > 0.0 {
            inputs.exposure
        } else {
            1.0
        };
        let jitter_phases = if inputs.jitter_phases == 0 {
            crate::jitter_phases(render_size[0], upscale_size[0])
        } else {
            inputs.jitter_phases
        };
        Self {
            render_size,
            upscale_size,
            jitter: [inputs.jitter[0], -inputs.jitter[1]],
            jitter_phases,
            reset: inputs.reset,
            sharpness: if inputs.sharpness.is_finite() {
                inputs.sharpness.clamp(0.0, 1.0)
            } else {
                0.0
            },
            frame_time_delta_ms: if inputs.delta_seconds.is_finite() {
                inputs.delta_seconds * 1000.0
            } else {
                0.0
            },
            camera_near: inputs.near,
            camera_far: inputs.far,
            camera_fov_angle_vertical: inputs.vertical_fov,
            exposure,
            pre_exposure: 1.0,
        }
    }

    /// Whether the frame runs RCAS (`enableSharpening`).
    pub fn sharpening(&self) -> bool {
        self.sharpness > 0.0
    }
}

/// The engine's motion (an NDC delta, current minus previous, +y up) scaled to FSR's (a UV
/// offset from the current pixel to where it was, +y down): `previous_uv = uv - motion * (0.5,
/// -0.5)`, so FSR's vector is `motion * (-0.5, 0.5)`. The SDK computes the shader's scale as
/// `motionVectorScale / renderSize`; this is that quotient for `motionVectorScale = (-0.5 *
/// width, 0.5 * height)`.
pub(crate) const MOTION_VECTOR_SCALE: [f32; 2] = [-0.5, 0.5];

/// What one frame's dispatches need besides the constants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FramePlan {
    /// The SDK's `isOddFrame`, which picks the ping-pong resources.
    pub odd: bool,
    /// The context's first frame (or the first after a reset): clear the accumulation and the
    /// luma, as the SDK's `firstExecution` does.
    pub first_execution: bool,
    pub sharpening: bool,
    /// The SPD dispatch (`ffxSpdSetup`) and its mip count.
    pub spd_dispatch: [u32; 2],
    pub spd_mips: u32,
}

/// The context state the SDK keeps between dispatches (`FfxFsr3UpscalerContext_Private`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Context {
    pub constants: Constants,
    first_execution: bool,
    resource_frame_index: u32,
    pre_exposure: f32,
    previous_frame_pre_exposure: f32,
}

/// `FSR3UPSCALER_MAX_QUEUED_FRAMES`: the ping-pong index wraps at this (even) count.
const MAX_QUEUED_FRAMES: u32 = 16;

impl Context {
    /// A new context for internal resources of these sizes (`fsr3upscalerCreate`).
    pub fn new(max_render_size: [u32; 2], max_upscale_size: [u32; 2]) -> Self {
        let constants = Constants {
            max_render_size: [max_render_size[0] as i32, max_render_size[1] as i32],
            max_upscale_size: [max_upscale_size[0] as i32, max_upscale_size[1] as i32],
            velocity_factor: 1.0,
            reactiveness_scale: 1.0,
            shading_change_scale: 1.0,
            accumulation_added_per_frame: 1.0 / 3.0,
            min_disocclusion_accumulation: -1.0 / 3.0,
            ..Constants::default()
        };
        Self {
            constants,
            first_execution: true,
            resource_frame_index: 0,
            pre_exposure: 0.0,
            previous_frame_pre_exposure: 0.0,
        }
    }

    /// Updates the constants for one frame, as `fsr3upscalerDispatch` does, and returns what
    /// the dispatches need.
    ///
    /// A reset rebuilds the context before the frame, as destroying and re-creating the SDK's
    /// context would. The SDK's own reset keeps the previous frame's jitter, sizes and luma, so
    /// the first frame after it still measures its shading change against the frame before the
    /// cut; here the frame after a reset is the same frame a new upscaler would produce.
    pub fn prepare(&mut self, params: &FrameParams) -> FramePlan {
        if params.reset && !self.first_execution {
            let max_render = [
                self.constants.max_render_size[0] as u32,
                self.constants.max_render_size[1] as u32,
            ];
            let max_upscale = [
                self.constants.max_upscale_size[0] as u32,
                self.constants.max_upscale_size[1] as u32,
            ];
            *self = Self::new(max_render, max_upscale);
        }

        let first_execution = self.first_execution;
        let odd = self.resource_frame_index & 1 != 0;
        let reset_accumulation = params.reset || self.first_execution;
        self.first_execution = false;

        let c = &mut self.constants;
        c.previous_frame_jitter = c.jitter;
        c.jitter = params.jitter;

        c.previous_frame_render_size = c.render_size;
        c.render_size = [params.render_size[0] as i32, params.render_size[1] as i32];

        // compute the horizontal FOV for the shader from the vertical one.
        let aspect_ratio = params.render_size[0] as f32 / params.render_size[1] as f32;
        let camera_angle_horizontal =
            ((params.camera_fov_angle_vertical / 2.0).tan() * aspect_ratio).atan() * 2.0;
        c.tan_half_fov = (camera_angle_horizontal * 0.5).tan();
        c.view_space_to_meters_factor = 1.0;

        c.device_to_view_depth = device_to_view_depth(
            params.camera_near,
            params.camera_far,
            params.camera_fov_angle_vertical,
            params.render_size,
        );

        c.previous_frame_upscale_size = c.upscale_size;
        c.upscale_size = [params.upscale_size[0] as i32, params.upscale_size[1] as i32];

        c.downscale_factor = [
            c.render_size[0] as f32 / c.upscale_size[0] as f32,
            c.render_size[1] as f32 / c.upscale_size[1] as f32,
        ];

        // calculate pre-exposure relevant factors
        c.delta_pre_exposure = 1.0;
        self.previous_frame_pre_exposure = self.pre_exposure;
        self.pre_exposure = if params.pre_exposure != 0.0 {
            params.pre_exposure
        } else {
            1.0
        };
        if self.previous_frame_pre_exposure > 0.0 {
            c.delta_pre_exposure = self.pre_exposure / self.previous_frame_pre_exposure;
        }

        // motion vector data (render-size motion; see MOTION_VECTOR_SCALE)
        c.motion_vector_scale = MOTION_VECTOR_SCALE;
        // The renderer removes the jitter from its motion, so there is no jitter cancellation
        // (FFX_FSR3UPSCALER_ENABLE_MOTION_VECTORS_JITTER_CANCELLATION is off).
        c.motion_vector_jitter_cancellation = [0.0; 2];

        // lock data: the sequence length steps towards the jitter sequence's by one a frame.
        let jitter_phase_count = params.jitter_phases.max(1) as i32;
        if reset_accumulation || c.jitter_sequence_length == 0.0 {
            c.jitter_sequence_length = jitter_phase_count as f32;
        } else {
            let jitter_phase_count_delta =
                (jitter_phase_count as f32 - c.jitter_sequence_length) as i32;
            if jitter_phase_count_delta > 0 {
                c.jitter_sequence_length += 1.0;
            } else if jitter_phase_count_delta < 0 {
                c.jitter_sequence_length -= 1.0;
            }
        }

        // convert delta time to seconds and clamp to [0, 1].
        c.delta_time = (params.frame_time_delta_ms / 1000.0).clamp(0.0, 1.0);

        if reset_accumulation {
            c.frame_index = 0.0;
        } else {
            c.frame_index += 1.0;
        }

        c.exposure = params.exposure;
        c.reset = u32::from(reset_accumulation);

        let spd = spd_setup([0, 0, params.render_size[0], params.render_size[1]]);
        c.spd_mips = spd.mips;
        c.spd_num_work_groups = spd.num_work_groups;
        c.spd_work_group_offset = spd.work_group_offset;
        c.spd_render_size = params.render_size;
        c.spd_mip5_size = spd_mip5_size([c.max_render_size[0] as u32, c.max_render_size[1] as u32]);

        self.constants.rcas_config = rcas_config(params.sharpness);

        self.resource_frame_index = (self.resource_frame_index + 1) % MAX_QUEUED_FRAMES;

        FramePlan {
            odd,
            first_execution,
            sharpening: params.sharpening(),
            spd_dispatch: spd.dispatch,
            spd_mips: spd.mips,
        }
    }
}

/// The device-depth-to-view-depth factors (`setupDeviceDepthToViewSpaceDepthParams`) for depth
/// that is not inverted and a far plane that is not infinite: `view = [1] / (device - [0])`,
/// and `[2]`, `[3]` turn NDC into view-space x and y at unit depth.
pub(crate) fn device_to_view_depth(
    near: f32,
    far: f32,
    fov_vertical: f32,
    render_size: [u32; 2],
) -> [f32; 4] {
    // make sure it has no impact if near and far plane values are swapped in dispatch params
    let f_min = near.min(far);
    let f_max = near.max(far);

    // a 0 0 0   x
    // 0 b 0 0   y
    // 0 0 c d   z
    // 0 0 e 0   1
    let q = f_max / (f_min - f_max);
    let d = -1.0f32; // for clarity
    let matrix_elem_c = q; // non reversed, non infinite
    let matrix_elem_e = q * f_min; // non reversed, non infinite

    // revert x and y coords
    let aspect = render_size[0] as f32 / render_size[1] as f32;
    let cot_half_fov_y = (0.5 * fov_vertical).cos() / (0.5 * fov_vertical).sin();
    let a = cot_half_fov_y / aspect;
    let b = cot_half_fov_y;

    [d * matrix_elem_c, matrix_elem_e, 1.0 / a, 1.0 / b]
}

/// `ffxSpdSetup` for a rectangle (left, top, width, height) with the mip count left to SPD.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SpdSetup {
    pub dispatch: [u32; 2],
    pub work_group_offset: [u32; 2],
    pub num_work_groups: u32,
    pub mips: u32,
}

pub(crate) fn spd_setup(rect: [u32; 4]) -> SpdSetup {
    // determines the offset of the first tile to downsample based on
    // left (rect[0]) and top (rect[1]) of the subregion.
    let work_group_offset = [rect[0] / 64, rect[1] / 64];

    let end_index_x = (rect[0] + rect[2] - 1) / 64; // rect[0] = left, rect[2] = width
    let end_index_y = (rect[1] + rect[3] - 1) / 64; // rect[1] = top, rect[3] = height

    // we only need to dispatch as many thread groups as tiles we need to downsample
    let dispatch = [
        end_index_x + 1 - work_group_offset[0],
        end_index_y + 1 - work_group_offset[1],
    ];

    // calculate based on rect width and height
    let resolution = rect[2].max(rect[3]);
    let mips = (resolution as f32).log2().floor().clamp(0.0, 12.0) as u32;

    SpdSetup {
        dispatch,
        work_group_offset,
        num_work_groups: dispatch[0] * dispatch[1],
        mips,
    }
}

/// The SDK's SPD mip chain is `maxRenderSize / 2` with every mip. The luma pyramid hands its
/// tiles to the last workgroup through mip 5, whose size this is.
pub(crate) fn spd_mip5_size(max_render_size: [u32; 2]) -> [u32; 2] {
    let half = [max_render_size[0] / 2, max_render_size[1] / 2];
    [(half[0] >> 5).max(1), (half[1] >> 5).max(1)]
}

/// `FsrRcasCon` for FSR 3's sharpness: `sharpenessRemapped = -2 * sharpness + 2` stops, and
/// RCAS's scale is `2^-stops` (1 at full sharpness, 1/4 just above none).
pub(crate) fn rcas_config(sharpness: f32) -> [u32; 4] {
    let sharpness_remapped = (-2.0 * sharpness) + 2.0;
    let sharpness_linear = (-sharpness_remapped).exp2();
    let half = half::f16_bits(sharpness_linear) as u32;
    [sharpness_linear.to_bits(), half | (half << 16), 0, 0]
}

mod half {
    /// The IEEE half-precision bits nearest to `value` (round to nearest even), as
    /// `ffxPackHalf2x16` produces them; RCAS's 32-bit path does not read them, but the SDK
    /// fills them in.
    pub(super) fn f16_bits(value: f32) -> u16 {
        let bits = value.to_bits();
        let sign = ((bits >> 16) & 0x8000) as u16;
        let exponent = ((bits >> 23) & 0xff) as i32;
        let mantissa = bits & 0x007f_ffff;
        if exponent == 0xff {
            return sign | 0x7c00 | if mantissa != 0 { 0x200 } else { 0 };
        }
        let unbiased = exponent - 127;
        if unbiased > 15 {
            return sign | 0x7c00;
        }
        if unbiased >= -14 {
            let half_exponent = (unbiased + 15) as u32;
            let mut half = (half_exponent << 10) | (mantissa >> 13);
            let round = mantissa & 0x1fff;
            if round > 0x1000 || (round == 0x1000 && half & 1 == 1) {
                half += 1;
            }
            return sign | half as u16;
        }
        if unbiased < -25 {
            return sign;
        }
        let full = mantissa | 0x0080_0000;
        let shift = (-14 - unbiased + 13) as u32;
        let mut half = full >> shift;
        let remainder = full & ((1 << shift) - 1);
        let halfway = 1 << (shift - 1);
        if remainder > halfway || (remainder == halfway && half & 1 == 1) {
            half += 1;
        }
        sign | half as u16
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_constants_match_the_shader_layout() {
        assert_eq!(CONSTANTS_SIZE, 208);
        assert_eq!(std::mem::offset_of!(Constants, device_to_view_depth), 48);
        assert_eq!(
            std::mem::offset_of!(Constants, min_disocclusion_accumulation),
            144
        );
        assert_eq!(std::mem::offset_of!(Constants, spd_work_group_offset), 160);
        assert_eq!(std::mem::offset_of!(Constants, rcas_config), 176);
        assert_eq!(std::mem::offset_of!(Constants, spd_mip5_size), 200);
    }

    #[test]
    fn device_depth_maps_to_view_depth_at_both_planes() {
        let [c0, c1, _, _] = device_to_view_depth(0.1, 500.0, 1.0, [1920, 1080]);
        let view = |device: f32| c1 / (device - c0);
        assert!((view(0.0) - 0.1).abs() < 1e-5, "{}", view(0.0));
        assert!((view(1.0) - 500.0).abs() / 500.0 < 1e-4, "{}", view(1.0));
        // A D3D-style [0, 1] projection's depth at 10 m.
        let device = 500.0 / (500.0 - 0.1) * (1.0 - 0.1 / 10.0);
        assert!((view(device) - 10.0).abs() < 1e-3, "{}", view(device));
    }

    #[test]
    fn the_view_factors_undo_the_projection() {
        let fov = 1.2f32;
        let [_, _, x, y] = device_to_view_depth(0.1, 100.0, fov, [1600, 900]);
        assert!((y - (fov * 0.5).tan()).abs() < 1e-6);
        assert!((x - (fov * 0.5).tan() * 1600.0 / 900.0).abs() < 1e-5);
    }

    #[test]
    fn spd_setup_matches_the_sdk() {
        let spd = spd_setup([0, 0, 1920, 1080]);
        assert_eq!(spd.dispatch, [30, 17]);
        assert_eq!(spd.num_work_groups, 510);
        assert_eq!(spd.mips, 10);
        assert_eq!(spd_setup([0, 0, 64, 64]).dispatch, [1, 1]);
        assert_eq!(spd_setup([0, 0, 65, 64]).dispatch, [2, 1]);
        assert_eq!(spd_setup([0, 0, 3840, 2160]).mips, 11);
        assert_eq!(spd_mip5_size([1920, 1080]), [30, 16]);
    }

    #[test]
    fn rcas_sharpness_maps_like_the_sdk() {
        assert_eq!(f32::from_bits(rcas_config(1.0)[0]), 1.0);
        assert_eq!(f32::from_bits(rcas_config(0.5)[0]), 0.5);
        assert_eq!(f32::from_bits(rcas_config(0.0)[0]), 0.25);
        assert_eq!(rcas_config(1.0)[1], 0x3c00_3c00);
        assert_eq!(rcas_config(0.5)[1], 0x3800_3800);
    }

    #[test]
    fn the_jitter_turns_over_and_the_sequence_steps() {
        let base = FrameParams {
            render_size: [1280, 720],
            upscale_size: [1920, 1080],
            jitter: [0.25, -0.125],
            jitter_phases: 18,
            reset: false,
            sharpness: 0.0,
            frame_time_delta_ms: 16.0,
            camera_near: 0.1,
            camera_far: 100.0,
            camera_fov_angle_vertical: 1.0,
            exposure: 1.0,
            pre_exposure: 1.0,
        };
        let mut context = Context::new([1280, 720], [1920, 1080]);
        let plan = context.prepare(&base);
        assert!(plan.first_execution && !plan.odd);
        assert_eq!(context.constants.frame_index, 0.0);
        assert_eq!(context.constants.jitter_sequence_length, 18.0);
        assert_eq!(context.constants.previous_frame_render_size, [0, 0]);
        assert_eq!(context.constants.reset, 1);

        let plan = context.prepare(&FrameParams {
            jitter_phases: 32,
            ..base
        });
        assert!(!plan.first_execution && plan.odd);
        assert_eq!(context.constants.frame_index, 1.0);
        assert_eq!(context.constants.jitter_sequence_length, 19.0);
        assert_eq!(context.constants.previous_frame_jitter, [0.25, -0.125]);
        assert_eq!(context.constants.reset, 0);

        // A reset is a new context.
        let mut fresh = Context::new([1280, 720], [1920, 1080]);
        fresh.prepare(&base);
        context.prepare(&FrameParams {
            reset: true,
            ..base
        });
        assert_eq!(context, fresh);
    }

    #[test]
    fn half_bits_round_to_nearest_even() {
        assert_eq!(half::f16_bits(1.0), 0x3c00);
        assert_eq!(half::f16_bits(0.25), 0x3400);
        assert_eq!(half::f16_bits(65504.0), 0x7bff);
        assert_eq!(half::f16_bits(1e6), 0x7c00);
        assert_eq!(half::f16_bits(-2.0), 0xc000);
        assert_eq!(half::f16_bits(6.0e-8), 0x0001);
    }
}
