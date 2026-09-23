//! The frame generation's per-frame host arithmetic, ported from the SDK's
//! `ffx_frameinterpolation.cpp` (`frameinterpolationCreate`, `ffxFrameInterpolationPrepare`,
//! `ffxFrameInterpolationDispatch`, `setupDeviceDepthToViewSpaceDepthParams`),
//! `ffx_opticalflow.cpp` (`opticalflowCreate` and `dispatch`), `ffx_fsr3.cpp`
//! (`ffxFsr3DispatchFrameGeneration`, which ties the two together) and `ffxSpdSetup`, plus the
//! sizes of the port's buffers.

use bytemuck::{Pod, Zeroable};

/// The optical flow's pyramid levels (`OpticalFlowMaxPyramidLevels`, and the SDK's
/// `advancedAlgorithmIterations`).
pub(crate) const OPTICAL_FLOW_LEVELS: usize = 7;

/// The optical flow's block size (`opticalFlowBlockSize`, always 8).
pub(crate) const OPTICAL_FLOW_BLOCK_SIZE: u32 = 8;

/// The inpainting pyramid's mip slots (the SDK binds 13 UAV mips).
pub(crate) const PYRAMID_MIP_SLOTS: usize = 13;

/// The scene change histograms: 3x3 regions of 256 bins (`GetSCDHistogramTextureWidth`).
pub(crate) const SCD_HISTOGRAM_SIZE: u32 = 256 * 9;

/// Uniform slots in one buffer are this far apart (WebGPU's minimum uniform offset alignment).
pub(crate) const UNIFORM_SLOT: u64 = 256;

/// `FSR3UPSCALER_MAX_QUEUED_FRAMES`'s counterpart for the optical flow: the ping-pong index wraps
/// at this (even) count.
const OPTICAL_FLOW_MAX_QUEUED_FRAMES: u32 = 16;

/// The constant buffer every frame interpolation pass binds at `@group(0) @binding(0)`: the SDK's
/// `cbFI` followed by the port's own values. It matches `FrameInterpolationConstants` in
/// `shaders/frame_generation/fi_common.wgsl`, field for field.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub(crate) struct FrameInterpolationConstants {
    pub render_size: [i32; 2],
    pub display_size: [i32; 2],
    pub display_size_rcp: [f32; 2],
    pub camera_near: f32,
    pub camera_far: f32,
    pub upscaler_target_size: [i32; 2],
    pub mode: i32,
    pub reset: i32,
    pub device_to_view_depth: [f32; 4],
    pub delta_time: f32,
    pub hud_less_attached_factor: i32,
    pub distortion_field_size: [i32; 2],
    pub optical_flow_scale: [f32; 2],
    pub optical_flow_block_size: i32,
    pub dispatch_flags: u32,
    pub max_render_size: [i32; 2],
    pub optical_flow_half_res_mode: i32,
    pub num_instances: i32,
    pub interpolation_rect_base: [i32; 2],
    pub interpolation_rect_size: [i32; 2],
    pub debug_bar_color: [f32; 3],
    pub back_buffer_transfer_function: u32,
    pub min_max_luminance: [f32; 2],
    pub tan_half_fov: f32,
    pub pad1: i32,
    pub jitter: [f32; 2],
    pub motion_vector_scale: [f32; 2],
    pub optical_flow_vector_size: [u32; 2],
    pub optical_flow_field_size: [u32; 2],
    pub ui_composite: u32,
    pub intermediate_steps: f32,
    pub pad2: [u32; 2],
    pub pyramid_mips: [[u32; 4]; PYRAMID_MIP_SLOTS],
}

/// The size of [`FrameInterpolationConstants`], as the shaders declare it.
pub(crate) const FRAME_INTERPOLATION_CONSTANTS_SIZE: u64 =
    std::mem::size_of::<FrameInterpolationConstants>() as u64;

/// The SDK's `cbInpaintingPyramid`, which the two SPD passes bind at `@binding(1)`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub(crate) struct InpaintingPyramidConstants {
    pub mips: u32,
    pub num_work_groups: u32,
    pub work_group_offset: [u32; 2],
}

