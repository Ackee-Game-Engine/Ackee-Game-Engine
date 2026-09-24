/*
 * What `#include <vulkan/vulkan.h>` finds when the shim is built: NVIDIA's Frame Generation
 * helper for Vulkan (nvsdk_ngx_helpers_dlssg_vk.h) includes the Vulkan header, and the shim
 * builds without a Vulkan SDK installed, so the include resolves here (build.rs puts src/ on the
 * include path ahead of the system's) to the handful of declarations in vk_min.h.
 */

#ifndef ACKEE_NGX_VULKAN_STUB_H
#define ACKEE_NGX_VULKAN_STUB_H

#include "../vk_min.h"

#endif /* ACKEE_NGX_VULKAN_STUB_H */
