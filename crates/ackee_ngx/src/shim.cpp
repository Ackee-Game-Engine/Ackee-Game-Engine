// ackee_ngx: the C++ side of Ackee's shim over NVIDIA NGX (DLSS Super Resolution, DLAA, Ray
// Reconstruction and Frame Generation).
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

#include <cctype>
#include <cfloat>
#include <cstdarg>
#include <cstdio>
#include <cstring>

#include "vk_min.h"

#include "nvsdk_ngx.h"
#include "nvsdk_ngx_helpers.h"
#include "nvsdk_ngx_helpers_vk.h"
#include "nvsdk_ngx_vk.h"
// The Ray Reconstruction helpers use the Super Resolution ones' types, so they come after them.
#include "nvsdk_ngx_helpers_dlssd_d3d.h"
#include "nvsdk_ngx_helpers_dlssd_vk.h"
// Frame Generation's helpers. The Vulkan one includes <vulkan/vulkan.h>, which resolves to
// src/vulkan/vulkan.h (vk_min.h again) so no Vulkan SDK is needed.
#include "nvsdk_ngx_helpers_dlssg_d3d.h"
#include "nvsdk_ngx_helpers_dlssg_vk.h"

#include "ackee_ngx.h"

// The shim itself uses nothing of the C++ standard library beyond its C headers, but NVIDIA's
// nvsdk_ngx_d.lib does, so ackee_ngx.dll imports msvcp140.dll and vcruntime140_1.dll: a machine
// that runs it needs the Visual C++ 2015-2022 redistributable.

namespace {

// NGX asks engines without an NVIDIA application id for a GUID-like project id and the CUSTOM
// engine type, and the driver keys its per-application settings on it, so each game names its
// own (ackee_ngx_set_project_id, from `[project] dlss_project_id`). This one was generated once
// for Ackee and is used until a game does.
constexpr const char *kDefaultProjectId = "8fed85d0-008c-47a2-8c9e-02e298d5ed5e";

// A project id's text: 8-4-4-4-12 hexadecimal digits and a NUL.
struct ProjectId {
    char text[37];
};

SRWLOCK g_project_lock = SRWLOCK_INIT;
ProjectId g_project_id = {};

// The project id NGX is initialised with next: the game's, or Ackee's until it names one.
ProjectId current_project_id() {
    ProjectId id = {};
    AcquireSRWLockShared(&g_project_lock);
    std::memcpy(id.text, g_project_id.text[0] != 0 ? g_project_id.text : kDefaultProjectId,
                sizeof id.text);
    ReleaseSRWLockShared(&g_project_lock);
    id.text[sizeof id.text - 1] = 0;
    return id;
}

// Whether `text` is GUID-like as NGX checks it: 8-4-4-4-12 hexadecimal digits.
bool is_project_id(const char *text) {
    for (size_t i = 0; i < 36; ++i) {
        const char c = text[i];
        const bool dash = i == 8 || i == 13 || i == 18 || i == 23;
        if (dash ? c != '-' : !std::isxdigit(static_cast<unsigned char>(c))) {
            return false;
        }
    }
    return text[36] == 0;
}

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
        // ACKEE_NGX_LOG=1 asks NGX for verbose logs in the data path (%TEMP%\ackee-ngx): the
        // way to see what NGX made of a request, such as a render preset a driver-side override
        // replaced ("Using DRS Overridden Preset").
        char log[4] = {};
        if (GetEnvironmentVariableA("ACKEE_NGX_LOG", log, sizeof log) == 1 && log[0] == '1') {
            info.LoggingInfo.MinimumLoggingLevel = NVSDK_NGX_LOGGING_LEVEL_VERBOSE;
        }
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

// Checks what a capability parameter map says about Ray Reconstruction on this device.
AckeeNgxStatus check_rr_available(NVSDK_NGX_Parameter *params, char *err, size_t err_len) {
    int needs_driver = 0;
    if (NVSDK_NGX_SUCCEED(NVSDK_NGX_Parameter_GetI(
            params, NVSDK_NGX_Parameter_SuperSamplingDenoising_NeedsUpdatedDriver,
            &needs_driver)) &&
        needs_driver) {
        unsigned major = 0, minor = 0;
        NVSDK_NGX_Parameter_GetUI(
            params, NVSDK_NGX_Parameter_SuperSamplingDenoising_MinDriverVersionMajor, &major);
        NVSDK_NGX_Parameter_GetUI(
            params, NVSDK_NGX_Parameter_SuperSamplingDenoising_MinDriverVersionMinor, &minor);
        write_error(err, err_len, "DLSS Ray Reconstruction needs NVIDIA driver %u.%u or newer",
                    major, minor);
        return ACKEE_NGX_UNAVAILABLE;
    }
    int available = 0;
    if (NVSDK_NGX_FAILED(NVSDK_NGX_Parameter_GetI(
            params, NVSDK_NGX_Parameter_SuperSamplingDenoising_Available, &available)) ||
        !available) {
        int init = 0;
        NVSDK_NGX_Parameter_GetI(params,
                                 NVSDK_NGX_Parameter_SuperSamplingDenoising_FeatureInitResult,
                                 &init);
        write_error(err, err_len,
                    "NGX reports DLSS Ray Reconstruction unavailable on this GPU (feature init "
                    "result %s); is nvngx_dlssd.dll beside ackee_ngx.dll or the executable?",
                    result_name(static_cast<NVSDK_NGX_Result>(init)).c_str());
        return ACKEE_NGX_UNAVAILABLE;
    }
    return ACKEE_NGX_OK;
}

NVSDK_NGX_DLSSD_Create_Params rr_create_params(const AckeeNgxRrCreate &desc) {
    NVSDK_NGX_DLSSD_Create_Params params = {};
    params.InDenoiseMode = NVSDK_NGX_DLSS_Denoise_Mode_DLUnified;
    params.InRoughnessMode = desc.roughness_packed ? NVSDK_NGX_DLSS_Roughness_Mode_Packed
                                                   : NVSDK_NGX_DLSS_Roughness_Mode_Unpacked;
    params.InUseHWDepth =
        desc.hardware_depth ? NVSDK_NGX_DLSS_Depth_Type_HW : NVSDK_NGX_DLSS_Depth_Type_Linear;
    params.InWidth = desc.render_width;
    params.InHeight = desc.render_height;
    params.InTargetWidth = desc.output_width;
    params.InTargetHeight = desc.output_height;
    params.InPerfQualityValue = perf_quality(desc.quality);
    // Ray Reconstruction has no auto-exposure (the programming guide's section 3.7).
    params.InFeatureCreateFlags = create_flags(desc.flags & ~ACKEE_NGX_FLAG_AUTO_EXPOSURE);
    params.InEnableOutputSubrects = false;
    return params;
}

// Sets the Ray Reconstruction preset hint for a quality mode before a feature is created.
void set_rr_preset(NVSDK_NGX_Parameter *params, int32_t quality, uint32_t preset) {
    const char *name = NVSDK_NGX_Parameter_RayReconstruction_Hint_Render_Preset_Quality;
    switch (quality) {
    case ACKEE_NGX_QUALITY_NATIVE:
        name = NVSDK_NGX_Parameter_RayReconstruction_Hint_Render_Preset_DLAA;
        break;
    case ACKEE_NGX_QUALITY_BALANCED:
        name = NVSDK_NGX_Parameter_RayReconstruction_Hint_Render_Preset_Balanced;
        break;
    case ACKEE_NGX_QUALITY_PERFORMANCE:
        name = NVSDK_NGX_Parameter_RayReconstruction_Hint_Render_Preset_Performance;
        break;
    case ACKEE_NGX_QUALITY_ULTRA_PERFORMANCE:
        name = NVSDK_NGX_Parameter_RayReconstruction_Hint_Render_Preset_UltraPerformance;
        break;
    default:
        break;
    }
    NVSDK_NGX_Parameter_SetUI(params, name, preset);
}

// The Super Resolution preset hint NGX reads for a quality mode when a feature is created. The
// hints live on the context's capability parameters, which every creation on the context is
// given, so each creation sets its own mode's hint -- to NGX's default (0) when it asks for
// none -- rather than inheriting whatever an earlier creation left there.
const char *sr_preset_name(int32_t quality) {
    switch (quality) {
    case ACKEE_NGX_QUALITY_NATIVE:
        return NVSDK_NGX_Parameter_DLSS_Hint_Render_Preset_DLAA;
    case ACKEE_NGX_QUALITY_BALANCED:
        return NVSDK_NGX_Parameter_DLSS_Hint_Render_Preset_Balanced;
    case ACKEE_NGX_QUALITY_PERFORMANCE:
        return NVSDK_NGX_Parameter_DLSS_Hint_Render_Preset_Performance;
    case ACKEE_NGX_QUALITY_ULTRA_PERFORMANCE:
        return NVSDK_NGX_Parameter_DLSS_Hint_Render_Preset_UltraPerformance;
    default:
        return NVSDK_NGX_Parameter_DLSS_Hint_Render_Preset_Quality;
    }
}

void set_sr_preset(NVSDK_NGX_Parameter *params, int32_t quality, uint32_t preset) {
    NVSDK_NGX_Parameter_SetUI(params, sr_preset_name(quality), preset);
}

// The largest value NVSDK_NGX_DLSS_Hint_Render_Preset has in the SDK (preset O).
constexpr uint32_t kMaxPreset = 15;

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

// With the Agility SDK, D3D12 hands each device request a device of its own (independent
// devices) where the system runtime hands back the one device an adapter already has. NGX
// keeps state across D3D12 devices, so shutting it down on one device while another still
// uses it leaves the other with NVSDK_NGX_Result_FAIL_NotInitialized. A D3D12 device whose
// last context goes while another D3D12 device still has NGX is therefore parked, with its
// reference and its NGX still held, and shut down with the last one. Called with the lock held.
unsigned g_d3d12_live = 0;
ID3D12Device *g_d3d12_parked[kMaxDevices] = {};

// Takes a parked device back for a new context: NGX is still initialised on it. False when
// it is not parked.
bool unpark_d3d12(ID3D12Device *device) {
    for (ID3D12Device *&parked : g_d3d12_parked) {
        if (parked == device) {
            parked = nullptr;
            device->Release();
            return true;
        }
    }
    return false;
}

// The last context of a live D3D12 device has gone: shut NGX down on it, or park it while
// another D3D12 device still has NGX. Takes over one reference to the device.
void retire_d3d12(ID3D12Device *device) {
    g_d3d12_live -= 1;
    if (g_d3d12_live > 0) {
        for (ID3D12Device *&parked : g_d3d12_parked) {
            if (parked == nullptr) {
                parked = device;
                return;
            }
        }
    }
    bool any_parked = false;
    for (ID3D12Device *parked : g_d3d12_parked) {
        any_parked = any_parked || parked != nullptr;
    }
    if (g_d3d12_live == 0 && any_parked) {
        // Devices that shared NGX: one shutdown for all of them. Shutting each down in turn
        // shuts down the instance they share again and again, and the process then faults as
        // it exits (Agility SDK, a renderer and its reference renderer on one GPU).
        NVSDK_NGX_D3D12_Shutdown1(nullptr);
        device->Release();
        for (ID3D12Device *&parked : g_d3d12_parked) {
            if (parked != nullptr) {
                parked->Release();
                parked = nullptr;
            }
        }
        return;
    }
    NVSDK_NGX_D3D12_Shutdown1(device);
    device->Release();
}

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
            retire_d3d12(ctx->device);
        } else {
            ctx->device->Release();
        }
    }
    delete ctx;
}