/// The size of [`InpaintingPyramidConstants`].
pub(crate) const INPAINTING_PYRAMID_CONSTANTS_SIZE: u64 =
    std::mem::size_of::<InpaintingPyramidConstants>() as u64;

/// The constant buffer every optical flow pass binds at `@group(0) @binding(0)`: the SDK's `cbOF`
/// followed by where each level lives in the port's buffers. It matches
/// `OpticalFlowConstants` in `shaders/frame_generation/of_common.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub(crate) struct OpticalFlowConstants {
    pub input_luma_resolution: [i32; 2],
    pub optical_flow_pyramid_level: u32,
    pub optical_flow_pyramid_level_count: u32,
    pub frame_index: u32,
    pub backbuffer_transfer_function: u32,
    /// Two floats, kept as their bits so the struct can be `Eq`.
    pub min_max_luminance: [u32; 2],
    pub luma_levels: [[u32; 4]; OPTICAL_FLOW_LEVELS],
    pub flow_levels: [[u32; 4]; OPTICAL_FLOW_LEVELS],
}

/// The size of [`OpticalFlowConstants`], one uniform slot.
pub(crate) const OPTICAL_FLOW_CONSTANTS_SIZE: u64 =
    std::mem::size_of::<OpticalFlowConstants>() as u64;

/// Where every level and mip of the port's buffers lives, for one display size and maximum
/// render size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Layout {
    pub display_size: [u32; 2],
    pub max_render_size: [u32; 2],
    /// Per luma level: width, height, first word, words per row (four pixels to a word).
    pub luma_levels: [[u32; 4]; OPTICAL_FLOW_LEVELS],
    /// The words of one frame's luma pyramid.
    pub luma_words: u32,
    /// Per optical flow level: width, height, first vector, 0.
    pub flow_levels: [[u32; 4]; OPTICAL_FLOW_LEVELS],
    /// The vectors of one set of levels.
    pub flow_vectors: u32,
    /// The optical flow vector field's allocation (at least the shaders' `GetOpticalFlowSize2`).
    pub optical_flow_field_size: [u32; 2],
    /// Per inpainting pyramid mip: width, height, first texel, 0; zero past the chain.
    pub pyramid_mips: [[u32; 4]; PYRAMID_MIP_SLOTS],
    /// The pyramid's texels, every mip.
    pub pyramid_texels: u32,
}

impl Layout {
    pub fn new(display_size: [u32; 2], max_render_size: [u32; 2]) -> Self {
        // The luma pyramid: `opticalFlowInputTextureSize >> level`.
        let mut luma_levels = [[0; 4]; OPTICAL_FLOW_LEVELS];
        let mut luma_words = 0;
        for (level, info) in luma_levels.iter_mut().enumerate() {
            let size = [display_size[0] >> level, display_size[1] >> level];
            let row = size[0].div_ceil(4);
            *info = [size[0], size[1], luma_words, row];
            luma_words += row * size[1];
        }

        // The vectors: `GetOpticalFlowTextureSize` at level 0, then halved rounding up.
        let mut flow_levels = [[0; 4]; OPTICAL_FLOW_LEVELS];
        let mut flow_vectors = 0;
        let mut size = optical_flow_texture_size(display_size);
        for info in &mut flow_levels {
            *info = [size[0], size[1], flow_vectors, 0];
            flow_vectors += size[0] * size[1];
            size = [size[0].div_ceil(2), size[1].div_ceil(2)];
        }

        // The pyramid: the SDK's R16G16B16A16_FLOAT texture of half the display size, every mip.
        let base = [display_size[0] / 2, display_size[1] / 2];
        let mip_count = if base.contains(&0) {
            0
        } else {
            (base[0].max(base[1]).ilog2() + 1) as usize
        };
        let mut pyramid_mips = [[0; 4]; PYRAMID_MIP_SLOTS];
        let mut pyramid_texels = 0;
        for (mip, info) in pyramid_mips.iter_mut().enumerate().take(mip_count) {
            let size = [(base[0] >> mip).max(1), (base[1] >> mip).max(1)];
            *info = [size[0], size[1], pyramid_texels, 0];
            pyramid_texels += size[0] * size[1];
        }

        Self {
            display_size,
            max_render_size,
            luma_levels,
            luma_words,
            flow_levels,
            flow_vectors,
            // `(1.0 / (1.0 / size)) / 8` can land a little above `size / 8`; one more a side
            // covers it, and the shaders bounds-check against both.
            optical_flow_field_size: [display_size[0] / 8 + 1, display_size[1] / 8 + 1],
            pyramid_mips,
            pyramid_texels,
        }
    }

