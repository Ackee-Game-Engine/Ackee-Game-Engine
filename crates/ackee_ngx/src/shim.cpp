// ackee_ngx: the C++ side of Ackee's shim over NVIDIA NGX (DLSS Super Resolution and DLAA).
//
// Built by build.rs only when DLSS_SDK points at NVIDIA's DLSS SDK; it includes the SDK's
// headers from there and links nvsdk_ngx_d.lib (the dynamic-CRT build, matching Rust's /MD).
// Nothing of NVIDIA's is copied into the repository. The functions here are named
// ackee_ngx_impl_*; src/lib.rs re-exports each as the ackee_ngx_* name include/ackee_ngx.h
// documents, so they land in the DLL's export table.

#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>

#include <d3d12.h>

#include <cstdarg>
#include <cstdio>
#include <cstring>

#include "vk_min.h"

#include "nvsdk_ngx.h"
#include "nvsdk_ngx_helpers.h"
#include "nvsdk_ngx_helpers_vk.h"
#include "nvsdk_ngx_vk.h"

#include "ackee_ngx.h"

// The shim uses nothing of the C++ standard library beyond its C headers, so ackee_ngx.dll needs
// only the VC runtime every Rust program on Windows already needs, and not msvcp140.dll.

namespace {

// Ackee's NGX project id. NGX asks engines without an NVIDIA application id for a GUID-like
// project id and the CUSTOM engine type; this one was generated once for Ackee and never
// changes, so NGX's per-application settings and logs stay attached to the engine.
constexpr const char *kProjectId = "8fed85d0-008c-47a2-8c9e-02e298d5ed5e";

// How many command allocators the D3D12 context rotates through. An allocator is reused only
// once the GPU has finished the list recorded from it, so this bounds evaluations in flight.
constexpr unsigned kAllocators = 4;

// Writes a formatted reason into the caller's buffer.
void write_error(char *err, size_t err_len, const char *format, ...) {
    if (err == nullptr || err_len == 0) {
        return;
    }
    va_list args;
    va_start(args, format);
    std::vsnprintf(err, err_len, format, args);
    va_end(args);
}

// NGX's name for a result, narrowed to ASCII (the names are ASCII), with its code.
struct ResultName {
    char text[160] = {};

    explicit ResultName(NVSDK_NGX_Result result) {
        const wchar_t *wide = GetNGXResultAsString(result);
        size_t length = 0;
        for (; wide != nullptr && *wide != 0 && length + 16 < sizeof text; ++wide) {
            text[length++] = *wide < 128 ? static_cast<char>(*wide) : '?';
        }
        std::snprintf(text + length, sizeof text - length, " (0x%08x)",
                      static_cast<unsigned>(result));
    }

    const char *c_str() const { return text; }
};

ResultName result_name(NVSDK_NGX_Result result) { return ResultName(result); }

// Whether a failed result means "DLSS cannot run here" rather than "this call went wrong".
bool is_unavailable(NVSDK_NGX_Result result) {
    switch (result) {
    case NVSDK_NGX_Result_FAIL_FeatureNotSupported:
    case NVSDK_NGX_Result_FAIL_PlatformError:
    case NVSDK_NGX_Result_FAIL_FeatureNotFound:
    case NVSDK_NGX_Result_FAIL_OutOfDate:
    case NVSDK_NGX_Result_FAIL_Denied:
    case NVSDK_NGX_Result_FAIL_NotImplemented:
    case NVSDK_NGX_Result_FAIL_UnableToInitializeFeature:
        return true;
    default:
        return false;
    }
}

AckeeNgxStatus ngx_status(NVSDK_NGX_Result result) {
    return is_unavailable(result) ? ACKEE_NGX_UNAVAILABLE : ACKEE_NGX_FAILED;
}

// Long enough for any path Windows hands out, long-path prefix included.
constexpr DWORD kPathCapacity = 32768;

// What NGX is told about the application: where to find feature DLLs besides the executable's
// directory -- the directory holding this DLL, so nvngx_dlss.dll can sit beside the shim.
struct CommonInfo {
    wchar_t directory[kPathCapacity] = {};
    const wchar_t *paths[1] = {nullptr};
    NVSDK_NGX_FeatureCommonInfo info = {};

    CommonInfo() {
        HMODULE module = nullptr;
        if (!GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS |
                                    GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                                reinterpret_cast<LPCWSTR>(&kPathCapacity), &module)) {
            return;
        }
        DWORD length = GetModuleFileNameW(module, directory, kPathCapacity);
        wchar_t *slash = length > 0 && length < kPathCapacity ? wcsrchr(directory, L'\\') : nullptr;
        if (slash == nullptr) {
            directory[0] = 0;
            return;
        }
        *slash = 0;
        paths[0] = directory;
        info.PathListInfo.Path = paths;
        info.PathListInfo.Length = 1;
    }
};