// ---- Vulkan ---------------------------------------------------------------------------------

struct VulkanContext : Context {
    VkDevice device = nullptr;
};

// `project` must outlive the returned info's use.
NVSDK_NGX_FeatureDiscoveryInfo discovery_info(const wchar_t *data_path,
                                              NVSDK_NGX_Feature feature,
                                              const ProjectId &project) {
    NVSDK_NGX_FeatureDiscoveryInfo info = {};
    info.SDKVersion = NVSDK_NGX_Version_API;
    info.FeatureID = feature;
    info.Identifier.IdentifierType = NVSDK_NGX_Application_Identifier_Type_Project_Id;
    info.Identifier.v.ProjectDesc.ProjectId = project.text;
    info.Identifier.v.ProjectDesc.EngineType = NVSDK_NGX_ENGINE_TYPE_CUSTOM;
    info.Identifier.v.ProjectDesc.EngineVersion = "0";
    info.ApplicationDataPath = data_path;
    info.FeatureInfo = &common_info().info;
    return info;
}

// A copy of an extension list NGX returned, owned by the shim.
struct ExtensionCopy {
    VkExtensionProperties *extensions = nullptr;
    uint32_t count = 0;

    ExtensionCopy(const VkExtensionProperties *from, uint32_t from_count) {
        if (from == nullptr || from_count == 0) {
            return;
        }
        extensions = new VkExtensionProperties[from_count];
        std::memcpy(extensions, from, sizeof(VkExtensionProperties) * from_count);
        count = from_count;
    }
    ~ExtensionCopy() { delete[] extensions; }
    ExtensionCopy(const ExtensionCopy &) = delete;
    ExtensionCopy &operator=(const ExtensionCopy &) = delete;
};

// Whether `name` is among the first `count` of `extensions`.
bool has_extension(const VkExtensionProperties *extensions, uint32_t count, const char *name) {
    for (uint32_t i = 0; i < count; ++i) {
        if (std::strcmp(extensions[i].extensionName, name) == 0) {
            return true;
        }
    }
    return false;
}

// The features whose Vulkan extensions the shim asks NGX for, in order: Super Resolution (whose
// list must be there), then Ray Reconstruction and Frame Generation (whose lists are added when
// NGX has them).
constexpr NVSDK_NGX_Feature kVulkanFeatures[] = {NVSDK_NGX_Feature_SuperSampling,
                                                 NVSDK_NGX_Feature_RayReconstruction,
                                                 NVSDK_NGX_Feature_FrameGeneration};
constexpr unsigned kVulkanFeatureCount = sizeof kVulkanFeatures / sizeof kVulkanFeatures[0];

// Whether list `index` of `lists` names `name` before position `before`, or an earlier list
// names it at all.
bool named_earlier(const ExtensionCopy *const *lists, unsigned index, uint32_t before,
                   const char *name) {
    for (unsigned earlier = 0; earlier < index; ++earlier) {
        if (has_extension(lists[earlier]->extensions, lists[earlier]->count, name)) {
            return true;
        }
    }
    return has_extension(lists[index]->extensions, before, name);
}