    /// The optical flow's level 0 (its output): the display size in blocks, rounded up.
    pub fn optical_flow_vector_size(&self) -> [u32; 2] {
        [self.flow_levels[0][0], self.flow_levels[0][1]]
    }

    /// The first word of luma level 1: levels 1 to 6 are zeroed before the pyramid ORs into them.
    pub fn luma_level1_offset(&self) -> u32 {
        self.luma_levels[1][2]
    }
}

/// `GetOpticalFlowTextureSize`: the display size in 8x8 blocks, rounded up.
pub(crate) fn optical_flow_texture_size(display_size: [u32; 2]) -> [u32; 2] {
    [
        display_size[0].div_ceil(OPTICAL_FLOW_BLOCK_SIZE),
        display_size[1].div_ceil(OPTICAL_FLOW_BLOCK_SIZE),
    ]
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

/// The inpainting pyramid's constants for an SPD over `size` (the MV pyramid runs over the
/// render size, the colour pyramid over the display size).
pub(crate) fn inpainting_pyramid_constants(
    size: [u32; 2],
) -> (InpaintingPyramidConstants, SpdSetup) {
    let spd = spd_setup([0, 0, size[0], size[1]]);
    (
        InpaintingPyramidConstants {
            mips: spd.mips,
            num_work_groups: spd.num_work_groups,
            work_group_offset: spd.work_group_offset,
        },
        spd,
    )
}

/// How the frame's colour values are encoded (the SDK's `FfxBackbufferTransferFunction` and
/// `minMaxLuminance`): 0 sRGB, 1 PQ, 2 scRGB.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Transfer {
    pub function: u32,
    pub min_max_luminance: [f32; 2],
}

/// One frame's parameters, already in the SDK's conventions.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FrameParams {
    pub render_size: [u32; 2],
    pub display_size: [u32; 2],
    pub max_render_size: [u32; 2],
    /// The SDK's jitter: render pixels, +y down.
    pub jitter: [f32; 2],
    pub camera_near: f32,
    pub camera_far: f32,
    pub camera_fov_angle_vertical: f32,
    /// The SDK's `frameTimeDelta`, in milliseconds.
    pub frame_time_delta_ms: f32,
    pub reset: bool,
    pub transfer: Transfer,
    pub ui_composite: bool,
    /// The levels the intermediate rounds to, or 0.
    pub intermediate_steps: f32,
}

/// The engine's motion (an NDC delta, current minus previous, +y up) scaled to the SDK's (a UV
/// offset from the current pixel to where it was, +y down), as in the upscaler's port:
/// `previous_uv = uv - motion * (0.5, -0.5)`. The SDK computes the shader's scale as
/// `motionVectorScale / renderSize`; this is that quotient.
pub(crate) const MOTION_VECTOR_SCALE: [f32; 2] = [-0.5, 0.5];

/// The device-depth-to-view-depth factors (`setupDeviceDepthToViewSpaceDepthParams`) for depth
/// that is not inverted and a far plane that is not infinite, with a view-space-to-metres factor
/// of 1: `view = [1] / (device - [0])`, and `[2]`, `[3]` turn NDC into view-space x and y at unit
/// depth.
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
    let view_space_to_meters_factor = 1.0;

    // revert x and y coords
    let aspect = render_size[0] as f32 / render_size[1] as f32;
    let cot_half_fov_y = (0.5 * fov_vertical).cos() / (0.5 * fov_vertical).sin();
    let a = cot_half_fov_y / aspect;
    let b = cot_half_fov_y;

    [
        d * matrix_elem_c,
        matrix_elem_e * view_space_to_meters_factor,
        1.0 / a,
        1.0 / b,
    ]
}