// Built on first use and kept for the process, as NGX may keep the paths.
CommonInfo &common_info() {
    static CommonInfo *info = new CommonInfo();
    return *info;
}

NVSDK_NGX_PerfQuality_Value perf_quality(int32_t quality) {
    switch (quality) {
    case ACKEE_NGX_QUALITY_NATIVE:
        return NVSDK_NGX_PerfQuality_Value_DLAA;
    case ACKEE_NGX_QUALITY_QUALITY:
        return NVSDK_NGX_PerfQuality_Value_MaxQuality;
    case ACKEE_NGX_QUALITY_BALANCED:
        return NVSDK_NGX_PerfQuality_Value_Balanced;
    case ACKEE_NGX_QUALITY_PERFORMANCE:
        return NVSDK_NGX_PerfQuality_Value_MaxPerf;
    default:
        return NVSDK_NGX_PerfQuality_Value_UltraPerformance;
    }
}

int create_flags(uint32_t flags) {
    int out = NVSDK_NGX_DLSS_Feature_Flags_None;
    if (flags & ACKEE_NGX_FLAG_HDR) {
        out |= NVSDK_NGX_DLSS_Feature_Flags_IsHDR;
    }
    if (flags & ACKEE_NGX_FLAG_DEPTH_INVERTED) {
        out |= NVSDK_NGX_DLSS_Feature_Flags_DepthInverted;
    }
    if (flags & ACKEE_NGX_FLAG_MV_LOW_RES) {
        out |= NVSDK_NGX_DLSS_Feature_Flags_MVLowRes;
    }
    if (flags & ACKEE_NGX_FLAG_MV_JITTERED) {
        out |= NVSDK_NGX_DLSS_Feature_Flags_MVJittered;
    }
    if (flags & ACKEE_NGX_FLAG_AUTO_EXPOSURE) {
        out |= NVSDK_NGX_DLSS_Feature_Flags_AutoExposure;
    }
    return out;
}

NVSDK_NGX_DLSS_Create_Params create_params(const AckeeNgxDlssCreate &desc) {
    NVSDK_NGX_DLSS_Create_Params params = {};
    params.Feature.InWidth = desc.render_width;
    params.Feature.InHeight = desc.render_height;
    params.Feature.InTargetWidth = desc.output_width;
    params.Feature.InTargetHeight = desc.output_height;
    params.Feature.InPerfQualityValue = perf_quality(desc.quality);
    params.InFeatureCreateFlags = create_flags(desc.flags);
    params.InEnableOutputSubrects = false;
    return params;
}

// Checks what a capability parameter map says about DLSS on this device.
AckeeNgxStatus check_dlss_available(NVSDK_NGX_Parameter *params, char *err, size_t err_len) {
    int needs_driver = 0;
    if (NVSDK_NGX_SUCCEED(NVSDK_NGX_Parameter_GetI(
            params, NVSDK_NGX_Parameter_SuperSampling_NeedsUpdatedDriver, &needs_driver)) &&
        needs_driver) {
        unsigned major = 0, minor = 0;
        NVSDK_NGX_Parameter_GetUI(params, NVSDK_NGX_Parameter_SuperSampling_MinDriverVersionMajor,
                                  &major);
        NVSDK_NGX_Parameter_GetUI(params, NVSDK_NGX_Parameter_SuperSampling_MinDriverVersionMinor,
                                  &minor);
        write_error(err, err_len, "DLSS needs NVIDIA driver %u.%u or newer", major, minor);
        return ACKEE_NGX_UNAVAILABLE;
    }
    int available = 0;
    if (NVSDK_NGX_FAILED(NVSDK_NGX_Parameter_GetI(
            params, NVSDK_NGX_Parameter_SuperSampling_Available, &available)) ||
        !available) {
        int init = 0;
        NVSDK_NGX_Parameter_GetI(params, NVSDK_NGX_Parameter_SuperSampling_FeatureInitResult,
                                 &init);
        write_error(err, err_len,
                    "NGX reports DLSS unavailable on this GPU (feature init result %s); is "
                    "nvngx_dlss.dll beside ackee_ngx.dll or the executable?",
                    result_name(static_cast<NVSDK_NGX_Result>(init)).c_str());
        return ACKEE_NGX_UNAVAILABLE;
    }
    return ACKEE_NGX_OK;
}

// What every context has, whichever the API.
struct Context {
    bool vulkan = false;
    // From GetCapabilityParameters, so it carries the optimal-settings callback; destroyed
    // with the context.
    NVSDK_NGX_Parameter *params = nullptr;
};

