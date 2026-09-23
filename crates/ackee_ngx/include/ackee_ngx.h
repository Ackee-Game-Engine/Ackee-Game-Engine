/*
 * ackee_ngx: Ackee's C interface over NVIDIA NGX (DLSS Super Resolution and DLAA).
 *
 * ackee_ngx.dll is built from crates/ackee_ngx when the DLSS SDK is present and is loaded at
 * run time by ackee_upscale (crates/ackee_upscale/src/dlss.rs). This header is Ackee's own; the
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
 * Interface version 1. ackee_ngx_version() returns 0 when the DLL was built without the SDK, in
 * which case every other function returns ACKEE_NGX_UNAVAILABLE.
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
#define ACKEE_NGX_INTERFACE_VERSION 1u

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

#ifdef __cplusplus
}
#endif

#endif /* ACKEE_NGX_H */