/// The frame interpolation's state between dispatches (`FfxFrameInterpolationContext_Private`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct FrameInterpolationContext {
    dispatch_count: u64,
}

impl FrameInterpolationContext {
    /// The constants for one frame, as `ffxFrameInterpolationPrepare` and
    /// `ffxFrameInterpolationDispatch` set them, and whether the frame resets (the first dispatch,
    /// or a reset asked for; there are no frame IDs to be disjoint).
    pub fn prepare(
        &mut self,
        params: &FrameParams,
        layout: &Layout,
    ) -> (FrameInterpolationConstants, bool) {
        let reset = self.dispatch_count == 0 || params.reset;
        self.dispatch_count += 1;

        let display = [params.display_size[0] as i32, params.display_size[1] as i32];
        let render = [params.render_size[0] as i32, params.render_size[1] as i32];

        // Compute the horizontal FOV for the shader from the vertical one.
        let aspect_ratio = params.render_size[0] as f32 / params.render_size[1] as f32;
        let camera_angle_horizontal =
            ((params.camera_fov_angle_vertical / 2.0).tan() * aspect_ratio).atan() * 2.0;

        let constants = FrameInterpolationConstants {
            render_size: render,
            display_size: display,
            display_size_rcp: [
                1.0 / params.display_size[0] as f32,
                1.0 / params.display_size[1] as f32,
            ],
            camera_near: params.camera_near,
            camera_far: params.camera_far,
            // The interpolation rect is the whole display.
            upscaler_target_size: display,
            mode: 0,
            reset: i32::from(reset),
            device_to_view_depth: device_to_view_depth(
                params.camera_near,
                params.camera_far,
                params.camera_fov_angle_vertical,
                params.render_size,
            ),
            delta_time: params.frame_time_delta_ms,
            // The UI comes as a texture of its own, not as a second back buffer.
            hud_less_attached_factor: 0,
            // No distortion field: the SDK's default 1x1.
            distortion_field_size: [1, 1],
            // ffxFsr3DispatchFrameGeneration's optical flow settings.
            optical_flow_scale: [
                1.0 / params.display_size[0] as f32,
                1.0 / params.display_size[1] as f32,
            ],
            optical_flow_block_size: OPTICAL_FLOW_BLOCK_SIZE as i32,
            dispatch_flags: 0,
            max_render_size: [
                params.max_render_size[0] as i32,
                params.max_render_size[1] as i32,
            ],
            optical_flow_half_res_mode: 0,
            num_instances: 0,
            interpolation_rect_base: [0, 0],
            interpolation_rect_size: display,
            debug_bar_color: [0.0; 3],
            back_buffer_transfer_function: params.transfer.function,
            min_max_luminance: params.transfer.min_max_luminance,
            tan_half_fov: (camera_angle_horizontal * 0.5).tan(),
            pad1: 0,
            jitter: params.jitter,
            motion_vector_scale: MOTION_VECTOR_SCALE,
            optical_flow_vector_size: layout.optical_flow_vector_size(),
            optical_flow_field_size: layout.optical_flow_field_size,
            ui_composite: u32::from(params.ui_composite),
            intermediate_steps: params.intermediate_steps,
            pad2: [0; 2],
            pyramid_mips: layout.pyramid_mips,
        };
        (constants, reset)
    }
}

/// What one frame's optical flow dispatches need besides the constants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OpticalFlowPlan {
    /// The SDK's `isOddFrame`, which picks the ping-pong resources.
    pub odd: bool,
    /// The context's first frame or a reset: clear the scene change state and the luma.
    pub reset_accumulation: bool,
}

