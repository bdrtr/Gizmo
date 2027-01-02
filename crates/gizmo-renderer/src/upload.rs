//! Much written to a buffer at once, every frame.

#[cfg(not(target_arch = "wasm32"))]
use std::sync::{Arc, Mutex};

/// Mapped memory that one caller's large writes go through, kept from frame to frame.
///
/// [`wgpu::Queue::write_buffer`] takes new memory for each write and gives it back after: eleven megabytes
/// of instances cost a frame 8.6 ms on Windows, most of it the system handing the pages over.
#[derive(Debug, Default)]
pub struct Uploads {
    /// The buffers no frame in flight reads, mapped.
    #[cfg(not(target_arch = "wasm32"))]
    idle: Arc<Mutex<Vec<wgpu::Buffer>>>,
}

/// Some of a mapped buffer, for one thread to write.
#[cfg(not(target_arch = "wasm32"))]
struct Part<'a>(wgpu::WriteOnly<'a, [u8]>);

// SAFETY: `WriteOnly` is an exclusive borrow of plain bytes, and wgpu marks it `Send` as such for every sized
// type; it leaves slices out only for want of a `?Sized`.
#[cfg(not(target_arch = "wasm32"))]
unsafe impl Send for Part<'_> {}

#[cfg(not(target_arch = "wasm32"))]
impl Part<'_> {
    fn copy_from(&mut self, from: &[u8]) {
        self.0.copy_from_slice(from);
    }
}

impl Uploads {
    /// Writes `bytes` (a multiple of four of them) at the start of `buffer`, which is a `COPY_DST`, for
    /// whatever is submitted from now on, as [`wgpu::Queue::write_buffer`] does; a little goes by that.
    ///
    /// # Panics
    ///
    /// As wgpu does, if `buffer` is too small for them.
    pub fn write(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        buffer: &wgpu::Buffer,
        bytes: &[u8],
    ) {
        // (A browser has no memory mapped to write straight into.)
        #[cfg(not(target_arch = "wasm32"))]
        if bytes.len() >= Self::LARGE {
            if let Some(staged) = self.staged(device, bytes) {
                let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("uploads"),
                });
                encoder.copy_buffer_to_buffer(&staged, 0, buffer, 0, bytes.len() as u64);
                queue.submit([encoder.finish()]);
                // Mapped again once the copy is done, and then anybody's.
                let (idle, again) = (Arc::clone(&self.idle), staged.clone());
                staged.map_async(wgpu::MapMode::Write, .., move |mapped| {
                    if let (Ok(()), Ok(mut idle)) = (mapped, idle.lock()) {
                        idle.push(again);
                    }
                });
                return;
            }
        }
        #[cfg(target_arch = "wasm32")]
        let _ = device;
        queue.write_buffer(buffer, 0, bytes);
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Uploads {
    /// How many bytes are worth a submission of their own.
    const LARGE: usize = 1024 * 1024;

    /// A buffer with `bytes` in it, unmapped, to be copied from.
    fn staged(&self, device: &wgpu::Device, bytes: &[u8]) -> Option<wgpu::Buffer> {
        use rayon::prelude::*;
        /// What a thread copies at a time.
        const SOME: usize = 512 * 1024;
        let size = bytes.len() as u64;
        let kept = {
            let mut idle = self.idle.lock().ok()?;
            // (One outgrown, or many times what is written now, is let go.)
            idle.retain(|b| b.size() >= size && b.size() <= size.saturating_mul(4));
            idle.pop()
        };
        let staged = kept.unwrap_or_else(|| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("uploads"),
                size: size.next_power_of_two(),
                usage: wgpu::BufferUsages::MAP_WRITE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: true,
            })
        });
        {
            let mut view = staged.get_mapped_range_mut(..size).ok()?;
            let mut left = view.slice(..);
            let mut parts = Vec::with_capacity(bytes.len() / SOME + 1);
            for from in bytes.chunks(SOME) {
                let (part, rest) = left.split_at(from.len());
                parts.push((Part(part), from));
                left = rest;
            }
            parts
                .into_par_iter()
                .for_each(|(mut part, from)| part.copy_from(from));
        }
        staged.unmap();
        Some(staged)
    }
}