// NGX is initialised once per device and shut down with its last context. How many contexts
// each device has is kept in a small table: a process has a device or two.
SRWLOCK g_devices_lock = SRWLOCK_INIT;
constexpr unsigned kMaxDevices = 16;
struct DeviceContexts {
    void *device;
    unsigned contexts;
};
DeviceContexts g_devices[kMaxDevices] = {};

struct DevicesLock {
    DevicesLock() { AcquireSRWLockExclusive(&g_devices_lock); }
    ~DevicesLock() { ReleaseSRWLockExclusive(&g_devices_lock); }
    DevicesLock(const DevicesLock &) = delete;
    DevicesLock &operator=(const DevicesLock &) = delete;
};

// The device's entry, or null. Called with the lock held.
DeviceContexts *find_device(void *device) {
    for (DeviceContexts &entry : g_devices) {
        if (entry.contexts > 0 && entry.device == device) {
            return &entry;
        }
    }
    return nullptr;
}

// Claims an entry for a device with one context; false when the table is full. Called with the
// lock held.
bool add_device(void *device) {
    for (DeviceContexts &entry : g_devices) {
        if (entry.contexts == 0) {
            entry.device = device;
            entry.contexts = 1;
            return true;
        }
    }
    return false;
}

// Drops one of a device's contexts; true when it was the last. Called with the lock held.
bool release_device(void *device) {
    DeviceContexts *entry = find_device(device);
    if (entry == nullptr || --entry->contexts > 0) {
        return false;
    }
    entry->device = nullptr;
    return true;
}

// ---- D3D12 ----------------------------------------------------------------------------------

struct D3d12Context : Context {
    ID3D12Device *device = nullptr;
    ID3D12CommandQueue *queue = nullptr;
    ID3D12CommandAllocator *allocators[kAllocators] = {};
    UINT64 allocator_fence[kAllocators] = {};
    unsigned next_allocator = 0;
    ID3D12GraphicsCommandList *list = nullptr;
    ID3D12Fence *fence = nullptr;
    UINT64 fence_value = 0;
    HANDLE event = nullptr;
};

// Blocks until the context's fence reaches `value`.
bool d3d12_wait(D3d12Context *ctx, UINT64 value) {
    if (ctx->fence->GetCompletedValue() >= value) {
        return true;
    }
    if (FAILED(ctx->fence->SetEventOnCompletion(value, ctx->event))) {
        return false;
    }
    return WaitForSingleObject(ctx->event, INFINITE) == WAIT_OBJECT_0;
}

// Opens the context's command list on the next free allocator.
AckeeNgxStatus d3d12_begin(D3d12Context *ctx, char *err, size_t err_len) {
    unsigned index = ctx->next_allocator;
    if (!d3d12_wait(ctx, ctx->allocator_fence[index])) {
        write_error(err, err_len, "waiting for an earlier DLSS command list failed");
        return ACKEE_NGX_FAILED;
    }
    HRESULT hr = ctx->allocators[index]->Reset();
    if (SUCCEEDED(hr)) {
        hr = ctx->list->Reset(ctx->allocators[index], nullptr);
    }
    if (FAILED(hr)) {
        write_error(err, err_len, "resetting the DLSS command list failed (HRESULT 0x%08lx)",
                    static_cast<unsigned long>(hr));
        return ACKEE_NGX_FAILED;
    }
    return ACKEE_NGX_OK;
}

// Closes the command list and executes it on the context's queue, after everything submitted
// to the queue so far.
AckeeNgxStatus d3d12_submit(D3d12Context *ctx, char *err, size_t err_len) {
    HRESULT hr = ctx->list->Close();
    if (FAILED(hr)) {
        write_error(err, err_len, "closing the DLSS command list failed (HRESULT 0x%08lx)",
                    static_cast<unsigned long>(hr));
        return ACKEE_NGX_FAILED;
    }
    ID3D12CommandList *lists[] = {ctx->list};
    ctx->queue->ExecuteCommandLists(1, lists);
    ctx->fence_value += 1;
    hr = ctx->queue->Signal(ctx->fence, ctx->fence_value);
    if (FAILED(hr)) {
        write_error(err, err_len, "signalling the DLSS fence failed (HRESULT 0x%08lx)",
                    static_cast<unsigned long>(hr));
        return ACKEE_NGX_FAILED;
    }
    ctx->allocator_fence[ctx->next_allocator] = ctx->fence_value;
    ctx->next_allocator = (ctx->next_allocator + 1) % kAllocators;
    return ACKEE_NGX_OK;
}

