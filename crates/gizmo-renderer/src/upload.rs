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
    fn copy_from(&mut self, at: usize, from: &[u8]) {
        self.0.slice(at..at + from.len()).copy_from_slice(from);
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
        /// What a thread copies at a time.
        #[cfg(not(target_arch = "wasm32"))]
        const SOME: usize = 512 * 1024;
        // (A browser has no memory mapped to write straight into.)
        #[cfg(not(target_arch = "wasm32"))]
        if bytes.len() >= Self::LARGE {
            let part = |at: usize, mut part: Part<'_>| {
                part.copy_from(0, &bytes[at..at + part.0.len()]);
            };
            if self.sent(device, queue, buffer, bytes.len(), SOME, part) {
                return;
            }
        }
        #[cfg(target_arch = "wasm32")]
        let _ = device;
        queue.write_buffer(buffer, 0, bytes);
    }

    /// [`write`](Self::write) of `count` things that `each` makes, one after another from the start of
    /// `buffer`: of many, straight where they are copied from, by every core and in no order.
    ///
    /// # Panics
    ///
    /// As [`write`](Self::write).
    pub fn write_each<T: bytemuck::NoUninit>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        buffer: &wgpu::Buffer,
        count: usize,
        each: impl Fn(usize) -> T + Sync,
    ) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            /// How many a thread makes at a time, and how many of them it hands over together: the memory is
            /// the card's to read, and slow to write in small pieces.
            const SOME: usize = 2048;
            const TOGETHER: usize = 32;
            let size = std::mem::size_of::<T>();
            let part = |at: usize, mut part: Part<'_>| {
                let (first, n) = (at / size, part.0.len() / size);
                let mut made = Vec::with_capacity(TOGETHER);
                for from in (0..n).step_by(TOGETHER) {
                    made.clear();
                    made.extend((from..n.min(from + TOGETHER)).map(|i| each(first + i)));
                    part.copy_from(from * size, bytemuck::cast_slice(&made));
                }
            };
            if count * size >= Self::LARGE
                && self.sent(device, queue, buffer, count * size, SOME * size, part)
            {
                return;
            }
        }
        let made: Vec<T> = (0..count).map(each).collect();
        self.write(device, queue, buffer, bytemuck::cast_slice(&made));
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Uploads {
    /// How many bytes are worth a submission of their own.
    const LARGE: usize = 1024 * 1024;

    /// Writes `size` bytes to `buffer` through mapped memory, `some` of them at a time, each by `part` from
    /// where it is given; whether there was any to be had.
    fn sent(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        buffer: &wgpu::Buffer,
        size: usize,
        some: usize,
        part: impl Fn(usize, Part<'_>) + Sync,
    ) -> bool {
        let Some(staged) = self.staged(device, size, some, part) else {
            return false;
        };
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("uploads"),
        });
        encoder.copy_buffer_to_buffer(&staged, 0, buffer, 0, size as u64);
        queue.submit([encoder.finish()]);
        // Mapped again once the copy is done, and then anybody's.
        let (idle, again) = (Arc::clone(&self.idle), staged.clone());
        staged.map_async(wgpu::MapMode::Write, .., move |mapped| {
            if let (Ok(()), Ok(mut idle)) = (mapped, idle.lock()) {
                idle.push(again);
            }
        });
        true
    }

    /// A buffer `part` has written, unmapped, to be copied from ([`sent`](Self::sent)).
    fn staged(
        &self,
        device: &wgpu::Device,
        size: usize,
        some: usize,
        part: impl Fn(usize, Part<'_>) + Sync,
    ) -> Option<wgpu::Buffer> {
        use rayon::prelude::*;
        let length = size;
        let size = size as u64;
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
            let mut parts = Vec::with_capacity(length / some + 1);
            for at in (0..length).step_by(some) {
                let (of, rest) = left.split_at(some.min(length - at));
                parts.push((at, Part(of)));
                left = rest;
            }
            parts.into_par_iter().for_each(|(at, of)| part(at, of));
        }
        staged.unmap();
        Some(staged)
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    /// What goes through mapped memory lands where it belongs, made where it is copied from or not, a little
    /// or a lot, and from memory used before.
    #[test]
    fn what_is_written_is_what_arrives() {
        let _gpu = crate::test_gpu::gpu_lock();
        let Some((device, queue)) = pollster::block_on(crate::test_gpu::headless_device()) else {
            eprintln!("skipping: no usable GPU adapter");
            return;
        };
        type Row = [u32; 12];
        let row = |turn: u32, i: usize| -> Row {
            std::array::from_fn(|k| (i as u32).wrapping_mul(31) ^ (k as u32) << 24 ^ turn)
        };
        let most = 60_001;
        let size = (most * std::mem::size_of::<Row>()) as u64;
        let made = |usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size,
                usage: usage | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let target = made(wgpu::BufferUsages::COPY_SRC);
        let mut uploads = Uploads::default();
        for (turn, count) in [most, 7, most - 2048, most, 30_000].into_iter().enumerate() {
            let each = |i| row(turn as u32, i);
            if turn % 2 == 0 {
                uploads.write_each(&device, &queue, &target, count, each);
            } else {
                let rows: Vec<Row> = (0..count).map(each).collect();
                uploads.write(&device, &queue, &target, bytemuck::cast_slice(&rows));
            }
            let back = made(wgpu::BufferUsages::MAP_READ);
            let mut encoder = device.create_command_encoder(&Default::default());
            encoder.copy_buffer_to_buffer(&target, 0, &back, 0, size);
            queue.submit([encoder.finish()]);
            back.map_async(wgpu::MapMode::Read, .., |mapped| mapped.expect("mapped"));
            let _ = device.poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: None,
            });
            let bytes = back.get_mapped_range(..).expect("just mapped").to_vec();
            let rows: &[Row] = bytemuck::cast_slice(&bytes);
            let wrong = (0..count).find(|&i| rows[i] != each(i));
            assert_eq!(wrong, None, "turn {turn}, of {count}");
        }
        assert!(
            !uploads.idle.lock().unwrap().is_empty(),
            "nothing went through memory that is kept"
        );
    }
}
