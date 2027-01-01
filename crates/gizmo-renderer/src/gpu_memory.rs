//! How much of the GPU's memory there is, and how much of it is taken.
//!
//! wgpu says neither: a program learns that the memory is full from the allocation that fails, which ends it.
//! Vulkan says both where the driver has `VK_EXT_memory_budget` (every desktop's does): what this process may
//! have beside everything else that runs, and what it has. [`GpuMemory::of`] asks.

/// The GPU's own memory as this process sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GpuMemory {
    /// Bytes this process may have: less than the GPU has when other programs hold some of it.
    pub budget: u64,
    /// Bytes it has, whole blocks as the driver gave them.
    pub used: u64,
}

impl GpuMemory {
    /// What `device`'s driver says now: a call into it, some microseconds. `None` where it does not say
    /// (Metal, DirectX 12, a browser, a phone without the extension).
    ///
    /// `GIZMO_GPU_MEMORY_MB` in the environment makes the budget no more than that: a smaller GPU to try a
    /// game on, as far as what asks here goes.
    #[must_use]
    pub fn of(device: &wgpu::Device) -> Option<Self> {
        static CAP: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
        let cap = *CAP.get_or_init(|| {
            let mb = std::env::var("GIZMO_GPU_MEMORY_MB").ok()?;
            Some(mb.trim().parse::<u64>().ok()? << 20)
        });
        let said = asked(device)?;
        Some(Self {
            budget: cap.map_or(said.budget, |cap| said.budget.min(cap)),
            ..said
        })
    }
}

#[cfg(any(target_os = "linux", target_os = "android", target_os = "windows"))]
fn asked(device: &wgpu::Device) -> Option<GpuMemory> {
    use ash::{ext::memory_budget, vk};
    // SAFETY: the handles are read while the device they came from is borrowed, and nothing of it is changed.
    let hal = unsafe { device.as_hal::<wgpu::hal::api::Vulkan>() }?;
    let instance = hal.shared_instance();
    if instance.instance_api_version() < vk::API_VERSION_1_1
        || !hal
            .enabled_device_extensions()
            .contains(&memory_budget::NAME)
    {
        return None;
    }
    let mut budget = vk::PhysicalDeviceMemoryBudgetPropertiesEXT::default();
    let mut all = vk::PhysicalDeviceMemoryProperties2::default().push_next(&mut budget);
    // SAFETY: Vulkan 1.1 has the call, and the extension whose structure it fills is enabled.
    unsafe {
        instance
            .raw_instance()
            .get_physical_device_memory_properties2(hal.raw_physical_device(), &mut all);
    }
    let heaps = all.memory_properties;
    // (The largest that is the GPU's own: a small one beside it is the part the CPU can write.)
    let own = (0..heaps.memory_heap_count as usize)
        .filter(|&i| {
            heaps.memory_heaps[i]
                .flags
                .contains(vk::MemoryHeapFlags::DEVICE_LOCAL)
        })
        .max_by_key(|&i| heaps.memory_heaps[i].size)?;
    let said = GpuMemory {
        budget: budget.heap_budget[own],
        used: budget.heap_usage[own],
    };
    (said.budget > 0).then_some(said)
}

#[cfg(not(any(target_os = "linux", target_os = "android", target_os = "windows")))]
fn asked(_: &wgpu::Device) -> Option<GpuMemory> {
    None
}

#[cfg(all(test, not(gizmo_forward_only)))]
mod tests {
    use super::*;

    /// A texture made and written is seen in what is used; and no more is used than there is.
    #[test]
    fn what_is_used_grows_with_what_is_made() {
        let _gpu = crate::test_gpu::gpu_lock();
        let Some((device, _queue)) = pollster::block_on(crate::test_gpu::headless_native_device())
        else {
            eprintln!("skipping: no usable GPU adapter");
            return;
        };
        let Some(before) = GpuMemory::of(&device) else {
            eprintln!("skipping: the driver does not say");
            return;
        };
        let _held = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("gpu memory test"),
            size: wgpu::Extent3d {
                width: 8192,
                height: 8192,
                depth_or_array_layers: 2,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let after = GpuMemory::of(&device).expect("it said a moment ago");
        let grown = after.used.saturating_sub(before.used);
        assert!(
            grown >= 500 << 20,
            "512 MB made, {} MB more used",
            grown >> 20
        );
        assert!(after.used <= after.budget, "{after:?}");
    }
}