void d3d12_free(D3d12Context *ctx) {
    if (ctx->fence != nullptr) {
        d3d12_wait(ctx, ctx->fence_value);
    }
    if (ctx->params != nullptr) {
        NVSDK_NGX_D3D12_DestroyParameters(ctx->params);
    }
    if (ctx->list != nullptr) {
        ctx->list->Release();
    }
    for (ID3D12CommandAllocator *allocator : ctx->allocators) {
        if (allocator != nullptr) {
            allocator->Release();
        }
    }
    if (ctx->fence != nullptr) {
        ctx->fence->Release();
    }
    if (ctx->event != nullptr) {
        CloseHandle(ctx->event);
    }
    if (ctx->queue != nullptr) {
        ctx->queue->Release();
    }
    if (ctx->device != nullptr) {
        DevicesLock guard;
        if (release_device(ctx->device)) {
            NVSDK_NGX_D3D12_Shutdown1(ctx->device);
        }
        ctx->device->Release();
    }
    delete ctx;
}

// ---- Vulkan ---------------------------------------------------------------------------------

struct VulkanContext : Context {
    VkDevice device = nullptr;
};

NVSDK_NGX_FeatureDiscoveryInfo discovery_info(const wchar_t *data_path) {
    NVSDK_NGX_FeatureDiscoveryInfo info = {};
    info.SDKVersion = NVSDK_NGX_Version_API;
    info.FeatureID = NVSDK_NGX_Feature_SuperSampling;
    info.Identifier.IdentifierType = NVSDK_NGX_Application_Identifier_Type_Project_Id;
    info.Identifier.v.ProjectDesc.ProjectId = kProjectId;
    info.Identifier.v.ProjectDesc.EngineType = NVSDK_NGX_ENGINE_TYPE_CUSTOM;
    info.Identifier.v.ProjectDesc.EngineVersion = "0";
    info.ApplicationDataPath = data_path;
    info.FeatureInfo = &common_info().info;
    return info;
}

// Writes extension names as a NUL-separated, NUL-terminated list.
AckeeNgxStatus write_extensions(const VkExtensionProperties *extensions, uint32_t count,
                                char *out, size_t out_len, size_t *needed) {
    size_t size = 1;
    for (uint32_t i = 0; i < count; ++i) {
        size += std::strlen(extensions[i].extensionName) + 1;
    }
    if (needed != nullptr) {
        *needed = size;
    }
    if (out == nullptr || out_len < size) {
        return ACKEE_NGX_OK;
    }
    char *cursor = out;
    for (uint32_t i = 0; i < count; ++i) {
        size_t length = std::strlen(extensions[i].extensionName);
        std::memcpy(cursor, extensions[i].extensionName, length + 1);
        cursor += length + 1;
    }
    *cursor = 0;
    return ACKEE_NGX_OK;
}

NVSDK_NGX_Resource_VK vk_resource(const AckeeNgxVkImage &image) {
    VkImageSubresourceRange range = {};
    range.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
    range.baseMipLevel = 0;
    range.levelCount = 1;
    range.baseArrayLayer = 0;
    range.layerCount = 1;
    return NVSDK_NGX_Create_ImageView_Resource_VK(
        reinterpret_cast<VkImageView>(image.image_view), reinterpret_cast<VkImage>(image.image),
        range, static_cast<VkFormat>(image.format), image.width, image.height,
        image.read_write != 0);
}

void vulkan_free(VulkanContext *ctx) {
    if (ctx->params != nullptr) {
        NVSDK_NGX_VULKAN_DestroyParameters(ctx->params);
    }
    if (ctx->device != nullptr) {
        DevicesLock guard;
        if (release_device(ctx->device)) {
            NVSDK_NGX_VULKAN_Shutdown1(ctx->device);
        }
    }
    delete ctx;
}

} // namespace