/// The optical flow's state between dispatches (`FfxOpticalflowContext_Private`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OpticalFlowContext {
    first_execution: bool,
    resource_frame_index: u32,
    frame_index: u32,
}

impl Default for OpticalFlowContext {
    fn default() -> Self {
        Self {
            first_execution: true,
            resource_frame_index: 0,
            frame_index: 0,
        }
    }
}

impl OpticalFlowContext {
    /// The constants for one frame, one per pyramid level (the passes before the level loop use
    /// level 0's), as the SDK's `dispatch` stages them.
    pub fn prepare(
        &mut self,
        params: &FrameParams,
        layout: &Layout,
    ) -> ([OpticalFlowConstants; OPTICAL_FLOW_LEVELS], OpticalFlowPlan) {
        let reset_accumulation = params.reset || self.first_execution;
        self.first_execution = false;

        if reset_accumulation {
            self.frame_index = 0;
        } else {
            self.frame_index += 1;
        }

        let odd = self.resource_frame_index & 1 != 0;
        self.resource_frame_index =
            (self.resource_frame_index + 1) % OPTICAL_FLOW_MAX_QUEUED_FRAMES;

        let base = OpticalFlowConstants {
            input_luma_resolution: [params.display_size[0] as i32, params.display_size[1] as i32],
            optical_flow_pyramid_level: 0,
            optical_flow_pyramid_level_count: OPTICAL_FLOW_LEVELS as u32,
            frame_index: self.frame_index,
            backbuffer_transfer_function: params.transfer.function,
            min_max_luminance: params.transfer.min_max_luminance.map(f32::to_bits),
            luma_levels: layout.luma_levels,
            flow_levels: layout.flow_levels,
        };
        let constants = std::array::from_fn(|level| OpticalFlowConstants {
            optical_flow_pyramid_level: level as u32,
            ..base
        });
        (
            constants,
            OpticalFlowPlan {
                odd,
                reset_accumulation,
            },
        )
    }
}

