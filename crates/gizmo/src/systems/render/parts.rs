//! A view's commands in several command buffers, the earlier ones finished on other threads while the rest
//! is recorded.
//!
//! wgpu only takes notes as a pass is recorded; it checks them and hands them to the driver in
//! `CommandEncoder::finish`, which for a frame of some forty passes took as long as recording it did, all of
//! it after the last pass and on the thread that draws. [`Parts::cut`] hands over what is recorded so far
//! and carries on in a new encoder, and [`Parts::submit`] sends the parts in the order they were cut.

#[cfg(test)]
thread_local! {
    /// Set by a test that wants its views left whole, in the encoder they are drawn into.
    pub(super) static WHOLE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The parts of one view cut so far.
pub(super) struct Parts {
    /// Whether this view is cut at all; if not, everything stays in the encoder it was given.
    cuts: bool,
    #[cfg(not(target_arch = "wasm32"))]
    finishing: Vec<std::sync::mpsc::Receiver<std::thread::Result<wgpu::CommandBuffer>>>,
}

impl Parts {
    /// Of a view that is cut, if `wanted` and there are threads to finish the parts on.
    pub(super) fn new(wanted: bool) -> Self {
        #[cfg(test)]
        let wanted = wanted && !WHOLE.get();
        #[cfg(not(target_arch = "wasm32"))]
        return Self {
            cuts: wanted && !cfg!(gizmo_forward_only) && rayon::current_num_threads() > 1,
            finishing: Vec::new(),
        };
        #[cfg(target_arch = "wasm32")]
        {
            let _ = wanted;
            Self { cuts: false }
        }
    }

    /// Ends a part: what `encoder` holds is finished on another thread, and it is a new one.
    pub(super) fn cut(&mut self, encoder: &mut wgpu::CommandEncoder, device: &wgpu::Device) {
        if !self.cuts {
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let part = std::mem::replace(encoder, next(device));
            let (done, finishing) = std::sync::mpsc::sync_channel(1);
            rayon::spawn(move || {
                // (a panic is wgpu's word on a bad command: it goes on where the frame is drawn)
                let finish = std::panic::AssertUnwindSafe(|| part.finish());
                let _ = done.send(std::panic::catch_unwind(finish));
            });
            self.finishing.push(finishing);
        }
        #[cfg(target_arch = "wasm32")]
        let _ = (encoder, device);
    }

    /// Ends the last part, finished here, and submits them all; `encoder` is a new one.
    pub(super) fn submit(
        self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) {
        if !self.cuts {
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let last = std::mem::replace(encoder, next(device)).finish();
            let parts = self.finishing.into_iter().map(|part| {
                let finished = part.recv().expect("a part is always sent back");
                finished.unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            });
            queue.submit(parts.chain(std::iter::once(last)));
        }
        #[cfg(target_arch = "wasm32")]
        let _ = (encoder, device, queue);
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn next(device: &wgpu::Device) -> wgpu::CommandEncoder {
    device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("view part"),
    })
}

#[cfg(all(test, not(target_arch = "wasm32"), not(gizmo_forward_only)))]
mod tests {
    use super::*;

    /// A device of the noop backend: it takes and checks commands like any other, and needs no GPU.
    fn device() -> (wgpu::Device, wgpu::Queue) {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = wgpu::Backends::NOOP;
        descriptor.backend_options.noop.enable = true;
        let instance = wgpu::Instance::new(descriptor);
        let adapter =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
                .expect("the noop adapter");
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
            .expect("the noop device")
    }

    fn buffer(device: &wgpu::Device, usage: wgpu::BufferUsages) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 4,
            usage,
            mapped_at_creation: false,
        })
    }

    /// Each part copies what the one before it wrote, one step along a row of buffers: sent in any other
    /// order, or without what the encoder held before the first cut, the last buffer has none of it.
    #[test]
    fn the_parts_are_submitted_in_the_order_they_were_cut() {
        let (device, queue) = device();
        let usage = wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST;
        let row: Vec<_> = (0..6).map(|_| buffer(&device, usage)).collect();
        let read = buffer(
            &device,
            wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        );
        queue.write_buffer(&row[0], 0, &[7, 8, 9, 10]);
        let mut encoder = next(&device);
        let mut parts = Parts::new(true);
        for pair in row.windows(2) {
            encoder.copy_buffer_to_buffer(&pair[0], 0, &pair[1], 0, 4);
            parts.cut(&mut encoder, &device);
        }
        assert_eq!(parts.finishing.len(), 5);
        parts.submit(&mut encoder, &device, &queue);
        // (what is recorded after goes in the encoder left, and comes after them all)
        encoder.copy_buffer_to_buffer(&row[5], 0, &read, 0, 4);
        queue.submit([encoder.finish()]);
        read.map_async(wgpu::MapMode::Read, .., |mapped| mapped.expect("mapped"));
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("polled");
        let bytes = read.get_mapped_range(..).expect("mapped").to_vec();
        assert_eq!(bytes, [7, 8, 9, 10]);
    }

    /// Thrown in a part, wgpu's word on a bad command reaches the thread that draws, as it did when that
    /// thread finished the frame. (Left to the thread pool it would end the process.)
    #[test]
    fn a_bad_command_in_a_part_is_heard_where_the_frame_is_drawn() {
        let (device, queue) = device();
        let unreadable = buffer(&device, wgpu::BufferUsages::COPY_DST);
        let to = buffer(&device, wgpu::BufferUsages::COPY_DST);
        let mut encoder = next(&device);
        let mut parts = Parts::new(true);
        encoder.copy_buffer_to_buffer(&unreadable, 0, &to, 0, 4);
        parts.cut(&mut encoder, &device);
        let submitted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            parts.submit(&mut encoder, &device, &queue);
        }));
        let panic = submitted.expect_err("the bad copy is said");
        let said = panic.downcast_ref::<String>().expect("in words");
        assert!(said.contains("COPY_SRC"), "{said}");
    }

    /// A view that is not cut stays in the encoder it was given, for its caller to submit.
    #[test]
    fn a_view_that_is_not_cut_is_left_to_its_caller() {
        let (device, queue) = device();
        let mut encoder = next(&device);
        let mut parts = Parts::new(false);
        parts.cut(&mut encoder, &device);
        assert!(parts.finishing.is_empty());
        parts.submit(&mut encoder, &device, &queue);
    }
}