extern "C" {

uint32_t ackee_ngx_impl_version(void) { return ACKEE_NGX_INTERFACE_VERSION; }

AckeeNgxStatus ackee_ngx_impl_optimal_settings(void *context, uint32_t output_width,
                                               uint32_t output_height, int32_t quality,
                                               AckeeNgxOptimalSettings *out, char *err,
                                               size_t err_len) {
    if (context == nullptr || out == nullptr) {
        write_error(err, err_len, "a null context or output");
        return ACKEE_NGX_INVALID;
    }
    auto *ctx = static_cast<Context *>(context);
    *out = {};
    if (quality == ACKEE_NGX_QUALITY_NATIVE) {
        // DLAA draws at the output size; NGX's optimal settings for it say the same.
        out->render_width = out->min_width = out->max_width = output_width;
        out->render_height = out->min_height = out->max_height = output_height;
        return ACKEE_NGX_OK;
    }
    float sharpness = 0.0f;
    NVSDK_NGX_Result result = NGX_DLSS_GET_OPTIMAL_SETTINGS(
        ctx->params, output_width, output_height, perf_quality(quality), &out->render_width,
        &out->render_height, &out->max_width, &out->max_height, &out->min_width,
        &out->min_height, &sharpness);
    if (NVSDK_NGX_FAILED(result)) {
        write_error(err, err_len, "NGX_DLSS_GET_OPTIMAL_SETTINGS failed: %s",
                    result_name(result).c_str());
        return ngx_status(result);
    }
    return ACKEE_NGX_OK;
}

AckeeNgxStatus ackee_ngx_impl_d3d12_create_context(void *device, void *queue,
                                                   const wchar_t *data_path,
                                                   const char *engine_version,
                                                   void **out_context, char *err,
                                                   size_t err_len) {
    if (device == nullptr || queue == nullptr || data_path == nullptr ||
        engine_version == nullptr || out_context == nullptr) {
        write_error(err, err_len, "a null device, queue, path or output");
        return ACKEE_NGX_INVALID;
    }
    *out_context = nullptr;
    auto *d3d_device = static_cast<ID3D12Device *>(device);
    auto *d3d_queue = static_cast<ID3D12CommandQueue *>(queue);

    {
        DevicesLock guard;
        if (DeviceContexts *found = find_device(device)) {
            found->contexts += 1;
        } else {
            if (!add_device(device)) {
                write_error(err, err_len, "NGX is already initialised on %u devices", kMaxDevices);
                return ACKEE_NGX_FAILED;
            }
            NVSDK_NGX_Result result = NVSDK_NGX_D3D12_Init_with_ProjectID(
                kProjectId, NVSDK_NGX_ENGINE_TYPE_CUSTOM, engine_version, data_path, d3d_device,
                &common_info().info, NVSDK_NGX_Version_API);
            if (NVSDK_NGX_FAILED(result)) {
                write_error(err, err_len, "NVSDK_NGX_D3D12_Init_with_ProjectID failed: %s",
                            result_name(result).c_str());
                release_device(device);
                return ngx_status(result);
            }
        }
    }

    auto *ctx = new D3d12Context();
    ctx->device = d3d_device;
    ctx->device->AddRef();
    ctx->queue = d3d_queue;
    ctx->queue->AddRef();

    NVSDK_NGX_Result result = NVSDK_NGX_D3D12_GetCapabilityParameters(&ctx->params);
    if (NVSDK_NGX_FAILED(result)) {
        ctx->params = nullptr;
        write_error(err, err_len, "NVSDK_NGX_D3D12_GetCapabilityParameters failed: %s",
                    result_name(result).c_str());
        AckeeNgxStatus status = ngx_status(result);
        d3d12_free(ctx);
        return status;
    }
    AckeeNgxStatus status = check_dlss_available(ctx->params, err, err_len);
    if (status != ACKEE_NGX_OK) {
        d3d12_free(ctx);
        return status;
    }
    // Recreating the feature on a resize should not keep the old one's memory cached.
    NVSDK_NGX_Parameter_SetI(ctx->params, NVSDK_NGX_Parameter_FreeMemOnReleaseFeature, 1);

    HRESULT hr = S_OK;
    for (unsigned i = 0; i < kAllocators && SUCCEEDED(hr); ++i) {
        hr = d3d_device->CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT,
                                                IID_PPV_ARGS(&ctx->allocators[i]));
    }
    if (SUCCEEDED(hr)) {
        hr = d3d_device->CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, ctx->allocators[0],
                                           nullptr, IID_PPV_ARGS(&ctx->list));
    }
    if (SUCCEEDED(hr)) {
        hr = ctx->list->Close();
    }
    if (SUCCEEDED(hr)) {
        hr = d3d_device->CreateFence(0, D3D12_FENCE_FLAG_NONE, IID_PPV_ARGS(&ctx->fence));
    }
    if (SUCCEEDED(hr)) {
        ctx->event = CreateEventW(nullptr, FALSE, FALSE, nullptr);
        if (ctx->event == nullptr) {
            hr = HRESULT_FROM_WIN32(GetLastError());
        }
    }
    if (FAILED(hr)) {
        write_error(err, err_len,
                    "creating the DLSS command list, allocators or fence failed (HRESULT "
                    "0x%08lx)",
                    static_cast<unsigned long>(hr));
        d3d12_free(ctx);
        return ACKEE_NGX_FAILED;
    }
    *out_context = ctx;
    return ACKEE_NGX_OK;
}