/// Which of the two sets of optical flow levels is `A` (the search's output, read by the filter)
/// at `level`: the SDK's `(isOddFrame != isOddLevel) ? OPTICAL_FLOW_2 : OPTICAL_FLOW_1`. `B` is
/// the other.
pub(crate) fn flow_set_a(odd_frame: bool, level: usize) -> usize {
    usize::from(odd_frame != (level & 1 != 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_constants_match_the_shader_layout() {
        assert_eq!(FRAME_INTERPOLATION_CONSTANTS_SIZE, 416);
        assert_eq!(
            std::mem::offset_of!(FrameInterpolationConstants, device_to_view_depth),
            48
        );
        assert_eq!(
            std::mem::offset_of!(FrameInterpolationConstants, debug_bar_color),
            128
        );
        assert_eq!(
            std::mem::offset_of!(FrameInterpolationConstants, back_buffer_transfer_function),
            140
        );
        assert_eq!(
            std::mem::offset_of!(FrameInterpolationConstants, jitter),
            160
        );
        assert_eq!(
            std::mem::offset_of!(FrameInterpolationConstants, optical_flow_vector_size),
            176
        );
        assert_eq!(
            std::mem::offset_of!(FrameInterpolationConstants, pyramid_mips),
            208
        );
        assert_eq!(OPTICAL_FLOW_CONSTANTS_SIZE, UNIFORM_SLOT);
        assert_eq!(std::mem::offset_of!(OpticalFlowConstants, luma_levels), 32);
        assert_eq!(std::mem::offset_of!(OpticalFlowConstants, flow_levels), 144);
        assert_eq!(INPAINTING_PYRAMID_CONSTANTS_SIZE, 16);
    }

    #[test]
    fn the_layout_matches_the_sdks_surfaces() {
        let layout = Layout::new([1920, 1080], [1280, 720]);
        // OpticalFlowInput1 and its levels: displaySize >> level.
        assert_eq!(layout.luma_levels[0], [1920, 1080, 0, 480]);
        assert_eq!(layout.luma_levels[1], [960, 540, 480 * 1080, 240]);
        assert_eq!(layout.luma_levels[6][..2], [30, 16]);
        // OpticalFlow1 and its levels: (display + 7) / 8, then halved rounding up.
        assert_eq!(layout.flow_levels[0], [240, 135, 0, 0]);
        assert_eq!(layout.flow_levels[1][..2], [120, 68]);
        assert_eq!(layout.flow_levels[6][..2], [4, 3]);
        // FI_InpaintingPyramid: display / 2 with every mip (960x540 has ten).
        assert_eq!(layout.pyramid_mips[0], [960, 540, 0, 0]);
        assert_eq!(layout.pyramid_mips[9][..2], [1, 1]);
        assert_eq!(layout.pyramid_mips[10], [0; 4]);
        assert_eq!(spd_setup([0, 0, 1920, 1080]).mips, 10);
        // The optical flow field covers the shaders' GetOpticalFlowSize2.
        for size in [[1920u32, 1080u32], [3840, 2160], [1000, 562], [7, 9]] {
            let layout = Layout::new(size, size);
            for axis in 0..2 {
                let scale = 1.0 / size[axis] as f32;
                let shader = ((1.0 / scale) / 8.0) as u32;
                assert!(shader < layout.optical_flow_field_size[axis], "{size:?}");
            }
        }
    }

    #[test]
    fn the_flow_sets_alternate_by_level_and_frame() {
        // Even frame: level 6 (even) searches into set 1 (index 0), level 5 into set 2.
        assert_eq!(flow_set_a(false, 6), 0);
        assert_eq!(flow_set_a(false, 5), 1);
        assert_eq!(flow_set_a(true, 6), 1);
        // The scale at level L writes B's level L - 1, which is level L - 1's A.
        for odd in [false, true] {
            for level in 1..OPTICAL_FLOW_LEVELS {
                assert_eq!(1 - flow_set_a(odd, level), flow_set_a(odd, level - 1));
            }
        }
    }

    #[test]
    fn device_depth_maps_to_view_depth_at_both_planes() {
        let [c0, c1, _, _] = device_to_view_depth(0.1, 500.0, 1.0, [1920, 1080]);
        let view = |device: f32| c1 / (device - c0);
        assert!((view(0.0) - 0.1).abs() < 1e-5, "{}", view(0.0));
        assert!((view(1.0) - 500.0).abs() / 500.0 < 1e-4, "{}", view(1.0));
    }

    #[test]
    fn contexts_reset_on_the_first_frame_and_when_asked() {
        let layout = Layout::new([640, 360], [640, 360]);
        let params = FrameParams {
            render_size: [640, 360],
            display_size: [640, 360],
            max_render_size: [640, 360],
            jitter: [0.0; 2],
            camera_near: 0.1,
            camera_far: 100.0,
            camera_fov_angle_vertical: 1.0,
            frame_time_delta_ms: 16.0,
            reset: false,
            transfer: Transfer {
                function: 0,
                min_max_luminance: [0.0, 1.0],
            },
            ui_composite: false,
            intermediate_steps: 0.0,
        };
        let mut fi = FrameInterpolationContext::default();
        assert!(fi.prepare(&params, &layout).1);
        assert!(!fi.prepare(&params, &layout).1);
        let reset = FrameParams {
            reset: true,
            ..params
        };
        assert!(fi.prepare(&reset, &layout).1);

        let mut of = OpticalFlowContext::default();
        let (constants, plan) = of.prepare(&params, &layout);
        assert!(plan.reset_accumulation && !plan.odd);
        assert_eq!(constants[0].frame_index, 0);
        assert_eq!(constants[3].optical_flow_pyramid_level, 3);
        let (constants, plan) = of.prepare(&params, &layout);
        assert!(!plan.reset_accumulation && plan.odd);
        assert_eq!(constants[0].frame_index, 1);
        let (constants, plan) = of.prepare(&reset, &layout);
        assert!(plan.reset_accumulation && !plan.odd);
        assert_eq!(constants[0].frame_index, 0);
    }
}
