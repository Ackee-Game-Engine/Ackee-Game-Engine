/*
 * ackee_ngx: Ackee's C interface over NVIDIA NGX (DLSS Super Resolution, DLAA, Ray
 * Reconstruction and Frame Generation).
 *
 * ackee_ngx.dll is built from crates/ackee_ngx when the DLSS SDK is present and is loaded at
 * run time by ackee_upscale (crates/ackee_upscale/src/dlss/). This header is Ackee's own; the
 * shim's implementation (src/shim.cpp) includes NVIDIA's SDK headers from the SDK directory at
 * build time, and nothing of NVIDIA's is in the repository.
 *
 * Conventions:
 *
 *  - Every function that can fail returns an AckeeNgxStatus and, when `err` is not null, writes
 *    a NUL-terminated reason of at most `err_len` bytes (UTF-8) into it.
 *  - Contexts and features are opaque pointers owned by the caller until they are passed to the
 *    matching destroy or release function.
 *  - D3D12 objects are passed as their COM pointers (ID3D12Device*, ID3D12CommandQueue*,
 *    ID3D12Resource*). The shim takes its own references where it keeps them.
 *  - Vulkan dispatchable handles (VkInstance, VkPhysicalDevice, VkDevice, VkCommandBuffer) are
 *    passed as pointers and non-dispatchable ones (VkImage, VkImageView) as uint64_t.
 *  - A context is single-threaded: NGX is not thread safe, so calls on one context (and its
 *    features) must not overlap.
 *
 * Interface version 6. Version 1 had DLSS Super Resolution and DLAA; version 2 adds DLSS Ray
 * Reconstruction (NGX's "DLSSD" feature, nvngx_dlssd.dll); version 3 adds DLSS Frame Generation
 * (NGX's "DLSSG" feature, nvngx_dlssg.dll); version 4 adds ackee_ngx_set_project_id, so each
 * game identifies itself to NGX; version 5 adds Super Resolution render presets (the model:
 * Transformer or CNN) and NGX's DLSS memory statistic; version 6 adds D3D12 evaluations recorded
 * into a command list the caller gives, as the Vulkan ones always were. Each version changes
 * nothing of the ones before it, so a caller written for an earlier version works unchanged
 * against a later DLL. A caller that wants Ray Reconstruction checks ackee_ngx_version() >= 2,
 * one that wants Frame Generation checks ackee_ngx_version() >= 3, one that names its project
 * checks ackee_ngx_version() >= 4, one that chooses a preset checks ackee_ngx_version() >= 5,
 * and one that records D3D12 evaluations into its own command lists checks
 * ackee_ngx_version() >= 6, before looking the newer functions up. ackee_ngx_version()
 * returns 0 when the DLL was built without the SDK, in which case every other function returns
 * ACKEE_NGX_UNAVAILABLE.
 */

#ifndef ACKEE_NGX_H
#define ACKEE_NGX_H

#include <stddef.h>
#include <stdint.h>
#include <wchar.h>