// Writes every name in `lists`, each once and in order, as a NUL-separated, NUL-terminated list.
AckeeNgxStatus write_extensions(const ExtensionCopy *const *lists, unsigned list_count, char *out,
                                size_t out_len, size_t *needed) {
    size_t size = 1;
    for (unsigned list = 0; list < list_count; ++list) {
        for (uint32_t i = 0; i < lists[list]->count; ++i) {
            const char *name = lists[list]->extensions[i].extensionName;
            if (!named_earlier(lists, list, i, name)) {
                size += std::strlen(name) + 1;
            }
        }
    }
    if (needed != nullptr) {
        *needed = size;
    }
    if (out == nullptr || out_len < size) {
        return ACKEE_NGX_OK;
    }
    char *cursor = out;
    for (unsigned list = 0; list < list_count; ++list) {
        for (uint32_t i = 0; i < lists[list]->count; ++i) {
            const char *name = lists[list]->extensions[i].extensionName;
            if (!named_earlier(lists, list, i, name)) {
                size_t length = std::strlen(name);
                std::memcpy(cursor, name, length + 1);
                cursor += length + 1;
            }
        }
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

// ---- Frame Generation -----------------------------------------------------------------------

// A Frame Generation feature and the parameter map it is created and evaluated with. NVIDIA
// asks for a map per feature when several features run together, so Frame Generation's settings
// never leak into Super Resolution's evaluations through the context's map, or back.
struct FgFeature {
    NVSDK_NGX_Handle *handle = nullptr;
    NVSDK_NGX_Parameter *params = nullptr;
};

// What Windows says about hardware-accelerated GPU scheduling on an adapter.
enum class Scheduling { Enabled, Disabled, NotSupported, Unknown };

// The D3DKMT structures the scheduling query uses, as d3dkmthk.h declares them for 64-bit
// Windows; the functions are looked up in gdi32.dll so no kernel-mode header is needed.
struct KmtOpenAdapterFromLuid {
    LUID adapter_luid;
    UINT adapter;
};
struct KmtQueryAdapterInfo {
    UINT adapter;
    UINT type;
    void *data;
    UINT data_size;
};
struct KmtCloseAdapter {
    UINT adapter;
};
// KMTQAITYPE_WDDM_2_7_CAPS: a UINT whose bit 0 is HwSchSupported and bit 1 HwSchEnabled.
constexpr UINT kKmtWddm27Caps = 70;
using KmtOpenAdapterFromLuidFn = LONG(APIENTRY *)(KmtOpenAdapterFromLuid *);
using KmtQueryAdapterInfoFn = LONG(APIENTRY *)(const KmtQueryAdapterInfo *);
using KmtCloseAdapterFn = LONG(APIENTRY *)(const KmtCloseAdapter *);

// Asks the kernel graphics driver whether the adapter with `luid` schedules its own work.
// Windows before 10 2004 has no such query, and the answer is then Unknown.
Scheduling hardware_scheduling(LUID luid) {
    HMODULE gdi = GetModuleHandleW(L"gdi32.dll");
    if (gdi == nullptr) {
        gdi = LoadLibraryW(L"gdi32.dll");
    }
    if (gdi == nullptr) {
        return Scheduling::Unknown;
    }
    auto open = reinterpret_cast<KmtOpenAdapterFromLuidFn>(
        reinterpret_cast<void *>(GetProcAddress(gdi, "D3DKMTOpenAdapterFromLuid")));
    auto query = reinterpret_cast<KmtQueryAdapterInfoFn>(
        reinterpret_cast<void *>(GetProcAddress(gdi, "D3DKMTQueryAdapterInfo")));
    auto close = reinterpret_cast<KmtCloseAdapterFn>(
        reinterpret_cast<void *>(GetProcAddress(gdi, "D3DKMTCloseAdapter")));
    if (open == nullptr || query == nullptr || close == nullptr) {
        return Scheduling::Unknown;
    }
    KmtOpenAdapterFromLuid opened = {};
    opened.adapter_luid = luid;
    if (open(&opened) < 0) {
        return Scheduling::Unknown;
    }
    UINT caps = 0;
    KmtQueryAdapterInfo info = {};
    info.adapter = opened.adapter;
    info.type = kKmtWddm27Caps;
    info.data = &caps;
    info.data_size = sizeof caps;
    LONG status = query(&info);
    KmtCloseAdapter closing = {};
    closing.adapter = opened.adapter;
    close(&closing);
    if (status < 0) {
        return Scheduling::Unknown;
    }
    if ((caps & 1u) == 0) {
        return Scheduling::NotSupported;
    }
    return (caps & 2u) != 0 ? Scheduling::Enabled : Scheduling::Disabled;
}

// Checks what a capability parameter map says about Frame Generation on this device.
AckeeNgxStatus check_fg_available(NVSDK_NGX_Parameter *params, char *err, size_t err_len) {
    int needs_driver = 0;
    if (NVSDK_NGX_SUCCEED(NVSDK_NGX_Parameter_GetI(
            params, NVSDK_NGX_Parameter_FrameGeneration_NeedsUpdatedDriver, &needs_driver)) &&
        needs_driver) {
        unsigned major = 0, minor = 0;
        NVSDK_NGX_Parameter_GetUI(params, NVSDK_NGX_Parameter_FrameGeneration_MinDriverVersionMajor,
                                  &major);
        NVSDK_NGX_Parameter_GetUI(params, NVSDK_NGX_Parameter_FrameGeneration_MinDriverVersionMinor,
                                  &minor);
        write_error(err, err_len, "DLSS Frame Generation needs NVIDIA driver %u.%u or newer",
                    major, minor);
        return ACKEE_NGX_UNAVAILABLE;
    }
    int available = 0;
    if (NVSDK_NGX_FAILED(NVSDK_NGX_Parameter_GetI(
            params, NVSDK_NGX_Parameter_FrameGeneration_Available, &available)) ||
        !available) {
        int init = 0;
        NVSDK_NGX_Parameter_GetI(params, NVSDK_NGX_Parameter_FrameGeneration_FeatureInitResult,
                                 &init);
        write_error(err, err_len,
                    "NGX reports DLSS Frame Generation unavailable on this GPU (feature init "
                    "result %s); it needs an RTX 40 series GPU or later, Windows 10 20H1 or "
                    "later, and nvngx_dlssg.dll beside ackee_ngx.dll or the executable",
                    result_name(static_cast<NVSDK_NGX_Result>(init)).c_str());
        return ACKEE_NGX_UNAVAILABLE;
    }
    return ACKEE_NGX_OK;
}

// Sets a Frame Generation feature's creation parameters on its own map.
void set_fg_create(NVSDK_NGX_Parameter *params, const AckeeNgxFgCreate &desc) {
    NVSDK_NGX_Parameter_SetUI(params, NVSDK_NGX_Parameter_CreationNodeMask, 1);
    NVSDK_NGX_Parameter_SetUI(params, NVSDK_NGX_Parameter_VisibilityNodeMask, 1);
    NVSDK_NGX_Parameter_SetUI(params, NVSDK_NGX_Parameter_Width, desc.output_width);
    NVSDK_NGX_Parameter_SetUI(params, NVSDK_NGX_Parameter_Height, desc.output_height);
    NVSDK_NGX_Parameter_SetUI(params, NVSDK_NGX_DLSSG_Parameter_Width, desc.output_width);
    NVSDK_NGX_Parameter_SetUI(params, NVSDK_NGX_DLSSG_Parameter_Height, desc.output_height);
    NVSDK_NGX_Parameter_SetUI(params, NVSDK_NGX_DLSSG_Parameter_BackbufferFormat,
                              desc.backbuffer_format);
    NVSDK_NGX_Parameter_SetUI(params, NVSDK_NGX_DLSSG_Parameter_InternalWidth, desc.render_width);
    NVSDK_NGX_Parameter_SetUI(params, NVSDK_NGX_DLSSG_Parameter_InternalHeight,
                              desc.render_height);
    NVSDK_NGX_Parameter_SetUI(params, NVSDK_NGX_DLSSG_Parameter_DynamicResolution,
                              desc.dynamic_resolution != 0 ? 1u : 0u);
    NVSDK_NGX_Parameter_SetI(params, NVSDK_NGX_Parameter_FreeMemOnReleaseFeature, 1);
}

// The evaluation parameters NGX's helpers take, from Ackee's frame. The helpers hand NGX
// pointers to the matrices inside the structure, so it must outlive the evaluation's recording.
NVSDK_NGX_DLSSG_Opt_Eval_Params fg_eval_params(const AckeeNgxFgFrame &frame) {
    NVSDK_NGX_DLSSG_Opt_Eval_Params params = {};
    params.multiFrameCount = 1;
    params.multiFrameIndex = 1;
    std::memcpy(params.cameraViewToClip, frame.view_to_clip, sizeof params.cameraViewToClip);
    std::memcpy(params.clipToCameraView, frame.clip_to_view, sizeof params.clipToCameraView);
    std::memcpy(params.clipToPrevClip, frame.clip_to_prev_clip, sizeof params.clipToPrevClip);
    std::memcpy(params.prevClipToClip, frame.prev_clip_to_clip, sizeof params.prevClipToClip);
    // No lens distortion: the identity.
    for (int i = 0; i < 4; ++i) {
        params.clipToLensClip[i][i] = 1.0f;
    }
    params.jitterOffset[0] = frame.jitter_x;
    params.jitterOffset[1] = frame.jitter_y;
    params.mvecScale[0] = frame.motion_scale_x;
    params.mvecScale[1] = frame.motion_scale_y;
    for (int i = 0; i < 3; ++i) {
        params.cameraPos[i] = frame.camera_position[i];
        params.cameraUp[i] = frame.camera_up[i];
        params.cameraRight[i] = frame.camera_right[i];
        params.cameraFwd[i] = frame.camera_forward[i];
    }
    params.cameraNear = frame.near_plane;
    params.cameraFar = frame.far_plane;
    params.cameraFOV = frame.vertical_fov;
    params.cameraAspectRatio = frame.aspect_ratio;
    params.colorBuffersHDR = frame.colour_hdr != 0;
    params.depthInverted = frame.depth_inverted != 0;
    // The engine's motion is dense: it carries the camera's motion as well as objects'.
    params.cameraMotionIncluded = true;
    params.reset = frame.reset != 0;
    params.automodeOverrideReset = false;
    params.notRenderingGameFrames = frame.not_rendering_game_frames != 0;
    params.orthoProjection = frame.orthographic != 0;
    // No motion vector is ever "invalid": the value is one no texture holds.
    params.motionVectorsInvalidValue = FLT_MAX;
    params.motionVectorsDilated = false;
    params.menuDetectionEnabled = false;
    params.mvecsSubrectSize.Width = frame.render_width;
    params.mvecsSubrectSize.Height = frame.render_height;
    params.depthSubrectSize.Width = frame.render_width;
    params.depthSubrectSize.Height = frame.render_height;
    return params;
}

// ---- D3D12 evaluations, recorded into a given list ------------------------------------------
//
// Each records one evaluation into `list` and nothing else: the submitting entry points (interface
// 1 to 3) call them on the context's own list and execute it, and the interface-6 ones on the
// caller's list, which the caller executes.

NVSDK_NGX_Result d3d12_record_dlss(D3d12Context *ctx, ID3D12GraphicsCommandList *list,
                                   void *feature, void *colour, void *depth, void *motion,
                                   void *exposure, void *output, const AckeeNgxDlssFrame &frame) {
    NVSDK_NGX_D3D12_DLSS_Eval_Params params = {};
    params.Feature.pInColor = static_cast<ID3D12Resource *>(colour);
    params.Feature.pInOutput = static_cast<ID3D12Resource *>(output);
    params.pInDepth = static_cast<ID3D12Resource *>(depth);
    params.pInMotionVectors = static_cast<ID3D12Resource *>(motion);
    params.pInExposureTexture = static_cast<ID3D12Resource *>(exposure);
    params.InJitterOffsetX = frame.jitter_x;
    params.InJitterOffsetY = frame.jitter_y;
    params.InMVScaleX = frame.motion_scale_x;
    params.InMVScaleY = frame.motion_scale_y;
    params.InRenderSubrectDimensions.Width = frame.render_width;
    params.InRenderSubrectDimensions.Height = frame.render_height;
    params.InReset = frame.reset;
    params.InFrameTimeDeltaInMsec = frame.frame_time_ms;
    params.InPreExposure = frame.pre_exposure;
    params.InExposureScale = 1.0f;
    return NGX_D3D12_EVALUATE_DLSS_EXT(list, static_cast<NVSDK_NGX_Handle *>(feature),
                                       ctx->params, &params);
}

bool rr_images_given(const AckeeNgxD3d12RrImages *images) {
    return images != nullptr && images->colour != nullptr && images->depth != nullptr &&
           images->motion != nullptr && images->output != nullptr &&
           images->diffuse_albedo != nullptr && images->specular_albedo != nullptr &&
           images->normals != nullptr;
}

NVSDK_NGX_Result d3d12_record_rr(D3d12Context *ctx, ID3D12GraphicsCommandList *list,
                                 void *feature, const AckeeNgxD3d12RrImages &images,
                                 const AckeeNgxRrFrame &frame) {
    auto resource = [](void *pointer) { return static_cast<ID3D12Resource *>(pointer); };
    // The matrices are read while the evaluation is recorded, so copies on the stack serve.
    float world_to_view[16];
    float view_to_clip[16];
    std::memcpy(world_to_view, frame.world_to_view, sizeof world_to_view);
    std::memcpy(view_to_clip, frame.view_to_clip, sizeof view_to_clip);

    NVSDK_NGX_D3D12_DLSSD_Eval_Params params = {};
    params.pInColor = resource(images.colour);
    params.pInOutput = resource(images.output);
    params.pInDepth = resource(images.depth);
    params.pInMotionVectors = resource(images.motion);
    params.pInDiffuseAlbedo = resource(images.diffuse_albedo);
    params.pInSpecularAlbedo = resource(images.specular_albedo);
    params.pInNormals = resource(images.normals);
    params.pInRoughness = resource(images.roughness);
    params.pInSpecularHitDistance = resource(images.specular_hit_distance);
    params.pInMotionVectorsReflections = resource(images.specular_motion);
    params.InJitterOffsetX = frame.base.jitter_x;
    params.InJitterOffsetY = frame.base.jitter_y;
    params.InMVScaleX = frame.base.motion_scale_x;
    params.InMVScaleY = frame.base.motion_scale_y;
    params.InRenderSubrectDimensions.Width = frame.base.render_width;
    params.InRenderSubrectDimensions.Height = frame.base.render_height;
    params.InReset = frame.base.reset;
    params.InFrameTimeDeltaInMsec = frame.base.frame_time_ms;
    params.InPreExposure = frame.base.pre_exposure;
    params.InExposureScale = 1.0f;
    if (frame.has_matrices) {
        params.pInWorldToViewMatrix = world_to_view;
        params.pInViewToClipMatrix = view_to_clip;
    }
    return NGX_D3D12_EVALUATE_DLSSD_EXT(list, static_cast<NVSDK_NGX_Handle *>(feature),
                                        ctx->params, &params);
}

bool fg_images_given(const AckeeNgxD3d12FgImages *images) {
    return images != nullptr && images->backbuffer != nullptr && images->depth != nullptr &&
           images->motion != nullptr && images->output != nullptr;
}

NVSDK_NGX_Result d3d12_record_fg(ID3D12GraphicsCommandList *list, FgFeature *fg,
                                 const AckeeNgxD3d12FgImages &images,
                                 const AckeeNgxFgFrame &frame) {
    auto resource = [](void *pointer) { return static_cast<ID3D12Resource *>(pointer); };
    NVSDK_NGX_D3D12_DLSSG_Eval_Params params = {};
    params.pBackbuffer = resource(images.backbuffer);
    params.pDepth = resource(images.depth);
    params.pMVecs = resource(images.motion);
    params.pHudless = resource(images.hudless);
    params.pUI = resource(images.ui);
    params.pOutputInterpFrame = resource(images.output);
    NVSDK_NGX_DLSSG_Opt_Eval_Params options = fg_eval_params(frame);
    return NGX_D3D12_EVALUATE_DLSSG(list, fg->handle, fg->params, &params, &options);
}

} // namespace

extern "C" {

uint32_t ackee_ngx_impl_version(void) { return ACKEE_NGX_INTERFACE_VERSION; }

AckeeNgxStatus ackee_ngx_impl_set_project_id(const char *project_id, char *err, size_t err_len) {
    if (project_id == nullptr) {
        write_error(err, err_len, "a null project id");
        return ACKEE_NGX_INVALID;
    }
    if (!is_project_id(project_id)) {
        write_error(err, err_len,
                    "'%.64s' is not a project id (8-4-4-4-12 hexadecimal digits, like %s)",
                    project_id, kDefaultProjectId);
        return ACKEE_NGX_INVALID;
    }
    AcquireSRWLockExclusive(&g_project_lock);
    std::memcpy(g_project_id.text, project_id, sizeof g_project_id.text);
    ReleaseSRWLockExclusive(&g_project_lock);
    return ACKEE_NGX_OK;
}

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
            if (!unpark_d3d12(d3d_device)) {
                const ProjectId project = current_project_id();
                NVSDK_NGX_Result result = NVSDK_NGX_D3D12_Init_with_ProjectID(
                    project.text, NVSDK_NGX_ENGINE_TYPE_CUSTOM, engine_version, data_path,
                    d3d_device, &common_info().info, NVSDK_NGX_Version_API);
                if (NVSDK_NGX_FAILED(result)) {
                    write_error(err, err_len, "NVSDK_NGX_D3D12_Init_with_ProjectID failed: %s",
                                result_name(result).c_str());
                    release_device(device);
                    return ngx_status(result);
                }
            }
            g_d3d12_live += 1;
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

AckeeNgxStatus ackee_ngx_impl_d3d12_create_dlss_preset(void *context,
                                                       const AckeeNgxDlssCreate *desc,
                                                       uint32_t preset, void **out_feature,
                                                       char *err, size_t err_len) {
    if (context == nullptr || desc == nullptr || out_feature == nullptr) {
        write_error(err, err_len, "a null context, description or output");
        return ACKEE_NGX_INVALID;
    }
    *out_feature = nullptr;
    if (preset > kMaxPreset) {
        write_error(err, err_len, "%u is not a DLSS render preset (0 to %u)", preset, kMaxPreset);
        return ACKEE_NGX_INVALID;
    }
    auto *ctx = static_cast<D3d12Context *>(context);
    AckeeNgxStatus status = d3d12_begin(ctx, err, err_len);
    if (status != ACKEE_NGX_OK) {
        return status;
    }
    set_sr_preset(ctx->params, desc->quality, preset);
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

AckeeNgxStatus ackee_ngx_impl_d3d12_create_dlss(void *context, const AckeeNgxDlssCreate *desc,
                                                void **out_feature, char *err, size_t err_len) {
    return ackee_ngx_impl_d3d12_create_dlss_preset(context, desc, ACKEE_NGX_PRESET_DEFAULT,
                                                   out_feature, err, err_len);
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
    NVSDK_NGX_Result result =
        d3d12_record_dlss(ctx, ctx->list, feature, colour, depth, motion, exposure, output, *frame);
    status = d3d12_submit(ctx, err, err_len);
    if (NVSDK_NGX_FAILED(result)) {
        write_error(err, err_len, "NGX_D3D12_EVALUATE_DLSS_EXT failed: %s",
                    result_name(result).c_str());
        return ngx_status(result);
    }
    return status;
}

AckeeNgxStatus ackee_ngx_impl_d3d12_evaluate_dlss_on_list(void *context, void *command_list,
                                                          void *feature, void *colour,
                                                          void *depth, void *motion,
                                                          void *exposure, void *output,
                                                          const AckeeNgxDlssFrame *frame,
                                                          char *err, size_t err_len) {
    if (context == nullptr || command_list == nullptr || feature == nullptr ||
        colour == nullptr || depth == nullptr || motion == nullptr || output == nullptr ||
        frame == nullptr) {
        write_error(err, err_len, "a null context, command list, feature, image or frame");
        return ACKEE_NGX_INVALID;
    }
    auto *ctx = static_cast<D3d12Context *>(context);
    NVSDK_NGX_Result result =
        d3d12_record_dlss(ctx, static_cast<ID3D12GraphicsCommandList *>(command_list), feature,
                          colour, depth, motion, exposure, output, *frame);
    if (NVSDK_NGX_FAILED(result)) {
        write_error(err, err_len, "NGX_D3D12_EVALUATE_DLSS_EXT failed: %s",
                    result_name(result).c_str());
        return ngx_status(result);
    }
    return ACKEE_NGX_OK;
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
    // NGX may reuse its answer's storage for the next query, so each list is copied before the
    // next is asked for. Super Resolution's must be there; the later features' lists are added
    // when NGX has them.
    const ProjectId project = current_project_id();
    ExtensionCopy *copies[kVulkanFeatureCount] = {};
    unsigned copied = 0;
    AckeeNgxStatus status = ACKEE_NGX_OK;
    for (NVSDK_NGX_Feature feature : kVulkanFeatures) {
        NVSDK_NGX_FeatureDiscoveryInfo info =
            discovery_info(common_info().directory, feature, project);
        uint32_t count = 0;
        VkExtensionProperties *extensions = nullptr;
        NVSDK_NGX_Result result =
            NVSDK_NGX_VULKAN_GetFeatureInstanceExtensionRequirements(&info, &count, &extensions);
        if (NVSDK_NGX_FAILED(result)) {
            if (feature == NVSDK_NGX_Feature_SuperSampling) {
                write_error(err, err_len,
                            "NVSDK_NGX_VULKAN_GetFeatureInstanceExtensionRequirements failed: %s",
                            result_name(result).c_str());
                status = ngx_status(result);
                break;
            }
            count = 0;
        }
        copies[copied++] = new ExtensionCopy(extensions, count);
    }
    if (status == ACKEE_NGX_OK) {
        status = write_extensions(copies, copied, out, out_len, needed);
    }
    for (unsigned i = 0; i < copied; ++i) {
        delete copies[i];
    }
    return status;
}

AckeeNgxStatus ackee_ngx_impl_vulkan_device_extensions(void *instance, void *physical_device,
                                                       char *out, size_t out_len,
                                                       size_t *needed, char *err,
                                                       size_t err_len) {
    if (instance == nullptr || physical_device == nullptr) {
        write_error(err, err_len, "a null instance or physical device");
        return ACKEE_NGX_INVALID;
    }
    const ProjectId project = current_project_id();
    ExtensionCopy *copies[kVulkanFeatureCount] = {};
    unsigned copied = 0;
    AckeeNgxStatus status = ACKEE_NGX_OK;
    for (NVSDK_NGX_Feature feature : kVulkanFeatures) {
        NVSDK_NGX_FeatureDiscoveryInfo info =
            discovery_info(common_info().directory, feature, project);
        uint32_t count = 0;
        VkExtensionProperties *extensions = nullptr;
        NVSDK_NGX_Result result = NVSDK_NGX_VULKAN_GetFeatureDeviceExtensionRequirements(
            static_cast<VkInstance>(instance), static_cast<VkPhysicalDevice>(physical_device),
            &info, &count, &extensions);
        if (NVSDK_NGX_FAILED(result)) {
            if (feature == NVSDK_NGX_Feature_SuperSampling) {
                write_error(err, err_len,
                            "NVSDK_NGX_VULKAN_GetFeatureDeviceExtensionRequirements failed: %s",
                            result_name(result).c_str());
                status = ngx_status(result);
                break;
            }
            count = 0;
        }
        copies[copied++] = new ExtensionCopy(extensions, count);
    }
    if (status == ACKEE_NGX_OK) {
        status = write_extensions(copies, copied, out, out_len, needed);
    }
    for (unsigned i = 0; i < copied; ++i) {
        delete copies[i];
    }
    return status;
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
            const ProjectId project = current_project_id();
            NVSDK_NGX_Result result = NVSDK_NGX_VULKAN_Init_with_ProjectID(
                project.text, NVSDK_NGX_ENGINE_TYPE_CUSTOM, engine_version, data_path,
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

AckeeNgxStatus ackee_ngx_impl_vulkan_create_dlss_preset(void *context, void *command_buffer,
                                                        const AckeeNgxDlssCreate *desc,
                                                        uint32_t preset, void **out_feature,
                                                        char *err, size_t err_len) {
    if (context == nullptr || command_buffer == nullptr || desc == nullptr ||
        out_feature == nullptr) {
        write_error(err, err_len, "a null context, command buffer, description or output");
        return ACKEE_NGX_INVALID;
    }
    *out_feature = nullptr;
    if (preset > kMaxPreset) {
        write_error(err, err_len, "%u is not a DLSS render preset (0 to %u)", preset, kMaxPreset);
        return ACKEE_NGX_INVALID;
    }
    auto *ctx = static_cast<VulkanContext *>(context);
    set_sr_preset(ctx->params, desc->quality, preset);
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

AckeeNgxStatus ackee_ngx_impl_vulkan_create_dlss(void *context, void *command_buffer,
                                                 const AckeeNgxDlssCreate *desc,
                                                 void **out_feature, char *err, size_t err_len) {
    return ackee_ngx_impl_vulkan_create_dlss_preset(context, command_buffer, desc,
                                                    ACKEE_NGX_PRESET_DEFAULT, out_feature, err,
                                                    err_len);
}

AckeeNgxStatus ackee_ngx_impl_dlss_vram(void *context, uint64_t *out_bytes, char *err,
                                        size_t err_len) {
    if (context == nullptr || out_bytes == nullptr) {
        write_error(err, err_len, "a null context or output");
        return ACKEE_NGX_INVALID;
    }
    *out_bytes = 0;
    auto *ctx = static_cast<Context *>(context);
    unsigned long long bytes = 0;
    NVSDK_NGX_Result result = NGX_DLSS_GET_STATS(ctx->params, &bytes);
    if (NVSDK_NGX_FAILED(result)) {
        write_error(err, err_len, "NGX_DLSS_GET_STATS failed: %s", result_name(result).c_str());
        return ACKEE_NGX_UNAVAILABLE;
    }
    *out_bytes = bytes;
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

// ---- Ray Reconstruction ---------------------------------------------------------------------

AckeeNgxStatus ackee_ngx_impl_rr_available(void *context, char *err, size_t err_len) {
    if (context == nullptr) {
        write_error(err, err_len, "a null context");
        return ACKEE_NGX_INVALID;
    }
    return check_rr_available(static_cast<Context *>(context)->params, err, err_len);
}

AckeeNgxStatus ackee_ngx_impl_rr_optimal_settings(void *context, uint32_t output_width,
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
        out->render_width = out->min_width = out->max_width = output_width;
        out->render_height = out->min_height = out->max_height = output_height;
        return ACKEE_NGX_OK;
    }
    float sharpness = 0.0f;
    NVSDK_NGX_Result result = NGX_DLSSD_GET_OPTIMAL_SETTINGS(
        ctx->params, output_width, output_height, perf_quality(quality), &out->render_width,
        &out->render_height, &out->max_width, &out->max_height, &out->min_width,
        &out->min_height, &sharpness);
    if (NVSDK_NGX_FAILED(result)) {
        write_error(err, err_len, "NGX_DLSSD_GET_OPTIMAL_SETTINGS failed: %s",
                    result_name(result).c_str());
        return ngx_status(result);
    }
    // No dynamic resolution: whatever range NGX reports, the feature runs at one size.
    out->min_width = out->max_width = out->render_width;
    out->min_height = out->max_height = out->render_height;
    return ACKEE_NGX_OK;
}

AckeeNgxStatus ackee_ngx_impl_d3d12_create_rr(void *context, const AckeeNgxRrCreate *desc,
                                              void **out_feature, char *err, size_t err_len) {
    if (context == nullptr || desc == nullptr || out_feature == nullptr) {
        write_error(err, err_len, "a null context, description or output");
        return ACKEE_NGX_INVALID;
    }
    *out_feature = nullptr;
    auto *ctx = static_cast<D3d12Context *>(context);
    AckeeNgxStatus status = check_rr_available(ctx->params, err, err_len);
    if (status != ACKEE_NGX_OK) {
        return status;
    }
    status = d3d12_begin(ctx, err, err_len);
    if (status != ACKEE_NGX_OK) {
        return status;
    }
    set_rr_preset(ctx->params, desc->quality, desc->preset);
    NVSDK_NGX_DLSSD_Create_Params params = rr_create_params(*desc);
    NVSDK_NGX_Handle *handle = nullptr;
    NVSDK_NGX_Result result =
        NGX_D3D12_CREATE_DLSSD_EXT(ctx->list, 1, 1, &handle, ctx->params, &params);
    status = d3d12_submit(ctx, err, err_len);
    if (NVSDK_NGX_FAILED(result)) {
        write_error(err, err_len, "NGX_D3D12_CREATE_DLSSD_EXT (%ux%u -> %ux%u) failed: %s",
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

AckeeNgxStatus ackee_ngx_impl_d3d12_evaluate_rr(void *context, void *feature,
                                                const AckeeNgxD3d12RrImages *images,
                                                const AckeeNgxRrFrame *frame, char *err,
                                                size_t err_len) {
    if (context == nullptr || feature == nullptr || frame == nullptr ||
        !rr_images_given(images)) {
        write_error(err, err_len, "a null context, feature, frame or required image");
        return ACKEE_NGX_INVALID;
    }
    auto *ctx = static_cast<D3d12Context *>(context);
    AckeeNgxStatus status = d3d12_begin(ctx, err, err_len);
    if (status != ACKEE_NGX_OK) {
        return status;
    }
    NVSDK_NGX_Result result = d3d12_record_rr(ctx, ctx->list, feature, *images, *frame);
    status = d3d12_submit(ctx, err, err_len);
    if (NVSDK_NGX_FAILED(result)) {
        write_error(err, err_len, "NGX_D3D12_EVALUATE_DLSSD_EXT failed: %s",
                    result_name(result).c_str());
        return ngx_status(result);
    }
    return status;
}

AckeeNgxStatus ackee_ngx_impl_d3d12_evaluate_rr_on_list(void *context, void *command_list,
                                                        void *feature,
                                                        const AckeeNgxD3d12RrImages *images,
                                                        const AckeeNgxRrFrame *frame, char *err,
                                                        size_t err_len) {
    if (context == nullptr || command_list == nullptr || feature == nullptr ||
        frame == nullptr || !rr_images_given(images)) {
        write_error(err, err_len,
                    "a null context, command list, feature, frame or required image");
        return ACKEE_NGX_INVALID;
    }
    auto *ctx = static_cast<D3d12Context *>(context);
    NVSDK_NGX_Result result =
        d3d12_record_rr(ctx, static_cast<ID3D12GraphicsCommandList *>(command_list), feature,
                        *images, *frame);
    if (NVSDK_NGX_FAILED(result)) {
        write_error(err, err_len, "NGX_D3D12_EVALUATE_DLSSD_EXT failed: %s",
                    result_name(result).c_str());
        return ngx_status(result);
    }
    return ACKEE_NGX_OK;
}

AckeeNgxStatus ackee_ngx_impl_vulkan_create_rr(void *context, void *command_buffer,
                                               const AckeeNgxRrCreate *desc, void **out_feature,
                                               char *err, size_t err_len) {
    if (context == nullptr || command_buffer == nullptr || desc == nullptr ||
        out_feature == nullptr) {
        write_error(err, err_len, "a null context, command buffer, description or output");
        return ACKEE_NGX_INVALID;
    }
    *out_feature = nullptr;
    auto *ctx = static_cast<VulkanContext *>(context);
    AckeeNgxStatus status = check_rr_available(ctx->params, err, err_len);
    if (status != ACKEE_NGX_OK) {
        return status;
    }
    set_rr_preset(ctx->params, desc->quality, desc->preset);
    NVSDK_NGX_DLSSD_Create_Params params = rr_create_params(*desc);
    NVSDK_NGX_Handle *handle = nullptr;
    NVSDK_NGX_Result result =
        NGX_VULKAN_CREATE_DLSSD_EXT1(ctx->device, static_cast<VkCommandBuffer>(command_buffer),
                                     1, 1, &handle, ctx->params, &params);
    if (NVSDK_NGX_FAILED(result)) {
        write_error(err, err_len, "NGX_VULKAN_CREATE_DLSSD_EXT1 (%ux%u -> %ux%u) failed: %s",
                    desc->render_width, desc->render_height, desc->output_width,
                    desc->output_height, result_name(result).c_str());
        return ngx_status(result);
    }
    *out_feature = handle;
    return ACKEE_NGX_OK;
}

AckeeNgxStatus ackee_ngx_impl_vulkan_evaluate_rr(void *context, void *command_buffer,
                                                 void *feature, const AckeeNgxVkRrImages *images,
                                                 const AckeeNgxRrFrame *frame, char *err,
                                                 size_t err_len) {
    if (context == nullptr || command_buffer == nullptr || feature == nullptr ||
        images == nullptr || frame == nullptr || images->colour == nullptr ||
        images->depth == nullptr || images->motion == nullptr || images->output == nullptr ||
        images->diffuse_albedo == nullptr || images->specular_albedo == nullptr ||
        images->normals == nullptr) {
        write_error(err, err_len,
                    "a null context, command buffer, feature, frame or required image");
        return ACKEE_NGX_INVALID;
    }
    auto *ctx = static_cast<VulkanContext *>(context);
    // Each image NGX is given, or an empty one it is not given.
    struct Optional {
        NVSDK_NGX_Resource_VK resource = {};
        NVSDK_NGX_Resource_VK *pointer = nullptr;
        explicit Optional(const AckeeNgxVkImage *image) {
            if (image != nullptr) {
                resource = vk_resource(*image);
                pointer = &resource;
            }
        }
        Optional(const Optional &) = delete;
        Optional &operator=(const Optional &) = delete;
    };
    Optional colour(images->colour);
    Optional depth(images->depth);
    Optional motion(images->motion);
    Optional output(images->output);
    Optional diffuse_albedo(images->diffuse_albedo);
    Optional specular_albedo(images->specular_albedo);
    Optional normals(images->normals);
    Optional roughness(images->roughness);
    Optional specular_hit_distance(images->specular_hit_distance);
    Optional specular_motion(images->specular_motion);
    float world_to_view[16];
    float view_to_clip[16];
    std::memcpy(world_to_view, frame->world_to_view, sizeof world_to_view);
    std::memcpy(view_to_clip, frame->view_to_clip, sizeof view_to_clip);

    NVSDK_NGX_VK_DLSSD_Eval_Params params = {};
    params.pInColor = colour.pointer;
    params.pInOutput = output.pointer;
    params.pInDepth = depth.pointer;
    params.pInMotionVectors = motion.pointer;
    params.pInDiffuseAlbedo = diffuse_albedo.pointer;
    params.pInSpecularAlbedo = specular_albedo.pointer;
    params.pInNormals = normals.pointer;
    params.pInRoughness = roughness.pointer;
    params.pInSpecularHitDistance = specular_hit_distance.pointer;
    params.pInMotionVectorsReflections = specular_motion.pointer;
    params.InJitterOffsetX = frame->base.jitter_x;
    params.InJitterOffsetY = frame->base.jitter_y;
    params.InMVScaleX = frame->base.motion_scale_x;
    params.InMVScaleY = frame->base.motion_scale_y;
    params.InRenderSubrectDimensions.Width = frame->base.render_width;
    params.InRenderSubrectDimensions.Height = frame->base.render_height;
    params.InReset = frame->base.reset;
    params.InFrameTimeDeltaInMsec = frame->base.frame_time_ms;
    params.InPreExposure = frame->base.pre_exposure;
    params.InExposureScale = 1.0f;
    if (frame->has_matrices) {
        params.pInWorldToViewMatrix = world_to_view;
        params.pInViewToClipMatrix = view_to_clip;
    }
    NVSDK_NGX_Result result = NGX_VULKAN_EVALUATE_DLSSD_EXT(
        static_cast<VkCommandBuffer>(command_buffer), static_cast<NVSDK_NGX_Handle *>(feature),
        ctx->params, &params);
    if (NVSDK_NGX_FAILED(result)) {
        write_error(err, err_len, "NGX_VULKAN_EVALUATE_DLSSD_EXT failed: %s",
                    result_name(result).c_str());
        return ngx_status(result);
    }
    return ACKEE_NGX_OK;
}

// ---- Frame Generation -----------------------------------------------------------------------

AckeeNgxStatus ackee_ngx_impl_fg_available(void *context, const uint8_t *adapter_luid,
                                           char *err, size_t err_len) {
    if (context == nullptr) {
        write_error(err, err_len, "a null context");
        return ACKEE_NGX_INVALID;
    }
    auto *ctx = static_cast<Context *>(context);
    bool have_luid = false;
    LUID luid = {};
    if (adapter_luid != nullptr) {
        std::memcpy(&luid, adapter_luid, sizeof luid);
        have_luid = true;
    } else if (!ctx->vulkan) {
        luid = static_cast<D3d12Context *>(ctx)->device->GetAdapterLuid();
        have_luid = true;
    }
    if (have_luid) {
        switch (hardware_scheduling(luid)) {
        case Scheduling::Disabled:
            write_error(err, err_len,
                        "DLSS Frame Generation needs hardware-accelerated GPU scheduling, which "
                        "is off (Windows Settings > System > Display > Graphics > Change default "
                        "graphics settings; a restart is needed after turning it on)");
            return ACKEE_NGX_UNAVAILABLE;
        case Scheduling::NotSupported:
            write_error(err, err_len,
                        "DLSS Frame Generation needs hardware-accelerated GPU scheduling, which "
                        "this GPU and driver do not support");
            return ACKEE_NGX_UNAVAILABLE;
        case Scheduling::Enabled:
        case Scheduling::Unknown:
            break;
        }
    }
    return check_fg_available(ctx->params, err, err_len);
}

AckeeNgxStatus ackee_ngx_impl_d3d12_create_fg(void *context, const AckeeNgxFgCreate *desc,
                                              void **out_feature, char *err, size_t err_len) {
    if (context == nullptr || desc == nullptr || out_feature == nullptr) {
        write_error(err, err_len, "a null context, description or output");
        return ACKEE_NGX_INVALID;
    }
    *out_feature = nullptr;
    auto *ctx = static_cast<D3d12Context *>(context);
    AckeeNgxStatus status = check_fg_available(ctx->params, err, err_len);
    if (status != ACKEE_NGX_OK) {
        return status;
    }
    auto *feature = new FgFeature();
    NVSDK_NGX_Result result = NVSDK_NGX_D3D12_AllocateParameters(&feature->params);
    if (NVSDK_NGX_FAILED(result)) {
        write_error(err, err_len, "NVSDK_NGX_D3D12_AllocateParameters failed: %s",
                    result_name(result).c_str());
        delete feature;
        return ngx_status(result);
    }
    status = d3d12_begin(ctx, err, err_len);
    if (status != ACKEE_NGX_OK) {
        NVSDK_NGX_D3D12_DestroyParameters(feature->params);
        delete feature;
        return status;
    }
    set_fg_create(feature->params, *desc);
    result = NVSDK_NGX_D3D12_CreateFeature(ctx->list, NVSDK_NGX_Feature_FrameGeneration,
                                           feature->params, &feature->handle);
    status = d3d12_submit(ctx, err, err_len);
    if (NVSDK_NGX_FAILED(result)) {
        write_error(err, err_len,
                    "creating DLSS Frame Generation (%ux%u, depth and motion %ux%u, format %u) "
                    "failed: %s",
                    desc->output_width, desc->output_height, desc->render_width,
                    desc->render_height, desc->backbuffer_format, result_name(result).c_str());
        d3d12_wait(ctx, ctx->fence_value);
        NVSDK_NGX_D3D12_DestroyParameters(feature->params);
        delete feature;
        return ngx_status(result);
    }
    d3d12_wait(ctx, ctx->fence_value);
    if (status != ACKEE_NGX_OK) {
        NVSDK_NGX_D3D12_ReleaseFeature(feature->handle);
        NVSDK_NGX_D3D12_DestroyParameters(feature->params);
        delete feature;
        return status;
    }
    *out_feature = feature;
    return ACKEE_NGX_OK;
}

AckeeNgxStatus ackee_ngx_impl_d3d12_evaluate_fg(void *context, void *feature,
                                                const AckeeNgxD3d12FgImages *images,
                                                const AckeeNgxFgFrame *frame, char *err,
                                                size_t err_len) {
    if (context == nullptr || feature == nullptr || frame == nullptr ||
        !fg_images_given(images)) {
        write_error(err, err_len, "a null context, feature, frame or required image");
        return ACKEE_NGX_INVALID;
    }
    auto *ctx = static_cast<D3d12Context *>(context);
    auto *fg = static_cast<FgFeature *>(feature);
    AckeeNgxStatus status = d3d12_begin(ctx, err, err_len);
    if (status != ACKEE_NGX_OK) {
        return status;
    }
    NVSDK_NGX_Result result = d3d12_record_fg(ctx->list, fg, *images, *frame);
    status = d3d12_submit(ctx, err, err_len);
    if (NVSDK_NGX_FAILED(result)) {
        write_error(err, err_len, "NGX_D3D12_EVALUATE_DLSSG failed: %s",
                    result_name(result).c_str());
        return ngx_status(result);
    }
    return status;
}

AckeeNgxStatus ackee_ngx_impl_d3d12_evaluate_fg_on_list(void *context, void *command_list,
                                                        void *feature,
                                                        const AckeeNgxD3d12FgImages *images,
                                                        const AckeeNgxFgFrame *frame, char *err,
                                                        size_t err_len) {
    if (context == nullptr || command_list == nullptr || feature == nullptr ||
        frame == nullptr || !fg_images_given(images)) {
        write_error(err, err_len,
                    "a null context, command list, feature, frame or required image");
        return ACKEE_NGX_INVALID;
    }
    NVSDK_NGX_Result result =
        d3d12_record_fg(static_cast<ID3D12GraphicsCommandList *>(command_list),
                        static_cast<FgFeature *>(feature), *images, *frame);
    if (NVSDK_NGX_FAILED(result)) {
        write_error(err, err_len, "NGX_D3D12_EVALUATE_DLSSG failed: %s",
                    result_name(result).c_str());
        return ngx_status(result);
    }
    return ACKEE_NGX_OK;
}

void ackee_ngx_impl_d3d12_release_fg(void *context, void *feature) {
    if (context == nullptr || feature == nullptr) {
        return;
    }
    auto *ctx = static_cast<D3d12Context *>(context);
    auto *fg = static_cast<FgFeature *>(feature);
    d3d12_wait(ctx, ctx->fence_value);
    NVSDK_NGX_D3D12_ReleaseFeature(fg->handle);
    NVSDK_NGX_D3D12_DestroyParameters(fg->params);
    delete fg;
}

AckeeNgxStatus ackee_ngx_impl_vulkan_create_fg(void *context, void *command_buffer,
                                               const AckeeNgxFgCreate *desc, void **out_feature,
                                               char *err, size_t err_len) {
    if (context == nullptr || command_buffer == nullptr || desc == nullptr ||
        out_feature == nullptr) {
        write_error(err, err_len, "a null context, command buffer, description or output");
        return ACKEE_NGX_INVALID;
    }
    *out_feature = nullptr;
    auto *ctx = static_cast<VulkanContext *>(context);
    AckeeNgxStatus status = check_fg_available(ctx->params, err, err_len);
    if (status != ACKEE_NGX_OK) {
        return status;
    }
    auto *feature = new FgFeature();
    NVSDK_NGX_Result result = NVSDK_NGX_VULKAN_AllocateParameters(&feature->params);
    if (NVSDK_NGX_FAILED(result)) {
        write_error(err, err_len, "NVSDK_NGX_VULKAN_AllocateParameters failed: %s",
                    result_name(result).c_str());
        delete feature;
        return ngx_status(result);
    }
    set_fg_create(feature->params, *desc);
    result = NVSDK_NGX_VULKAN_CreateFeature1(ctx->device,
                                             static_cast<VkCommandBuffer>(command_buffer),
                                             NVSDK_NGX_Feature_FrameGeneration, feature->params,
                                             &feature->handle);
    if (NVSDK_NGX_FAILED(result)) {
        write_error(err, err_len,
                    "creating DLSS Frame Generation (%ux%u, depth and motion %ux%u, format %u) "
                    "failed: %s",
                    desc->output_width, desc->output_height, desc->render_width,
                    desc->render_height, desc->backbuffer_format, result_name(result).c_str());
        NVSDK_NGX_VULKAN_DestroyParameters(feature->params);
        delete feature;
        return ngx_status(result);
    }
    *out_feature = feature;
    return ACKEE_NGX_OK;
}

AckeeNgxStatus ackee_ngx_impl_vulkan_evaluate_fg(void *context, void *command_buffer,
                                                 void *feature, const AckeeNgxVkFgImages *images,
                                                 const AckeeNgxFgFrame *frame, char *err,
                                                 size_t err_len) {
    if (context == nullptr || command_buffer == nullptr || feature == nullptr ||
        images == nullptr || frame == nullptr || images->backbuffer == nullptr ||
        images->depth == nullptr || images->motion == nullptr || images->output == nullptr) {
        write_error(err, err_len,
                    "a null context, command buffer, feature, frame or required image");
        return ACKEE_NGX_INVALID;
    }
    auto *fg = static_cast<FgFeature *>(feature);
    // Each image NGX is given, or an empty one it is not given.
    struct Optional {
        NVSDK_NGX_Resource_VK resource = {};
        NVSDK_NGX_Resource_VK *pointer = nullptr;
        explicit Optional(const AckeeNgxVkImage *image) {
            if (image != nullptr) {
                resource = vk_resource(*image);
                pointer = &resource;
            }
        }
        Optional(const Optional &) = delete;
        Optional &operator=(const Optional &) = delete;
    };
    Optional backbuffer(images->backbuffer);
    Optional depth(images->depth);
    Optional motion(images->motion);
    Optional output(images->output);
    Optional hudless(images->hudless);
    Optional ui(images->ui);
    NVSDK_NGX_VK_DLSSG_Eval_Params params = {};
    params.pBackbuffer = backbuffer.pointer;
    params.pDepth = depth.pointer;
    params.pMVecs = motion.pointer;
    params.pHudless = hudless.pointer;
    params.pUI = ui.pointer;
    params.pOutputInterpFrame = output.pointer;
    NVSDK_NGX_DLSSG_Opt_Eval_Params options = fg_eval_params(*frame);
    NVSDK_NGX_Result result = NGX_VK_EVALUATE_DLSSG(static_cast<VkCommandBuffer>(command_buffer),
                                                    fg->handle, fg->params, &params, &options);
    if (NVSDK_NGX_FAILED(result)) {
        write_error(err, err_len, "NGX_VK_EVALUATE_DLSSG failed: %s",
                    result_name(result).c_str());
        return ngx_status(result);
    }
    return ACKEE_NGX_OK;
}

void ackee_ngx_impl_vulkan_release_fg(void *context, void *feature) {
    if (context == nullptr || feature == nullptr) {
        return;
    }
    auto *fg = static_cast<FgFeature *>(feature);
    NVSDK_NGX_VULKAN_ReleaseFeature(fg->handle);
    NVSDK_NGX_VULKAN_DestroyParameters(fg->params);
    delete fg;
}

} // extern "C"
