//! Per-object motion: where each drawn object was last frame, and the G-buffer's velocity target.
//!
//! Camera motion blur (`PostProcess::motion_blur`) only ever needed the camera's last
//! view-projection. Object motion needs each object's last **model** matrix too — nothing kept one
//! (`InstanceRaw` carries only `model`) — and a per-pixel record of how far the surface moved.
//!
//! - [`MotionHistory`](crate::motion::MotionHistory) remembers the model matrix every entity was drawn with, frame to frame.
//! - [`MotionGpu`](crate::motion::MotionGpu) uploads the previous matrices in step with the instance buffer, plus this and
//!   last frame's unjittered view-projections, for the G-buffer pass (group 5).
//! - The G-buffer pass writes `velocity` (`xy` of an `Rgba16Float`, screen-UV units; `zw` is the specular tint's hue) = where the surface is
//!   now minus where it was, camera and object motion together. A still object under a still
//!   camera writes exactly zero.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use wgpu::util::DeviceExt;

/// The format of the G-buffer's velocity target. Four bytes: the G-buffer already spends 28 of the
/// 32 bytes per sample a colour pass may.
/// Four channels: `xy` the motion, and `zw` the specular tint's hue, which the G-buffer had no other
/// channel for (`gbuffer.wgsl`).
pub const VELOCITY_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

type Cols = [[f32; 4]; 4];

/// The model matrix every entity was drawn with this frame and the one before.
///
/// Advanced once per frame ([`begin_frame`](Self::begin_frame)) however many views draw it: a
/// split screen's second view asks again and gets the same answer instead of a history it just
/// advanced. Owned by the renderer, so two renderers on one thread (tests do this) never share it.
///
/// **A slot per entity id, not a map.** Ids are slot indices — small, dense, reused — so a `Vec`
/// indexed by them needs no hashing and no per-frame sweep. It was a `HashMap` swept with `retain`
/// every frame, and measured 2026-11-03 on 60 000 drawn cubes that was 9.5 ms of a 30 ms frame:
/// a SipHash and a 136-byte entry per drawn object, then a walk over all of them. Staleness is
/// read from `seen` instead of being swept: an entry not drawn last frame is a newcomer, exactly
/// as an entry the sweep had removed was.
#[derive(Debug, Default)]
pub struct MotionHistory {
    frame: u64,
    entries: Vec<Entry>,
}

#[derive(Debug, Default)]
struct Entry {
    /// The frame it was last drawn in; 0 for a slot never used (frames start at 1). Atomic so that
    /// what stands still can be noted from several threads at once ([`MotionHistory::still`]).
    seen: AtomicU64,
    /// Which entity on this id it was: ids are reused, and a new entity on a dead one's id is a
    /// newcomer, not the dead one moved.
    generation: u32,
    prev: Cols,
    cur: Cols,
}

impl MotionHistory {
    /// Starts a frame. Anything not drawn last frame counts as new when next asked about — no
    /// sweep needed, see the type's docs.
    pub fn begin_frame(&mut self) {
        self.frame += 1;
    }

    /// [`previous`](Self::previous) for an entity that stood where it stands now the last two times it
    /// was drawn: the same answer and the same history left behind, without needing the history to
    /// itself, so many threads may ask at once. `None` for any other, which has to ask `previous`.
    #[must_use]
    pub fn still(&self, entity: u32, generation: u32, current: &Cols) -> Option<Cols> {
        let e = self.entries.get(entity as usize)?;
        let still = self.frame != 0
            && e.generation == generation
            && e.seen.load(Relaxed) != 0
            && e.cur == *current
            && e.prev == *current;
        still.then(|| {
            e.seen.store(self.frame, Relaxed);
            e.prev
        })
    }

    /// The matrix `entity` (of `generation`) was drawn with last frame, given the one it is drawn
    /// with now. An entity seen for the first time — or after a gap, or a new entity on an id that
    /// was another's last frame — gets `current` back: no motion, rather than a streak from
    /// wherever it last was. (The id alone could not tell a despawned entity from the next one to
    /// take its id: the newcomer was drawn for one frame with motion vectors from the dead one's
    /// position to its own — a blur streak, a TAA ghost.)
    pub fn previous(&mut self, entity: u32, generation: u32, current: Cols) -> Cols {
        let slot = entity as usize;
        if slot >= self.entries.len() {
            self.entries.resize_with(slot + 1, Entry::default);
        }
        self.entries[slot].previous(self.frame, generation, current)
    }