AckeeNgxStatus ackee_ngx_impl_d3d12_create_dlss(void *context, const AckeeNgxDlssCreate *desc,
                                                void **out_feature, char *err, size_t err_len) {
    if (context == nullptr || desc == nullptr || out_feature == nullptr) {
        write_error(err, err_len, "a null context, description or output");
        return ACKEE_NGX_INVALID;
    }
    *out_feature = nullptr;
    auto *ctx = static_cast<D3d12Context *>(context);
    AckeeNgxStatus status = d3d12_begin(ctx, err, err_len);
    if (status != ACKEE_NGX_OK) {
        return status;
    }
    NVSDK_NGX_DLSS_Create_Params params = create_params(*desc);
    NVSDK_NGX_Handle *handle = nullptr;
    NVSDK_NGX_Result result =
        NGX_D3D12_CREATE_DLSS_EXT(ctx->list, 1, 1, &handle, ctx->params, &params);
    status = d3d12_submit(ctx, err, err_len);
    if (NVSDK_NGX_FAILED(result)) {
        write_error(err, err_len, "NGX_D3D12_CREATE_DLSS_EXT (%ux%u -> %ux%u) failed: %s",
                    desc->render_width, desc->render_height, desc->output_width,
                    desc->output_height, result_name(result).c_str());
        return ngx_status(result);
    }
    if (status != ACKEE_NGX_OK) {
        NVSDK_NGX_D3D12_ReleaseFeature(handle);
        return status;
    }
    d3d12_wait(ctx, ctx->fence_value);
    *out_feature = handle;
    return ACKEE_NGX_OK;
}

AckeeNgxStatus ackee_ngx_impl_d3d12_evaluate_dlss(void *context, void *feature, void *colour,
                                                  void *depth, void *motion, void *exposure,
                                                  void *output, const AckeeNgxDlssFrame *frame,
                                                  char *err, size_t err_len) {
    if (context == nullptr || feature == nullptr || colour == nullptr || depth == nullptr ||
        motion == nullptr || output == nullptr || frame == nullptr) {
        write_error(err, err_len, "a null context, feature, image or frame");
        return ACKEE_NGX_INVALID;
    }
    auto *ctx = static_cast<D3d12Context *>(context);
    AckeeNgxStatus status = d3d12_begin(ctx, err, err_len);
    if (status != ACKEE_NGX_OK) {
        return status;
    }
    NVSDK_NGX_D3D12_DLSS_Eval_Params params = {};
    params.Feature.pInColor = static_cast<ID3D12Resource *>(colour);
    params.Feature.pInOutput = static_cast<ID3D12Resource *>(output);
    params.pInDepth = static_cast<ID3D12Resource *>(depth);
    params.pInMotionVectors = static_cast<ID3D12Resource *>(motion);
    params.pInExposureTexture = static_cast<ID3D12Resource *>(exposure);
    params.InJitterOffsetX = frame->jitter_x;
    params.InJitterOffsetY = frame->jitter_y;
    params.InMVScaleX = frame->motion_scale_x;
    params.InMVScaleY = frame->motion_scale_y;
    params.InRenderSubrectDimensions.Width = frame->render_width;
    params.InRenderSubrectDimensions.Height = frame->render_height;
    params.InReset = frame->reset;
    params.InFrameTimeDeltaInMsec = frame->frame_time_ms;
    params.InPreExposure = frame->pre_exposure;
    params.InExposureScale = 1.0f;
    NVSDK_NGX_Result result = NGX_D3D12_EVALUATE_DLSS_EXT(
        ctx->list, static_cast<NVSDK_NGX_Handle *>(feature), ctx->params, &params);
    status = d3d12_submit(ctx, err, err_len);
    if (NVSDK_NGX_FAILED(result)) {
        write_error(err, err_len, "NGX_D3D12_EVALUATE_DLSS_EXT failed: %s",
                    result_name(result).c_str());
        return ngx_status(result);
    }
    return status;
}

void ackee_ngx_impl_d3d12_release_dlss(void *context, void *feature) {
    if (context == nullptr || feature == nullptr) {
        return;
    }
    auto *ctx = static_cast<D3d12Context *>(context);
    d3d12_wait(ctx, ctx->fence_value);
    NVSDK_NGX_D3D12_ReleaseFeature(static_cast<NVSDK_NGX_Handle *>(feature));
}

void ackee_ngx_impl_d3d12_destroy_context(void *context) {
    if (context != nullptr) {
        d3d12_free(static_cast<D3d12Context *>(context));
    }
}

