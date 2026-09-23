/*
 * The handful of Vulkan declarations NVIDIA's NGX Vulkan headers refer to, so the shim builds
 * without a Vulkan SDK installed. They follow the Vulkan ABI (vulkan_core.h) exactly: the shim
 * only passes these through to NGX and never calls Vulkan itself.
 */

#ifndef ACKEE_NGX_VK_MIN_H
#define ACKEE_NGX_VK_MIN_H

#include <stdint.h>

#if defined(VULKAN_CORE_H_)
/* The real headers are already in; nothing to declare. */
#else

#if defined(_WIN32)
#define ACKEE_VKAPI_PTR __stdcall
#else
#define ACKEE_VKAPI_PTR
#endif

typedef struct VkInstance_T *VkInstance;
typedef struct VkPhysicalDevice_T *VkPhysicalDevice;
typedef struct VkDevice_T *VkDevice;
typedef struct VkCommandBuffer_T *VkCommandBuffer;
/* Non-dispatchable handles are pointers on 64-bit targets, which are the only ones NGX runs on. */
typedef struct VkImage_T *VkImage;
typedef struct VkImageView_T *VkImageView;
typedef struct VkBuffer_T *VkBuffer;

typedef uint32_t VkFlags;
typedef VkFlags VkImageAspectFlags;
typedef VkFlags VkImageUsageFlags;
typedef VkFlags VkBufferUsageFlags;

typedef enum VkFormat { VK_FORMAT_UNDEFINED = 0, VK_FORMAT_MAX_ENUM = 0x7FFFFFFF } VkFormat;

#define VK_IMAGE_ASPECT_COLOR_BIT 0x00000001u
#define VK_IMAGE_USAGE_STORAGE_BIT 0x00000008u
#define VK_BUFFER_USAGE_STORAGE_TEXEL_BUFFER_BIT 0x00000008u
#define VK_BUFFER_USAGE_STORAGE_BUFFER_BIT 0x00000020u
#define VK_MAX_EXTENSION_NAME_SIZE 256u

typedef struct VkImageSubresourceRange {
    VkImageAspectFlags aspectMask;
    uint32_t baseMipLevel;
    uint32_t levelCount;
    uint32_t baseArrayLayer;
    uint32_t layerCount;
} VkImageSubresourceRange;

typedef struct VkExtensionProperties {
    char extensionName[VK_MAX_EXTENSION_NAME_SIZE];
    uint32_t specVersion;
} VkExtensionProperties;

typedef void(ACKEE_VKAPI_PTR *PFN_vkVoidFunction)(void);
typedef PFN_vkVoidFunction(ACKEE_VKAPI_PTR *PFN_vkGetInstanceProcAddr)(VkInstance instance,
                                                                        const char *pName);
typedef PFN_vkVoidFunction(ACKEE_VKAPI_PTR *PFN_vkGetDeviceProcAddr)(VkDevice device,
                                                                      const char *pName);

#endif /* VULKAN_CORE_H_ */

#endif /* ACKEE_NGX_VK_MIN_H */