    /// The same for many at once, from any thread; `ids` is more than the id of any of them.
    pub fn shared(&mut self, ids: usize) -> SharedHistory<'_> {
        if ids > self.entries.len() {
            self.entries.resize_with(ids, Entry::default);
        }
        SharedHistory {
            frame: self.frame,
            entries: self.entries.as_mut_ptr(),
            len: self.entries.len(),
            _of: std::marker::PhantomData,
        }
    }
}

/// [`MotionHistory`] asked by many threads, each about entities of its own ([`MotionHistory::shared`]).
#[derive(Debug)]
pub struct SharedHistory<'a> {
    frame: u64,
    entries: *mut Entry,
    len: usize,
    _of: std::marker::PhantomData<&'a mut MotionHistory>,
}

// SAFETY: it holds the history's exclusive borrow, `Entry` is plain data, and no entry is reached by two
// threads at once: `previous`'s contract.
unsafe impl Send for SharedHistory<'_> {}
// SAFETY: as above.
unsafe impl Sync for SharedHistory<'_> {}

impl SharedHistory<'_> {
    /// [`MotionHistory::previous`].
    ///
    /// # Panics
    ///
    /// If `entity` is not less than the `ids` the history was shared for.
    ///
    /// # Safety
    ///
    /// No two threads may ask about one `entity` at once.
    pub unsafe fn previous(&self, entity: u32, generation: u32, current: Cols) -> Cols {
        let slot = entity as usize;
        assert!(slot < self.len);
        // SAFETY: inside the list, and no other thread is at this entry (the caller's contract).
        let entry = unsafe { &mut *self.entries.add(slot) };
        entry.previous(self.frame, generation, current)
    }
}

impl Entry {
    fn previous(&mut self, frame: u64, generation: u32, current: Cols) -> Cols {
        let e = self;
        let same = e.generation == generation;
        let seen = *e.seen.get_mut();
        if same && seen == frame && frame != 0 {
            e.prev
        } else if same && seen != 0 && seen + 1 == frame {
            e.prev = e.cur;
            e.cur = current;
            *e.seen.get_mut() = frame;
            e.prev
        } else {
            *e = Entry {
                seen: AtomicU64::new(frame),
                generation,
                prev: current,
                cur: current,
            };
            current
        }
    }
}

/// The uniform block of `gbuffer.wgsl`'s group 5.
#[repr(C)]
#[derive(Copy, Clone, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct MotionUniform {
    view_proj: Cols,
    prev_view_proj: Cols,
    /// x = 1 when the previous models were uploaded this frame — see `set_view_projs`.
    objects: [f32; 4],
}

/// Group 5 of the G-buffer pass: the view-projections and the previous model per instance.
#[non_exhaustive]
pub struct MotionGpu {
    /// The group's layout.
    pub layout: wgpu::BindGroupLayout,
    /// The group.
    pub bind_group: wgpu::BindGroup,
    /// The same group saying there are no previous models (`objects` 0): what a draw whose instances
    /// are not in the view's buffer binds — a `MeshInstances` set's, whose `instance_index` counts
    /// its own buffer — so it reads its current model as its last one instead of another object's.
    pub still_bind_group: wgpu::BindGroup,
    uniform: wgpu::Buffer,
    /// [`still_bind_group`](Self::still_bind_group)'s uniform: the same view-projections, `objects` 0.
    still_uniform: wgpu::Buffer,
    previous: wgpu::Buffer,
    capacity: usize,
    uploads: crate::upload::Uploads,
}

impl MotionGpu {
    /// The layout: binding 0 the two view-projections, binding 1 the previous models. The first is read
    /// by an impostor's fragments too (`gbuffer.wgsl`'s `fs_sphere`), which alone know where the copy is
    /// at a pixel, so how it moved there.
    pub fn layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("motion_layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        })
    }