AckeeNgxStatus ackee_ngx_impl_vulkan_instance_extensions(char *out, size_t out_len,
                                                         size_t *needed, char *err,
                                                         size_t err_len) {
    NVSDK_NGX_FeatureDiscoveryInfo info = discovery_info(common_info().directory);
    uint32_t count = 0;
    VkExtensionProperties *extensions = nullptr;
    NVSDK_NGX_Result result =
        NVSDK_NGX_VULKAN_GetFeatureInstanceExtensionRequirements(&info, &count, &extensions);
    if (NVSDK_NGX_FAILED(result)) {
        write_error(err, err_len,
                    "NVSDK_NGX_VULKAN_GetFeatureInstanceExtensionRequirements failed: %s",
                    result_name(result).c_str());
        return ngx_status(result);
    }
    return write_extensions(extensions, count, out, out_len, needed);
}

AckeeNgxStatus ackee_ngx_impl_vulkan_device_extensions(void *instance, void *physical_device,
                                                       char *out, size_t out_len,
                                                       size_t *needed, char *err,
                                                       size_t err_len) {
    if (instance == nullptr || physical_device == nullptr) {
        write_error(err, err_len, "a null instance or physical device");
        return ACKEE_NGX_INVALID;
    }
    NVSDK_NGX_FeatureDiscoveryInfo info = discovery_info(common_info().directory);
    uint32_t count = 0;
    VkExtensionProperties *extensions = nullptr;
    NVSDK_NGX_Result result = NVSDK_NGX_VULKAN_GetFeatureDeviceExtensionRequirements(
        static_cast<VkInstance>(instance), static_cast<VkPhysicalDevice>(physical_device), &info,
        &count, &extensions);
    if (NVSDK_NGX_FAILED(result)) {
        write_error(err, err_len,
                    "NVSDK_NGX_VULKAN_GetFeatureDeviceExtensionRequirements failed: %s",
                    result_name(result).c_str());
        return ngx_status(result);
    }
    return write_extensions(extensions, count, out, out_len, needed);
}

AckeeNgxStatus ackee_ngx_impl_vulkan_create_context(void *instance, void *physical_device,
                                                    void *device, void *get_instance_proc_addr,
                                                    void *get_device_proc_addr,
                                                    const wchar_t *data_path,
                                                    const char *engine_version,
                                                    void **out_context, char *err,
                                                    size_t err_len) {
    if (instance == nullptr || physical_device == nullptr || device == nullptr ||
        data_path == nullptr || engine_version == nullptr || out_context == nullptr) {
        write_error(err, err_len, "a null instance, device, path or output");
        return ACKEE_NGX_INVALID;
    }
    *out_context = nullptr;
    {
        DevicesLock guard;
        if (DeviceContexts *found = find_device(device)) {
            found->contexts += 1;
        } else {
            if (!add_device(device)) {
                write_error(err, err_len, "NGX is already initialised on %u devices", kMaxDevices);
                return ACKEE_NGX_FAILED;
            }
            NVSDK_NGX_Result result = NVSDK_NGX_VULKAN_Init_with_ProjectID(
                kProjectId, NVSDK_NGX_ENGINE_TYPE_CUSTOM, engine_version, data_path,
                static_cast<VkInstance>(instance), static_cast<VkPhysicalDevice>(physical_device),
                static_cast<VkDevice>(device),
                reinterpret_cast<PFN_vkGetInstanceProcAddr>(get_instance_proc_addr),
                reinterpret_cast<PFN_vkGetDeviceProcAddr>(get_device_proc_addr),
                &common_info().info, NVSDK_NGX_Version_API);
            if (NVSDK_NGX_FAILED(result)) {
                write_error(err, err_len, "NVSDK_NGX_VULKAN_Init_with_ProjectID failed: %s",
                            result_name(result).c_str());
                release_device(device);
                return ngx_status(result);
            }
        }
    }

    auto *ctx = new VulkanContext();
    ctx->vulkan = true;
    ctx->device = static_cast<VkDevice>(device);
    NVSDK_NGX_Result result = NVSDK_NGX_VULKAN_GetCapabilityParameters(&ctx->params);
    if (NVSDK_NGX_FAILED(result)) {
        ctx->params = nullptr;
        write_error(err, err_len, "NVSDK_NGX_VULKAN_GetCapabilityParameters failed: %s",
                    result_name(result).c_str());
        AckeeNgxStatus status = ngx_status(result);
        vulkan_free(ctx);
        return status;
    }
    AckeeNgxStatus status = check_dlss_available(ctx->params, err, err_len);
    if (status != ACKEE_NGX_OK) {
        vulkan_free(ctx);
        return status;
    }
    NVSDK_NGX_Parameter_SetI(ctx->params, NVSDK_NGX_Parameter_FreeMemOnReleaseFeature, 1);
    *out_context = ctx;
    return ACKEE_NGX_OK;
}