#ifdef __cplusplus
extern "C" {
#endif

/* The interface version this header describes. */
#define ACKEE_NGX_INTERFACE_VERSION 6u

/* What a call returned. */
typedef int32_t AckeeNgxStatus;
/* The call succeeded. */
#define ACKEE_NGX_OK 0
/* DLSS cannot run here: no SDK in the build, no NVIDIA GPU, an old driver, a missing
 * nvngx_dlss.dll, or a feature NGX denies. The reason says which. */
#define ACKEE_NGX_UNAVAILABLE 1
/* The call was valid and failed. */
#define ACKEE_NGX_FAILED 2
/* An argument was null or out of range. */
#define ACKEE_NGX_INVALID 3

/* The quality modes, numbered like ackee_upscale::Quality::index. */
#define ACKEE_NGX_QUALITY_NATIVE 0            /* DLAA: render size = output size */
#define ACKEE_NGX_QUALITY_QUALITY 1           /* NGX MaxQuality */
#define ACKEE_NGX_QUALITY_BALANCED 2          /* NGX Balanced */
#define ACKEE_NGX_QUALITY_PERFORMANCE 3       /* NGX MaxPerf */
#define ACKEE_NGX_QUALITY_ULTRA_PERFORMANCE 4 /* NGX UltraPerformance */

/* Feature creation flags (AckeeNgxDlssCreate::flags). */
#define ACKEE_NGX_FLAG_HDR (1u << 0)            /* colour is linear HDR */
#define ACKEE_NGX_FLAG_DEPTH_INVERTED (1u << 1) /* depth is 1 at the near plane */
#define ACKEE_NGX_FLAG_MV_LOW_RES (1u << 2)     /* motion is at the render size */
#define ACKEE_NGX_FLAG_MV_JITTERED (1u << 3)    /* motion includes the jitter */
#define ACKEE_NGX_FLAG_AUTO_EXPOSURE (1u << 4)  /* DLSS computes the exposure itself */

/* What NGX says about a quality mode at an output size (ackee_ngx_optimal_settings). */
typedef struct AckeeNgxOptimalSettings {
    /* The render size NGX recommends; 0 x 0 when the mode is not offered. */
    uint32_t render_width;
    uint32_t render_height;
    /* The inclusive range of render sizes an evaluation may use (dynamic resolution). */
    uint32_t min_width;
    uint32_t min_height;
    uint32_t max_width;
    uint32_t max_height;
} AckeeNgxOptimalSettings;

/* A DLSS feature to create. */
typedef struct AckeeNgxDlssCreate {
    /* The largest render size evaluations will use. */
    uint32_t render_width;
    uint32_t render_height;
    /* The output size. */
    uint32_t output_width;
    uint32_t output_height;
    /* One of ACKEE_NGX_QUALITY_*. */
    int32_t quality;
    /* ACKEE_NGX_FLAG_* bits. */
    uint32_t flags;
} AckeeNgxDlssCreate;

/* The per-frame values an evaluation takes besides its images. */
typedef struct AckeeNgxDlssFrame {
    /* The projection's jitter in render pixels, in NGX's convention (+y down). */
    float jitter_x;
    float jitter_y;
    /* Multipliers taking the motion texture's values to render pixels pointing from the current
     * pixel to where it was in the previous frame. */
    float motion_scale_x;
    float motion_scale_y;
    /* The valid rectangle of the inputs, from the top left. */
    uint32_t render_width;
    uint32_t render_height;
    /* Non-zero throws the history away. */
    int32_t reset;
    /* Milliseconds since the previous frame. */
    float frame_time_ms;
    /* A pre-exposure the colour was multiplied by (1 when none). */
    float pre_exposure;
} AckeeNgxDlssFrame;

/* The shim's interface version: ACKEE_NGX_INTERFACE_VERSION with the SDK, 0 without. */
uint32_t ackee_ngx_version(void);

/* Interface 4: the GUID-like project id (8-4-4-4-12 hexadecimal digits, as NGX's
 * NVSDK_NGX_*_Init_with_ProjectID wants) NGX is initialised with from now on, for the CUSTOM
 * engine type. NVIDIA's driver keys its per-application settings on it, so each game passes its
 * own; until one does, the shim uses Ackee's. A device NGX is already initialised on keeps the
 * id it was initialised with. ACKEE_NGX_INVALID when `project_id` is not such an id. */
AckeeNgxStatus ackee_ngx_set_project_id(const char *project_id, char *err, size_t err_len);

/* The optimal render size for `quality` at an output size, from the context's NGX. */
AckeeNgxStatus ackee_ngx_optimal_settings(void *context, uint32_t output_width,
                                          uint32_t output_height, int32_t quality,
                                          AckeeNgxOptimalSettings *out, char *err,
                                          size_t err_len);

/* ---- D3D12 ------------------------------------------------------------------------------ */

/* Initialises NGX on a D3D12 device and checks DLSS is available. `queue` is the direct queue
 * evaluations execute on: D3D12 evaluations record into command lists the shim owns and
 * execute them on this queue, in submission order with the caller's own work. `data_path` is a
 * writable directory for NGX's logs; `engine_version` names the engine's version. */
AckeeNgxStatus ackee_ngx_d3d12_create_context(void *device, void *queue,
                                              const wchar_t *data_path,
                                              const char *engine_version, void **out_context,
                                              char *err, size_t err_len);

/* Creates a DLSS feature, executing the creation on the context's queue and waiting for it. */
AckeeNgxStatus ackee_ngx_d3d12_create_dlss(void *context, const AckeeNgxDlssCreate *desc,
                                           void **out_feature, char *err, size_t err_len);

/* Records one evaluation into a command list the shim owns and executes it on the context's
 * queue. The inputs must be in D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE and the output
 * in D3D12_RESOURCE_STATE_UNORDERED_ACCESS; they are in the same states afterwards.
 * `exposure` (a 1x1 texture) may be null. */
AckeeNgxStatus ackee_ngx_d3d12_evaluate_dlss(void *context, void *feature, void *colour,
                                             void *depth, void *motion, void *exposure,
                                             void *output, const AckeeNgxDlssFrame *frame,
                                             char *err, size_t err_len);

/* Waits for the context's queue work and releases a feature. */
void ackee_ngx_d3d12_release_dlss(void *context, void *feature);

/* Waits for the context's queue work, releases the context and, with the last context on its
 * device, shuts NGX down on that device. */
void ackee_ngx_d3d12_destroy_context(void *context);

/* ---- Vulkan ----------------------------------------------------------------------------- */

/* One Vulkan image as NGX sees it. */
typedef struct AckeeNgxVkImage {
    uint64_t image_view; /* VkImageView of mip 0, layer 0 */
    uint64_t image;      /* VkImage */
    uint32_t format;     /* VkFormat */
    uint32_t width;
    uint32_t height;
    /* Non-zero when the image was created with VK_IMAGE_USAGE_STORAGE_BIT. */
    uint32_t read_write;
} AckeeNgxVkImage;

/* The instance extensions NGX needs, as NUL-separated names followed by one more NUL, written
 * into `out` when it is large enough. `needed` receives the size required. */
AckeeNgxStatus ackee_ngx_vulkan_instance_extensions(char *out, size_t out_len, size_t *needed,
                                                    char *err, size_t err_len);

/* The device extensions NGX needs on a physical device, in the same form. */
AckeeNgxStatus ackee_ngx_vulkan_device_extensions(void *instance, void *physical_device,
                                                  char *out, size_t out_len, size_t *needed,
                                                  char *err, size_t err_len);

/* Initialises NGX on a Vulkan device, which must have been created with the extensions above,
 * and checks DLSS is available. `get_instance_proc_addr` and `get_device_proc_addr` are the
 * application's vkGetInstanceProcAddr and vkGetDeviceProcAddr. */
AckeeNgxStatus ackee_ngx_vulkan_create_context(void *instance, void *physical_device,
                                               void *device, void *get_instance_proc_addr,
                                               void *get_device_proc_addr,
                                               const wchar_t *data_path,
                                               const char *engine_version,
                                               void **out_context, char *err, size_t err_len);

/* Records a DLSS feature's creation into `command_buffer`, which the caller submits. */
AckeeNgxStatus ackee_ngx_vulkan_create_dlss(void *context, void *command_buffer,
                                            const AckeeNgxDlssCreate *desc, void **out_feature,
                                            char *err, size_t err_len);

/* Records one evaluation into `command_buffer`. The inputs must be in
 * VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL and the output in VK_IMAGE_LAYOUT_GENERAL; they are
 * in the same layouts afterwards. `exposure` may be null. */
AckeeNgxStatus ackee_ngx_vulkan_evaluate_dlss(void *context, void *command_buffer,
                                              void *feature, const AckeeNgxVkImage *colour,
                                              const AckeeNgxVkImage *depth,
                                              const AckeeNgxVkImage *motion,
                                              const AckeeNgxVkImage *exposure,
                                              const AckeeNgxVkImage *output,
                                              const AckeeNgxDlssFrame *frame, char *err,
                                              size_t err_len);

/* Releases a feature. The caller makes sure no command buffer using it is still in flight. */
void ackee_ngx_vulkan_release_dlss(void *context, void *feature);

/* Releases the context and, with the last context on its device, shuts NGX down on that
 * device. The caller makes sure the device is idle. */
void ackee_ngx_vulkan_destroy_context(void *context);

/* ---- Ray Reconstruction (interface version 2) --------------------------------------------
 *
 * DLSS Ray Reconstruction denoises and upscales in one pass: it takes the noisy lit colour and
 * replaces both the ray-traced effects' denoiser and the upscaler. It runs on the same contexts
 * as DLSS Super Resolution (a context is created by ackee_ngx_d3d12_create_context or
 * ackee_ngx_vulkan_create_context as before) and its features are released with
 * ackee_ngx_d3d12_release_dlss and ackee_ngx_vulkan_release_dlss, which release any feature.
 * The Vulkan extension lists above include what Ray Reconstruction needs from version 2 on
 * (and what Frame Generation needs from version 3 on).
 *
 * Ray Reconstruction does not support dynamic resolution, exposure or sharpening: a feature is
 * evaluated at the render size it was created at, and AckeeNgxDlssFrame::pre_exposure is the
 * only exposure it takes. */

/* A Ray Reconstruction feature to create. */
typedef struct AckeeNgxRrCreate {
    /* The render size every evaluation uses. */
    uint32_t render_width;
    uint32_t render_height;
    /* The output size. */
    uint32_t output_width;
    uint32_t output_height;
    /* One of ACKEE_NGX_QUALITY_*. */
    int32_t quality;
    /* ACKEE_NGX_FLAG_* bits (AUTO_EXPOSURE is ignored). */
    uint32_t flags;
    /* Non-zero: the roughness is in the normals' fourth channel and `roughness` is not given.
     * Zero: it is the first channel of a texture of its own. */
    uint32_t roughness_packed;
    /* Non-zero: depth is device depth (0 near, 1 far unless DEPTH_INVERTED). Zero: it is linear
     * view-space depth. */
    uint32_t hardware_depth;
    /* NGX's Ray Reconstruction render preset for the quality mode
     * (NVSDK_NGX_RayReconstruction_Hint_Render_Preset); 0 is NGX's default, which NVIDIA
     * recommends. */
    uint32_t preset;
} AckeeNgxRrCreate;

/* The per-frame values a Ray Reconstruction evaluation takes besides its images. */
typedef struct AckeeNgxRrFrame {
    /* As for DLSS Super Resolution. */
    AckeeNgxDlssFrame base;
    /* The camera's world-to-view and (unjittered) view-to-clip matrices in NGX's convention:
     * row-major with the vector on the left (v' = v * M) -- which is the memory layout of a
     * column-major matrix that multiplies column vectors (M * v), such as glam's
     * Mat4::to_cols_array(). Needed with a specular hit distance; ignored when `has_matrices`
     * is zero. */
    float world_to_view[16];
    float view_to_clip[16];
    int32_t has_matrices;
} AckeeNgxRrFrame;

/* The images of a D3D12 Ray Reconstruction evaluation, as ID3D12Resource pointers, all at the
 * render size except `output`. Every input must be in
 * D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE and the output in
 * D3D12_RESOURCE_STATE_UNORDERED_ACCESS; they are in the same states afterwards. */
typedef struct AckeeNgxD3d12RrImages {
    void *colour;          /* noisy linear HDR colour */
    void *depth;           /* device or linear depth, as the feature was created */
    void *motion;          /* motion vectors, as for DLSS Super Resolution */
    void *output;          /* the output size, written */
    void *diffuse_albedo;  /* linear diffuse albedo (not sRGB) */
    void *specular_albedo; /* view-dependent specular albedo (NVIDIA's EnvBRDFApprox2) */
    void *normals;         /* world-space unit shading normals (w: roughness when packed) */
    void *roughness;       /* linear roughness in r; null when packed */
    void *specular_hit_distance; /* world-space reflection ray length; may be null */
    void *specular_motion;       /* motion vectors of reflected geometry; may be null */
} AckeeNgxD3d12RrImages;

/* The images of a Vulkan Ray Reconstruction evaluation, as for D3D12. Every input must be in
 * VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL and the output in VK_IMAGE_LAYOUT_GENERAL. */
typedef struct AckeeNgxVkRrImages {
    const AckeeNgxVkImage *colour;
    const AckeeNgxVkImage *depth;
    const AckeeNgxVkImage *motion;
    const AckeeNgxVkImage *output;
    const AckeeNgxVkImage *diffuse_albedo;
    const AckeeNgxVkImage *specular_albedo;
    const AckeeNgxVkImage *normals;
    const AckeeNgxVkImage *roughness;             /* null when packed */
    const AckeeNgxVkImage *specular_hit_distance; /* may be null */
    const AckeeNgxVkImage *specular_motion;       /* may be null */
} AckeeNgxVkRrImages;

/* ACKEE_NGX_OK when Ray Reconstruction can run on the context's device; otherwise
 * ACKEE_NGX_UNAVAILABLE with the reason (a GPU without it, an old driver, or no
 * nvngx_dlssd.dll beside ackee_ngx.dll or the executable). */
AckeeNgxStatus ackee_ngx_rr_available(void *context, char *err, size_t err_len);

/* Ray Reconstruction's optimal render size for `quality` at an output size. The minimum and
 * maximum equal the optimal size, as Ray Reconstruction has no dynamic resolution. */
AckeeNgxStatus ackee_ngx_rr_optimal_settings(void *context, uint32_t output_width,
                                             uint32_t output_height, int32_t quality,
                                             AckeeNgxOptimalSettings *out, char *err,
                                             size_t err_len);

/* Creates a Ray Reconstruction feature on a D3D12 context, executing the creation on the
 * context's queue and waiting for it. */
AckeeNgxStatus ackee_ngx_d3d12_create_rr(void *context, const AckeeNgxRrCreate *desc,
                                         void **out_feature, char *err, size_t err_len);

/* Records one Ray Reconstruction evaluation into a command list the shim owns and executes it
 * on the context's queue, as ackee_ngx_d3d12_evaluate_dlss does. */
AckeeNgxStatus ackee_ngx_d3d12_evaluate_rr(void *context, void *feature,
                                           const AckeeNgxD3d12RrImages *images,
                                           const AckeeNgxRrFrame *frame, char *err,
                                           size_t err_len);

/* Records a Ray Reconstruction feature's creation into `command_buffer`, which the caller
 * submits. */
AckeeNgxStatus ackee_ngx_vulkan_create_rr(void *context, void *command_buffer,
                                          const AckeeNgxRrCreate *desc, void **out_feature,
                                          char *err, size_t err_len);

/* Records one Ray Reconstruction evaluation into `command_buffer`. */
AckeeNgxStatus ackee_ngx_vulkan_evaluate_rr(void *context, void *command_buffer, void *feature,
                                            const AckeeNgxVkRrImages *images,
                                            const AckeeNgxRrFrame *frame, char *err,
                                            size_t err_len);

/* ---- Frame Generation (interface version 3) ----------------------------------------------
 *
 * DLSS Frame Generation generates one frame halfway between the previous evaluation's
 * backbuffer and this one's, from the two colour frames, this frame's depth and motion, and the
 * camera. It runs on the same contexts as Super Resolution; the Vulkan extension lists above
 * include what it needs from version 3 on. Exactly one frame is generated per evaluation (NGX's
 * multi-frame generation is not exposed).
 *
 * NGX's DLSSG does not present or pace anything: the caller presents the generated frame and
 * then the real one. It needs no Reflex markers or present callbacks. NVIDIA does require
 * Windows 10 20H1 or later and hardware-accelerated GPU scheduling (HAGS), which
 * ackee_ngx_fg_available checks.
 *
 * A feature keeps its own NGX parameter map, so its features are released with
 * ackee_ngx_d3d12_release_fg and ackee_ngx_vulkan_release_fg, not the DLSS release functions. */

/* A Frame Generation feature to create. */
typedef struct AckeeNgxFgCreate {
    /* The backbuffer's size: the colour in and the generated frame out. */
    uint32_t output_width;
    uint32_t output_height;
    /* The depth and motion textures' size (the largest render size). */
    uint32_t render_width;
    uint32_t render_height;
    /* The backbuffer's and output's format: a DXGI_FORMAT on D3D12, a VkFormat on Vulkan. */
    uint32_t backbuffer_format;
    /* Non-zero when the render size may change from frame to frame inside the depth and motion
     * textures (dynamic resolution). */
    uint32_t dynamic_resolution;
} AckeeNgxFgCreate;

/* The per-frame values a Frame Generation evaluation takes besides its images. Matrices are in
 * NGX's convention: row-major with the vector on the left (v' = v * M) -- the memory layout of a
 * column-major matrix that multiplies column vectors (M * v), such as glam's
 * Mat4::to_cols_array(). None of them contains the jitter. */
typedef struct AckeeNgxFgFrame {
    /* This frame's clip space to the previous frame's, and back. */
    float clip_to_prev_clip[16];
    float prev_clip_to_clip[16];
    /* This frame's view space to clip space, and back. */
    float view_to_clip[16];
    float clip_to_view[16];
    /* The camera in world space: its position and its unit up, right and forward axes. */
    float camera_position[3];
    float camera_up[3];
    float camera_right[3];
    float camera_forward[3];
    /* The near and far plane distances, the vertical field of view in radians and the aspect
     * ratio (width over height). */
    float near_plane;
    float far_plane;
    float vertical_fov;
    float aspect_ratio;
    /* The projection's jitter in render pixels, as for Super Resolution. */
    float jitter_x;
    float jitter_y;
    /* Multipliers taking the motion texture's values to render pixels pointing from the current
     * pixel to where it was in the previous frame, as for Super Resolution. */
    float motion_scale_x;
    float motion_scale_y;
    /* The valid rectangle of the depth and motion, from the top left. */
    uint32_t render_width;
    uint32_t render_height;
    /* Non-zero throws the history away; the generated frame is then a copy of the backbuffer. */
    int32_t reset;
    /* Non-zero when depth is 1 at the near plane. */
    int32_t depth_inverted;
    /* Non-zero when the colour is HDR10 (PQ-encoded) for an HDR display. */
    int32_t colour_hdr;
    /* Non-zero while the application is not rendering game frames (a menu, a video). */
    int32_t not_rendering_game_frames;
    /* Non-zero for an orthographic projection. */
    int32_t orthographic;
} AckeeNgxFgFrame;

/* The images of a D3D12 Frame Generation evaluation, as ID3D12Resource pointers. The inputs
 * must be in D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE and the output in
 * D3D12_RESOURCE_STATE_UNORDERED_ACCESS; they are in the same states afterwards. */
typedef struct AckeeNgxD3d12FgImages {
    void *backbuffer; /* this frame's final colour, the output size */
    void *depth;      /* device depth, the render size (or a pool around it) */
    void *motion;     /* motion vectors, as for Super Resolution */
    void *output;     /* the generated frame, written; the backbuffer's size and format */
    void *hudless;    /* the backbuffer without its UI; may be null */
    void *ui;         /* the UI, premultiplied RGBA; may be null */
} AckeeNgxD3d12FgImages;

/* The images of a Vulkan Frame Generation evaluation, as for D3D12. Every input must be in
 * VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL and the output in VK_IMAGE_LAYOUT_GENERAL. */
typedef struct AckeeNgxVkFgImages {
    const AckeeNgxVkImage *backbuffer;
    const AckeeNgxVkImage *depth;
    const AckeeNgxVkImage *motion;
    const AckeeNgxVkImage *output;
    const AckeeNgxVkImage *hudless; /* may be null */
    const AckeeNgxVkImage *ui;      /* may be null */
} AckeeNgxVkFgImages;

/* ACKEE_NGX_OK when Frame Generation can run on the context's device; otherwise
 * ACKEE_NGX_UNAVAILABLE with the reason: hardware-accelerated GPU scheduling off or not
 * supported, a GPU without Frame Generation (it needs an RTX 40 series or later), an old driver
 * or OS, or no nvngx_dlssg.dll beside ackee_ngx.dll or the executable. `adapter_luid` is the
 * adapter's 8-byte LUID for the scheduling check; on D3D12 it may be null (the device's is
 * used), and on Vulkan a null LUID skips that check. */
AckeeNgxStatus ackee_ngx_fg_available(void *context, const uint8_t *adapter_luid, char *err,
                                      size_t err_len);

/* Creates a Frame Generation feature on a D3D12 context, executing the creation on the
 * context's queue and waiting for it. */
AckeeNgxStatus ackee_ngx_d3d12_create_fg(void *context, const AckeeNgxFgCreate *desc,
                                         void **out_feature, char *err, size_t err_len);

/* Records one Frame Generation evaluation into a command list the shim owns and executes it on
 * the context's queue, as ackee_ngx_d3d12_evaluate_dlss does. */
AckeeNgxStatus ackee_ngx_d3d12_evaluate_fg(void *context, void *feature,
                                           const AckeeNgxD3d12FgImages *images,
                                           const AckeeNgxFgFrame *frame, char *err,
                                           size_t err_len);

/* Waits for the context's queue work and releases a Frame Generation feature. */
void ackee_ngx_d3d12_release_fg(void *context, void *feature);

/* Records a Frame Generation feature's creation into `command_buffer`, which the caller
 * submits. */
AckeeNgxStatus ackee_ngx_vulkan_create_fg(void *context, void *command_buffer,
                                          const AckeeNgxFgCreate *desc, void **out_feature,
                                          char *err, size_t err_len);

/* Records one Frame Generation evaluation into `command_buffer`. */
AckeeNgxStatus ackee_ngx_vulkan_evaluate_fg(void *context, void *command_buffer, void *feature,
                                            const AckeeNgxVkFgImages *images,
                                            const AckeeNgxFgFrame *frame, char *err,
                                            size_t err_len);

/* Releases a Frame Generation feature. The caller makes sure no command buffer using it is
 * still in flight. */
void ackee_ngx_vulkan_release_fg(void *context, void *feature);

/* ---- Super Resolution presets (interface version 5) --------------------------------------
 *
 * NGX's Super Resolution render presets choose the network a feature runs, per quality mode. A
 * preset is a hint read when the feature is created, so choosing another means creating the
 * feature again. The values are NVSDK_NGX_DLSS_Hint_Render_Preset's in the SDK this shim is
 * built against (310.6 and later), where presets A to D are gone:
 *
 *   E, F  the CNN model, both marked deprecated by NVIDIA; F is meant for DLAA and Ultra
 *         Performance, E for the other modes
 *   J, K  the Transformer model; K is NGX's default for DLAA, Quality and Balanced
 *   L, M  the second-generation Transformer model; L is NGX's default for Ultra Performance
 *         and M for Performance
 *
 * 0 is NGX's default for the mode, which NVIDIA may change with a new DLSS library. NGX has no
 * query for the preset a feature was created with: a preset the loaded library does not know,
 * or one a driver-side override replaces, is not an error, and the feature quietly runs another
 * model. ackee_ngx_dlss_vram is what can tell the models apart afterwards: the CNN model
 * allocates about two thirds of what the Transformer model does at the same sizes. */

#define ACKEE_NGX_PRESET_DEFAULT 0u
#define ACKEE_NGX_PRESET_E 5u
#define ACKEE_NGX_PRESET_F 6u
#define ACKEE_NGX_PRESET_J 10u
#define ACKEE_NGX_PRESET_K 11u
#define ACKEE_NGX_PRESET_L 12u
#define ACKEE_NGX_PRESET_M 13u

/* ackee_ngx_d3d12_create_dlss with the Super Resolution render preset for desc->quality set to
 * `preset` (one of ACKEE_NGX_PRESET_*, or another NVSDK_NGX_DLSS_Hint_Render_Preset value up to
 * 15). The interface-1 function is this one with ACKEE_NGX_PRESET_DEFAULT. */
AckeeNgxStatus ackee_ngx_d3d12_create_dlss_preset(void *context, const AckeeNgxDlssCreate *desc,
                                                  uint32_t preset, void **out_feature, char *err,
                                                  size_t err_len);

/* ackee_ngx_vulkan_create_dlss with the Super Resolution render preset, as for D3D12. */
AckeeNgxStatus ackee_ngx_vulkan_create_dlss_preset(void *context, void *command_buffer,
                                                   const AckeeNgxDlssCreate *desc,
                                                   uint32_t preset, void **out_feature,
                                                   char *err, size_t err_len);

/* The video memory NGX's DLSS Super Resolution library has allocated, in bytes, from its
 * statistics callback (NGX_DLSS_GET_STATS). It is the whole process's: every live Super
 * Resolution feature on every context. Features are released with their memory
 * (FreeMemOnReleaseFeature), so after a release and a creation it is the new feature's.
 * ACKEE_NGX_UNAVAILABLE when the library has no statistics callback. */
AckeeNgxStatus ackee_ngx_dlss_vram(void *context, uint64_t *out_bytes, char *err,
                                   size_t err_len);

/* ---- D3D12 evaluations on the caller's command list (interface version 6) ----------------
 *
 * The interface-1 to -3 D3D12 evaluations record into a command list the shim owns and execute
 * it on the context's queue themselves, which makes the caller submit its own work first. These
 * record the same evaluation into `command_list`, an ID3D12GraphicsCommandList* of the
 * context's device in the recording state, and submit nothing: the caller executes the list, in
 * order with its own work, as it does a Vulkan command buffer. The images' states before and
 * after are as for the submitting functions.
 *
 * NGX sets its own descriptor heaps, root signature and pipeline state on the list; the caller
 * records nothing after the evaluation that relies on state set before it (a list holding the
 * evaluation alone is simplest). The shim does not track these lists, so before releasing a
 * feature or destroying the context the caller makes sure no list holding one of its
 * evaluations is still in flight, as on Vulkan. Feature creation still executes on the
 * context's queue and waits (ackee_ngx_d3d12_create_*). */

/* ackee_ngx_d3d12_evaluate_dlss, recorded into `command_list`. */
AckeeNgxStatus ackee_ngx_d3d12_evaluate_dlss_on_list(void *context, void *command_list,
                                                     void *feature, void *colour, void *depth,
                                                     void *motion, void *exposure, void *output,
                                                     const AckeeNgxDlssFrame *frame, char *err,
                                                     size_t err_len);

/* ackee_ngx_d3d12_evaluate_rr, recorded into `command_list`. */
AckeeNgxStatus ackee_ngx_d3d12_evaluate_rr_on_list(void *context, void *command_list,
                                                   void *feature,
                                                   const AckeeNgxD3d12RrImages *images,
                                                   const AckeeNgxRrFrame *frame, char *err,
                                                   size_t err_len);

/* ackee_ngx_d3d12_evaluate_fg, recorded into `command_list`. */
AckeeNgxStatus ackee_ngx_d3d12_evaluate_fg_on_list(void *context, void *command_list,
                                                   void *feature,
                                                   const AckeeNgxD3d12FgImages *images,
                                                   const AckeeNgxFgFrame *frame, char *err,
                                                   size_t err_len);

#ifdef __cplusplus
}
#endif

#endif /* ACKEE_NGX_H */