    /// Builds the group with room for `capacity` instances.
    pub fn new(device: &wgpu::Device, capacity: usize) -> Self {
        let layout = Self::layout(device);
        let identity = gizmo_math::Mat4::IDENTITY.to_cols_array_2d();
        let uniform_of = |label| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents: bytemuck::bytes_of(&MotionUniform {
                    view_proj: identity,
                    prev_view_proj: identity,
                    objects: [0.0; 4],
                }),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            })
        };
        let uniform = uniform_of("motion_view_projs");
        let still_uniform = uniform_of("motion_view_projs_still");
        let capacity = capacity.max(1);
        let previous = Self::previous_buffer(device, capacity);
        let bind_group = Self::bind(device, &layout, &uniform, &previous);
        let still_bind_group = Self::bind(device, &layout, &still_uniform, &previous);
        Self {
            layout,
            bind_group,
            still_bind_group,
            uniform,
            still_uniform,
            previous,
            capacity,
            uploads: Default::default(),
        }
    }

    fn previous_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("motion_previous_models"),
            size: (capacity * std::mem::size_of::<Cols>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn bind(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        uniform: &wgpu::Buffer,
        previous: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("motion_group"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: previous.as_entire_binding(),
                },
            ],
        })
    }

    /// Uploads this frame's and last frame's **unjittered** view-projections.
    ///
    /// `objects`: whether this frame's previous models are uploaded ([`upload_previous`](Self::upload_previous)).
    /// A frame that reads no velocity does not keep them; the shader then takes each instance's
    /// current model as its previous one, and the velocity is the camera's motion alone.
    pub fn set_view_projs(
        &self,
        queue: &wgpu::Queue,
        view_proj: Cols,
        prev_view_proj: Cols,
        objects: bool,
    ) {
        let uniform = |objects: bool| MotionUniform {
            view_proj,
            prev_view_proj,
            objects: [f32::from(u8::from(objects)), 0.0, 0.0, 0.0],
        };
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&uniform(objects)));
        queue.write_buffer(&self.still_uniform, 0, bytemuck::bytes_of(&uniform(false)));
    }

    /// Uploads the previous model of every instance, in instance-buffer order. Grows the buffer
    /// when it must.
    pub fn upload_previous(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        previous_models: &[Cols],
    ) {
        self.make_room(device, previous_models.len());
        if !previous_models.is_empty() {
            let bytes = bytemuck::cast_slice(previous_models);
            (self.uploads).write(device, queue, &self.previous, bytes);
        }
    }

    /// [`upload_previous`](Self::upload_previous) of the `count` that `each` makes, in no order
    /// ([`Uploads::write_each`](crate::upload::Uploads::write_each)).
    pub fn upload_each_previous(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        count: usize,
        each: impl Fn(usize) -> Cols + Sync,
    ) {
        self.make_room(device, count);
        (self.uploads).write_each(device, queue, &self.previous, count, each);
    }

    fn make_room(&mut self, device: &wgpu::Device, models: usize) {
        if models > self.capacity {
            self.capacity = models.next_power_of_two();
            self.previous = Self::previous_buffer(device, self.capacity);
            self.bind_group = Self::bind(device, &self.layout, &self.uniform, &self.previous);
            self.still_bind_group =
                Self::bind(device, &self.layout, &self.still_uniform, &self.previous);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f32) -> Cols {
        gizmo_math::Mat4::from_translation(gizmo_math::Vec3::new(x, 0.0, 0.0)).to_cols_array_2d()
    }

    /// Asked by many threads, it says what it says to one.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_shared_history_is_the_same() {
        use rayon::prelude::*;
        let (mut one, mut many) = (MotionHistory::default(), MotionHistory::default());
        for frame in 0..3 {
            one.begin_frame();
            many.begin_frame();
            // (Another generation of every tenth in the last frame.)
            let now = |id: u32| {
                let generation = u32::from(frame == 2 && id % 10 == 0);
                (id, generation, at(id as f32 + frame as f32))
            };
            let alone: Vec<_> = (0..5000)
                .map(now)
                .map(|(id, g, m)| one.previous(id, g, m))
                .collect();
            let shared = many.shared(5000);
            let together: Vec<_> = (0..5000u32)
                .into_par_iter()
                .map(now)
                // SAFETY: each id once.
                .map(|(id, g, m)| unsafe { shared.previous(id, g, m) })
                .collect();
            assert_eq!(alone, together, "frame {frame}");
        }
    }

    /// The history advances once per frame, however often it is asked; a newcomer has no motion; and
    /// an entity missing for a frame starts over rather than streaking from where it was.
    #[test]
    fn a_new_entity_on_a_dead_ones_id_has_no_motion() {
        let mut h = MotionHistory::default();
        h.begin_frame();
        h.previous(7, 0, at(0.0));
        h.begin_frame();
        // Entity 7 was despawned; a new one (generation 1) takes the id and is drawn at x = 5.
        assert_eq!(
            h.previous(7, 1, at(5.0)),
            at(5.0),
            "a streak from the dead entity's place"
        );
        h.begin_frame();
        assert_eq!(
            h.previous(7, 1, at(6.0)),
            at(5.0),
            "from then on it has a history of its own"
        );
    }

    #[test]
    fn history_advances_once_per_frame_and_forgets_gaps() {
        let mut h = MotionHistory::default();
        h.begin_frame();
        assert_eq!(h.previous(7, 0, at(0.0)), at(0.0), "first sight: no motion");
        h.begin_frame();
        assert_eq!(h.previous(7, 0, at(1.0)), at(0.0), "last frame's matrix");
        assert_eq!(
            h.previous(7, 0, at(1.0)),
            at(0.0),
            "a second view this frame gets the same answer"
        );
        h.begin_frame();
        assert_eq!(h.previous(7, 0, at(2.0)), at(1.0));
        h.begin_frame(); // not drawn this frame
        h.begin_frame();
        assert_eq!(
            h.previous(7, 0, at(9.0)),
            at(9.0),
            "after a gap: no streak from x = 2"
        );
    }

    /// A slot per id: a large id grows the table without disturbing the others, an id never drawn
    /// before is a newcomer even though its slot exists (zeroed), and the gap rule holds for a slot
    /// left behind — a reused id drawn two frames after its last owner gets no streak.
    #[test]
    fn slots_are_per_id_and_a_stale_slot_is_a_newcomer() {
        let mut h = MotionHistory::default();
        h.begin_frame();
        h.previous(3, 0, at(1.0));
        assert_eq!(
            h.previous(50_000, 0, at(5.0)),
            at(5.0),
            "first sight of a large id"
        );
        h.begin_frame();
        assert_eq!(
            h.previous(3, 0, at(2.0)),
            at(1.0),
            "growing the table kept id 3's history"
        );
        assert_eq!(
            h.previous(40_000, 0, at(4.0)),
            at(4.0),
            "a slot that exists but was never drawn"
        );
        assert_eq!(h.previous(50_000, 0, at(6.0)), at(5.0));
        h.begin_frame();
        h.begin_frame();
        assert_eq!(
            h.previous(3, 0, at(8.0)),
            at(8.0),
            "a stale slot is a newcomer"
        );
    }

    /// What stands still is answered without the history to itself, as `previous` answers it, and the
    /// history left behind is the same: a history asked only `previous` and one asked `still` first never
    /// differ, through standing, moving, a gap and a reused id.
    #[test]
    fn still_answers_as_previous_does() {
        let at = |x: f32| [[x; 4]; 4];
        let steps = [
            Some((1, 1.0)),
            Some((1, 1.0)),
            Some((1, 1.0)),
            Some((1, 2.0)),
            Some((1, 2.0)),
            Some((1, 2.0)),
            None,
            None,
            Some((1, 2.0)),
            Some((1, 3.0)),
            Some((2, 3.0)),
            Some((2, 3.0)),
            Some((2, 4.0)),
        ];
        let (mut plain, mut both) = (MotionHistory::default(), MotionHistory::default());
        let mut stood = 0;
        for step in steps {
            plain.begin_frame();
            both.begin_frame();
            let Some((generation, x)) = step else {
                continue;
            };
            // (twice: two views of one frame)
            for _ in 0..2 {
                let still = both.still(3, generation, &at(x));
                stood += usize::from(still.is_some());
                let got = still.unwrap_or_else(|| both.previous(3, generation, at(x)));
                assert_eq!(got, plain.previous(3, generation, at(x)), "at {step:?}");
            }
        }
        assert!(
            stood >= 8,
            "what stood still was asked the long way: {stood}"
        );
    }
}