AckeeNgxStatus ackee_ngx_impl_vulkan_create_dlss(void *context, void *command_buffer,
                                                 const AckeeNgxDlssCreate *desc,
                                                 void **out_feature, char *err, size_t err_len) {
    if (context == nullptr || command_buffer == nullptr || desc == nullptr ||
        out_feature == nullptr) {
        write_error(err, err_len, "a null context, command buffer, description or output");
        return ACKEE_NGX_INVALID;
    }
    *out_feature = nullptr;
    auto *ctx = static_cast<VulkanContext *>(context);
    NVSDK_NGX_DLSS_Create_Params params = create_params(*desc);
    NVSDK_NGX_Handle *handle = nullptr;
    NVSDK_NGX_Result result =
        NGX_VULKAN_CREATE_DLSS_EXT1(ctx->device, static_cast<VkCommandBuffer>(command_buffer), 1,
                                    1, &handle, ctx->params, &params);
    if (NVSDK_NGX_FAILED(result)) {
        write_error(err, err_len, "NGX_VULKAN_CREATE_DLSS_EXT1 (%ux%u -> %ux%u) failed: %s",
                    desc->render_width, desc->render_height, desc->output_width,
                    desc->output_height, result_name(result).c_str());
        return ngx_status(result);
    }
    *out_feature = handle;
    return ACKEE_NGX_OK;
}

AckeeNgxStatus ackee_ngx_impl_vulkan_evaluate_dlss(
    void *context, void *command_buffer, void *feature, const AckeeNgxVkImage *colour,
    const AckeeNgxVkImage *depth, const AckeeNgxVkImage *motion, const AckeeNgxVkImage *exposure,
    const AckeeNgxVkImage *output, const AckeeNgxDlssFrame *frame, char *err, size_t err_len) {
    if (context == nullptr || command_buffer == nullptr || feature == nullptr ||
        colour == nullptr || depth == nullptr || motion == nullptr || output == nullptr ||
        frame == nullptr) {
        write_error(err, err_len, "a null context, command buffer, feature, image or frame");
        return ACKEE_NGX_INVALID;
    }
    auto *ctx = static_cast<VulkanContext *>(context);
    NVSDK_NGX_Resource_VK colour_resource = vk_resource(*colour);
    NVSDK_NGX_Resource_VK depth_resource = vk_resource(*depth);
    NVSDK_NGX_Resource_VK motion_resource = vk_resource(*motion);
    NVSDK_NGX_Resource_VK output_resource = vk_resource(*output);
    NVSDK_NGX_Resource_VK exposure_resource = {};
    if (exposure != nullptr) {
        exposure_resource = vk_resource(*exposure);
    }
    NVSDK_NGX_VK_DLSS_Eval_Params params = {};
    params.Feature.pInColor = &colour_resource;
    params.Feature.pInOutput = &output_resource;
    params.pInDepth = &depth_resource;
    params.pInMotionVectors = &motion_resource;
    params.pInExposureTexture = exposure != nullptr ? &exposure_resource : nullptr;
    params.InJitterOffsetX = frame->jitter_x;
    params.InJitterOffsetY = frame->jitter_y;
    params.InMVScaleX = frame->motion_scale_x;
    params.InMVScaleY = frame->motion_scale_y;
    params.InRenderSubrectDimensions.Width = frame->render_width;
    params.InRenderSubrectDimensions.Height = frame->render_height;
    params.InReset = frame->reset;
    params.InFrameTimeDeltaInMsec = frame->frame_time_ms;
    params.InPreExposure = frame->pre_exposure;
    params.InExposureScale = 1.0f;
    NVSDK_NGX_Result result =
        NGX_VULKAN_EVALUATE_DLSS_EXT(static_cast<VkCommandBuffer>(command_buffer),
                                     static_cast<NVSDK_NGX_Handle *>(feature), ctx->params,
                                     &params);
    if (NVSDK_NGX_FAILED(result)) {
        write_error(err, err_len, "NGX_VULKAN_EVALUATE_DLSS_EXT failed: %s",
                    result_name(result).c_str());
        return ngx_status(result);
    }
    return ACKEE_NGX_OK;
}

void ackee_ngx_impl_vulkan_release_dlss(void *context, void *feature) {
    if (context == nullptr || feature == nullptr) {
        return;
    }
    NVSDK_NGX_VULKAN_ReleaseFeature(static_cast<NVSDK_NGX_Handle *>(feature));
}

void ackee_ngx_impl_vulkan_destroy_context(void *context) {
    if (context != nullptr) {
        vulkan_free(static_cast<VulkanContext *>(context));
    }
}

} // extern "C"
