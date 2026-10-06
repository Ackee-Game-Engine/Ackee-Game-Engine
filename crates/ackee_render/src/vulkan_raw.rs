//! Raw Vulkan under wgpu-hal that more than one path needs: buffers with a device address and
//! a dedicated allocation of their own, and the global barrier raw builds are fenced with. RTX
//! Mega Geometry ([`crate::mega_geometry`]) and opacity micromaps ([`crate::opacity_micromap`])
//! both build acceleration structures wgpu cannot, from buffers wgpu cannot make.

use ash::vk;
use bytemuck::Pod;

/// What the helpers here need of a raw device: the device, its memory types and the
/// buffer-device-address entry points.
pub(crate) trait RawContext {
    fn device(&self) -> &ash::Device;
    fn memory_properties(&self) -> &vk::PhysicalDeviceMemoryProperties;
    fn buffer_address(&self) -> &ash::khr::buffer_device_address::Device;

    /// The first memory type `bits` allows with every flag in `wanted`.
    fn memory_type(&self, bits: u32, wanted: vk::MemoryPropertyFlags) -> Option<u32> {
        let memory = self.memory_properties();
        (0..memory.memory_type_count).find(|&index| {
            bits & (1 << index) != 0
                && memory.memory_types[index as usize]
                    .property_flags
                    .contains(wanted)
        })
    }
}

#[derive(Clone, Copy)]
pub(crate) struct RawBuffer {
    pub buffer: vk::Buffer,
    pub memory: vk::DeviceMemory,
    pub size: u64,
    pub address: vk::DeviceAddress,
    pub mapped: *mut u8,
}

impl RawBuffer {
    /// The first address at or past the buffer's start aligned to `alignment`.
    pub fn aligned(&self, alignment: u64) -> vk::DeviceAddress {
        self.address.next_multiple_of(alignment.max(1))
    }

    pub fn write<T: Pod>(&self, data: &[T]) {
        let bytes: &[u8] = bytemuck::cast_slice(data);
        assert!(!self.mapped.is_null() && bytes.len() as u64 <= self.size);
        // SAFETY: the buffer is host-visible, coherent and mapped whole, and no GPU work
        // is using it while the host writes.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), self.mapped, bytes.len()) };
    }

    pub fn read<T: Pod>(&self, count: usize) -> Vec<T> {
        assert!(!self.mapped.is_null());
        let mut out = vec![T::zeroed(); count];
        let bytes: &mut [u8] = bytemuck::cast_slice_mut(&mut out);
        assert!(bytes.len() as u64 <= self.size);
        // SAFETY: as for `write`, after the GPU work writing it has finished.
        unsafe { std::ptr::copy_nonoverlapping(self.mapped, bytes.as_mut_ptr(), bytes.len()) };
        out
    }
}

/// A buffer of `size` bytes (plus `slack` for aligning an address inside it) with a device
/// address and its own dedicated allocation; host-visible, coherent and mapped whole where
/// `host` asks, device-local otherwise. Nothing is left behind when it fails.
pub(crate) fn create_buffer(
    ctx: &impl RawContext,
    size: u64,
    slack: u64,
    usage: vk::BufferUsageFlags,
    host: bool,
) -> Result<RawBuffer, String> {
    let device = ctx.device();
    let size = (size + slack).max(16);
    let info = vk::BufferCreateInfo::default()
        .size(size)
        .usage(usage | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS)
        .sharing_mode(vk::SharingMode::EXCLUSIVE);
    // SAFETY: a plain buffer creation on a live device.
    let buffer = unsafe { device.create_buffer(&info, None) }
        .map_err(|error| format!("vkCreateBuffer({size}): {error}"))?;
    // SAFETY: the buffer was just created from this device.
    let requirements = unsafe { device.get_buffer_memory_requirements(buffer) };
    let wanted = if host {
        vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT
    } else {
        vk::MemoryPropertyFlags::DEVICE_LOCAL
    };
    let Some(memory_type) = ctx.memory_type(requirements.memory_type_bits, wanted) else {
        // SAFETY: nothing else holds the buffer.
        unsafe { device.destroy_buffer(buffer, None) };
        return Err(format!("no memory type with {wanted:?}"));
    };
    let mut flags =
        vk::MemoryAllocateFlagsInfo::default().flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS);
    let allocate = vk::MemoryAllocateInfo::default()
        .allocation_size(requirements.size)
        .memory_type_index(memory_type)
        .push_next(&mut flags);
    // SAFETY: a dedicated allocation of a type the buffer accepts.
    let memory = match unsafe { device.allocate_memory(&allocate, None) } {
        Ok(memory) => memory,
        Err(error) => {
            // SAFETY: nothing else holds the buffer.
            unsafe { device.destroy_buffer(buffer, None) };
            return Err(format!("vkAllocateMemory({}): {error}", requirements.size));
        }
    };
    let fail = |message: String| {
        // SAFETY: nothing else holds the buffer or its memory yet.
        unsafe {
            device.destroy_buffer(buffer, None);
            device.free_memory(memory, None);
        }
        Err(message)
    };
    // SAFETY: the memory is fresh, large enough and of an accepted type.
    if let Err(error) = unsafe { device.bind_buffer_memory(buffer, memory, 0) } {
        return fail(format!("vkBindBufferMemory: {error}"));
    }
    let mapped = if host {
        // SAFETY: host-visible memory mapped whole, once.
        match unsafe { device.map_memory(memory, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty()) } {
            Ok(pointer) => pointer.cast::<u8>(),
            Err(error) => return fail(format!("vkMapMemory: {error}")),
        }
    } else {
        std::ptr::null_mut()
    };
    // SAFETY: the buffer is bound to memory allocated with DEVICE_ADDRESS.
    let address = unsafe {
        ctx.buffer_address()
            .get_buffer_device_address(&vk::BufferDeviceAddressInfo::default().buffer(buffer))
    };
    Ok(RawBuffer {
        buffer,
        memory,
        size,
        address,
        mapped,
    })
}

/// Destroys a buffer [`create_buffer`] made, once nothing on the GPU uses it any more.
pub(crate) fn destroy_buffer(ctx: &impl RawContext, buffer: &RawBuffer) {
    let device = ctx.device();
    // SAFETY: the caller has waited for every submission that used the buffer, and it was
    // made by `create_buffer` on this device and is destroyed once.
    unsafe {
        if !buffer.mapped.is_null() {
            device.unmap_memory(buffer.memory);
        }
        device.destroy_buffer(buffer.buffer, None);
        device.free_memory(buffer.memory, None);
    }
}

/// Every write before it visible to every read and write after it, in any stage — micromap
/// and acceleration-structure builds included. Heavy, and what a raw encoder fenced off from
/// the rest of the frame wants at its two ends and between its builds.
pub(crate) fn barrier(ctx: &impl RawContext, cmd: vk::CommandBuffer) {
    let memory = vk::MemoryBarrier::default()
        .src_access_mask(vk::AccessFlags::MEMORY_WRITE)
        .dst_access_mask(vk::AccessFlags::MEMORY_READ | vk::AccessFlags::MEMORY_WRITE);
    // SAFETY: recording into an open command buffer, outside any pass.
    unsafe {
        ctx.device().cmd_pipeline_barrier(
            cmd,
            vk::PipelineStageFlags::ALL_COMMANDS,
            vk::PipelineStageFlags::ALL_COMMANDS,
            vk::DependencyFlags::empty(),
            &[memory],
            &[],
            &[],
        )
    };
}
