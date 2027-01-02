//! The levels of a texture that are looked at, and no others: what is far away is held small.
//!
//! A 4096² texture's largest level is three quarters of it, and is read only where the surface is so near that a
//! texel is a pixel. [`TextureLevels`] keeps every compressed texture (`crate::block_compress`) on the GPU at
//! 256 texels a side, its whole chain in a file, and brings the finer levels in as they come to be seen and
//! lets them go again when they no longer are.
//!
//! **A material does not change.** wgpu has no texture with some of its levels missing, so a texture with more of
//! them is another texture, and the bind groups over it are made again. The one a
//! [`Material`](crate::components::Material) holds is the one over the small textures, for good; what is drawn is
//! [`current`](TextureLevels::current) of it. Nothing that is kept or batched by a material's bind group notices.
//!
//! **What is asked for** is how much of a texture a pixel covers where it is nearest
//! ([`note`](TextureLevels::note)), gathered over [`ROUND`] frames. A bind group that is drawn and never noted — a
//! decal's, a game's own — is given everything.
//!
//! **The file** is this process's own, without a name where the system allows it, and is gone when the process is.
//! What cannot be written to it is kept in memory.
//!
//! Off unless asked for ([`Renderer::set_texture_levels`](crate::Renderer::set_texture_levels)), before the
//! textures are loaded; nothing where textures are not compressed: a phone, a browser.

use crate::block_compress::{Level, BLOCK};
use rustc_hash::FxHashMap;
use std::collections::VecDeque;
use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

/// What a texture is always held at: no more texels than this a side.
const ALWAYS: u32 = 256;
/// Over how many frames what is seen is gathered before it is acted on.
pub const ROUND: u32 = 8;
/// For how many rounds a level has to go unseen before it is let go: a second and a half at 60 frames a second.
const PATIENCE: u32 = 12;
/// How many textures are on their way at once.
const AT_ONCE: usize = 4;
/// How many bytes are sent to the GPU in a frame.
const A_FRAME: usize = 4 << 20;

/// The textures held by the levels that are seen. A clone is the same one.
#[derive(Clone)]
pub struct TextureLevels(Arc<Mutex<State>>);

/// How much the textures take ([`TextureLevels::usage`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextureLevelsUsage {
    /// How many textures there are.
    pub textures: usize,
    /// Bytes of them on the GPU now.
    pub held: u64,
    /// Bytes with every level.
    pub whole: u64,
}

struct State {
    jobs: Sender<Job>,
    /// Where what the frames ask for arrives, and the way there.
    arrivals: Receiver<Arrival>,
    to: Sender<Arrival>,
    /// By the texture that is always there.
    known: FxHashMap<wgpu::Texture, u32>,
    textures: FxHashMap<u32, Held>,
    next: u32,
    /// By the address of the bind group a material holds.
    materials: FxHashMap<usize, Over>,
    arriving: VecDeque<Arriving>,
    /// Where the file ends, and what was given back before it: offset and length.
    end: u64,
    free: Vec<(u64, u64)>,
    frame: u32,
    /// How many levels fewer than are seen, the GPU's memory being full, and for how many rounds so.
    bias: u32,
    since: u32,
}

struct Held {
    label: String,
    format: wgpu::TextureFormat,
    levels: Arc<[Level]>,
    /// The first level that is always there, and the texture that has it and those after it.
    least: u32,
    small: wgpu::Texture,
    /// The first level there is now, and the texture that has it.
    from: u32,
    now: wgpu::Texture,
    asked: Option<u32>,
    /// Rounds in which a coarser one would have done.
    idle: u32,
    at: u64,
    bytes: u64,
    written: Arc<AtomicBool>,
    /// Made for one material alone, and gone with it.
    packed: bool,
}

/// A material's bind group, to be made again over other textures.
struct Over {
    /// (Weak, and so its address is no other's while this is here.)
    of: Weak<wgpu::BindGroup>,
    parts: Parts,
    now: Arc<wgpu::BindGroup>,
    /// The least of a texture a pixel has covered, in the last round and in this one; infinite if not noted.
    seen: f32,
    gathered: f32,
    drawn: bool,
    /// For how many rounds it has been drawn and not noted.
    unsaid: u32,
}

/// What a material's bind group is made of.
#[derive(Clone)]
pub(crate) struct Parts {
    pub layout: wgpu::BindGroupLayout,
    pub base: wgpu::TextureView,
    pub sampler: wgpu::Sampler,
    pub normal: wgpu::TextureView,
    pub orm: wgpu::TextureView,
    pub emissive: wgpu::TextureView,
    pub surface: wgpu::TextureView,
    pub lightmap: wgpu::TextureView,
    pub params: wgpu::Buffer,
    pub pool: wgpu::TextureView,
}

impl Parts {
    fn bind(&self, device: &wgpu::Device) -> Arc<wgpu::BindGroup> {
        crate::asset::AssetManager::assemble_material_bind_group(
            device,
            &self.layout,
            &self.base,
            &self.sampler,
            &self.normal,
            &self.orm,
            &self.emissive,
            &self.surface,
            &self.lightmap,
            &self.params,
            &self.pool,
            "material at the levels seen",
        )
    }

    fn maps(&self) -> [&wgpu::TextureView; 4] {
        [&self.base, &self.normal, &self.orm, &self.emissive]
    }

    fn maps_mut(&mut self) -> [&mut wgpu::TextureView; 4] {
        [
            &mut self.base,
            &mut self.normal,
            &mut self.orm,
            &mut self.emissive,
        ]
    }
}

enum Job {
    /// Write a buffer that has been mapped to be read.
    Keep {
        at: u64,
        buffer: wgpu::Buffer,
        written: Arc<AtomicBool>,
    },
    /// Read levels back, and say so to whom it was asked by.
    Bring {
        id: u32,
        from: u32,
        at: u64,
        bytes: usize,
        to: Sender<Arrival>,
    },
}

struct Arrival {
    id: u32,
    from: u32,
    /// `None` where the file could not be read.
    blocks: Option<Vec<u8>>,
}

/// A texture being filled, some rows a frame.
struct Arriving {
    id: u32,
    from: u32,
    texture: wgpu::Texture,
    blocks: Vec<u8>,
    /// The level being sent and the rows of blocks of it that have been.
    level: u32,
    row: u32,
}

impl TextureLevels {
    /// `None`, and said why, where there is nowhere to keep them.
    #[must_use]
    pub fn new() -> Option<Self> {
        let file = match scratch() {
            Ok(file) => file,
            Err(error) => {
                tracing::warn!(%error, "no file for the textures' levels: every texture is held whole");
                return None;
            }
        };
        let (jobs, work) = channel();
        let (to, arrivals) = channel();
        std::thread::Builder::new()
            .name("gizmo-texture-levels".into())
            .spawn(move || keep(file, &work))
            .map_err(
                |error| tracing::warn!(%error, "no thread for the textures' levels: every texture is held whole"),
            )
            .ok()?;
        Some(Self(Arc::new(Mutex::new(State {
            jobs,
            arrivals,
            known: FxHashMap::default(),
            textures: FxHashMap::default(),
            next: 0,
            materials: FxHashMap::default(),
            arriving: VecDeque::new(),
            end: 0,
            free: Vec::new(),
            // (So that the first round is a whole one.)
            frame: ROUND - 1,
            bias: 0,
            since: 0,
            to,
        }))))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The level a texture of `levels` is always held from; `None` for one that is no larger than that, or not a whole
    /// number of blocks there.
    pub(crate) fn least_of(&self, levels: &[Level]) -> Option<u32> {
        let [width, height] = levels.first()?.size;
        let least = (1..levels.len() as u32).find(|k| (width >> k).max(height >> k) <= ALWAYS)?;
        starts(width, height, least).then_some(least)
    }

    /// Takes in a texture whose every level is in `blocks` by the time `encoder` gets there, and gives the one that
    /// is always held, from level `least` on ([`least_of`](Self::least_of)).
    pub(crate) fn take(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        blocks: &wgpu::Buffer,
        (levels, least): (&[Level], u32),
        (format, label, packed): (wgpu::TextureFormat, &str, bool),
    ) -> wgpu::Texture {
        let small = texture(device, label, format, levels, least);
        for level in &levels[least as usize..] {
            encoder.copy_buffer_to_texture(
                wgpu::TexelCopyBufferInfo {
                    buffer: blocks,
                    layout: rows(level, u64::from(level.first) * u64::from(BLOCK)),
                },
                wgpu::TexelCopyTextureInfo {
                    mip_level: level.mip - least,
                    ..small.as_image_copy()
                },
                extent(level, level.blocks[1]),
            );
        }
        let bytes = blocks.size();
        let back = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("texture levels, to be kept"),
            size: bytes,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        encoder.copy_buffer_to_buffer(blocks, 0, &back, 0, bytes);
        let mut state = self.state();
        let at = state.room(bytes);
        let written = Arc::new(AtomicBool::new(false));
        let (jobs, buffer, done) = (state.jobs.clone(), back.clone(), written.clone());
        encoder.map_buffer_on_submit(&back, wgpu::MapMode::Read, .., move |mapped| {
            match mapped {
                Ok(()) => {
                    let _ = jobs.send(Job::Keep {
                        at,
                        buffer,
                        written: done,
                    });
                }
                // (Not written: it stays small.)
                Err(error) => tracing::warn!(%error, "a texture's levels could not be read back"),
            }
        });
        let id = state.next;
        state.next += 1;
        state.known.insert(small.clone(), id);
        state.textures.insert(
            id,
            Held {
                label: label.to_owned(),
                format,
                levels: levels.into(),
                least,
                now: small.clone(),
                small: small.clone(),
                from: least,
                asked: None,
                idle: 0,
                at,
                bytes,
                written,
                packed,
            },
        );
        small
    }

    /// Takes in a material's bind group, `of`, made of `parts`: nothing where none of its textures is one of these.
    pub(crate) fn bound(&self, device: &wgpu::Device, of: &Arc<wgpu::BindGroup>, parts: Parts) {
        let mut state = self.state();
        if !(parts.maps().iter()).any(|view| state.known.contains_key(view.texture())) {
            return;
        }
        let now = state.again(device, &parts);
        state.materials.insert(
            Arc::as_ptr(of) as usize,
            Over {
                of: Arc::downgrade(of),
                parts,
                now,
                seen: f32::INFINITY,
                gathered: f32::INFINITY,
                drawn: false,
                unsaid: 0,
            },
        );
    }

    /// What is drawn for a material that holds `of`: the same material over the levels there are now.
    #[must_use]
    pub fn current(&self, of: &Arc<wgpu::BindGroup>) -> Arc<wgpu::BindGroup> {
        match (self.state().materials).get_mut(&(Arc::as_ptr(of) as usize)) {
            Some(over) => {
                over.drawn = true;
                over.now.clone()
            }
            None => of.clone(),
        }
    }

    /// Which of a [`ROUND`]'s frames this is.
    #[must_use]
    pub fn turn(&self) -> u32 {
        self.state().frame % ROUND
    }

    /// Says how near materials are seen: each by the address of the bind group it holds, and how much of its
    /// texture, whose side is 1, a pixel covers where it covers least. Everything there is to say is said once in
    /// every [`ROUND`] frames.
    pub fn note(&self, seen: impl IntoIterator<Item = (usize, f32)>) {
        let mut state = self.state();
        for (of, covers) in seen {
            if let Some(over) = state.materials.get_mut(&of) {
                over.gathered = over.gathered.min(covers.max(0.0));
            }
        }
    }

    /// `view`'s texture with every level, made for the moment, if it is one of these: what a texture is drawn from
    /// (`material_pack`). It waits for the file.
    pub(crate) fn whole(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        view: &wgpu::TextureView,
    ) -> Option<wgpu::TextureView> {
        let (written, asked, answer, made) = {
            let state = self.state();
            let id = *state.known.get(view.texture())?;
            let held = state.textures.get(&id)?;
            let (to, answer) = channel();
            let made = texture(device, &held.label, held.format, &held.levels, 0);
            let asked = (state.jobs.clone(), held.bring(id, 0, to));
            (
                held.written.clone(),
                asked,
                answer,
                (made, held.levels.clone()),
            )
        };
        let patience = std::time::Instant::now();
        while !written.load(Ordering::Acquire) {
            // (What is mapped on a submission is mapped in a poll.)
            let _ = device.poll(wgpu::PollType::Poll);
            if patience.elapsed().as_secs() > 10 {
                tracing::warn!(
                    "a texture's levels were not kept in ten seconds: drawn from its small one"
                );
                return None;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        asked.0.send(asked.1).ok()?;
        let blocks = answer.recv().ok()?.blocks?;
        let (made, levels) = made;
        for level in levels.iter() {
            send(
                queue,
                &made,
                &levels,
                0,
                &blocks,
                (level.mip, 0, level.blocks[1]),
            );
        }
        Some(made.create_view(&wgpu::TextureViewDescriptor::default()))
    }

    /// Once a frame, before it is drawn: what has arrived goes to the GPU, and every [`ROUND`] frames what is seen
    /// is asked for.
    pub(crate) fn advance(&self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let _ = device.poll(wgpu::PollType::Poll);
        let mut state = self.state();
        state.receive(device, queue);
        state.frame = state.frame.wrapping_add(1);
        if state.frame.is_multiple_of(ROUND) {
            state.round(device, crate::gpu_memory::GpuMemory::of(device));
        }
    }

    /// Whether nothing is on its way and everything seen by the last round is there.
    #[must_use]
    pub fn settled(&self) -> bool {
        let state = self.state();
        state.arriving.is_empty()
            && (state.textures.iter()).all(|(id, held)| {
                held.asked.is_none()
                    && held.written.load(Ordering::Acquire)
                    && held.from <= state.wanted(*id, held)
            })
    }

    /// How much the textures take.
    #[must_use]
    pub fn usage(&self) -> TextureLevelsUsage {
        let state = self.state();
        let chain = |levels: &[Level]| -> u64 {
            let blocks = levels.iter().map(|l| u64::from(l.blocks[0] * l.blocks[1]));
            blocks.sum::<u64>() * u64::from(BLOCK)
        };
        let mut usage = TextureLevelsUsage::default();
        for held in state.textures.values() {
            usage.textures += 1;
            usage.whole += chain(&held.levels);
            usage.held += chain(&held.levels[held.least as usize..]);
            if held.from < held.least {
                usage.held += chain(&held.levels[held.from as usize..]);
            }
        }
        usage
    }
}

impl State {
    /// Where in the file `bytes` go.
    fn room(&mut self, bytes: u64) -> u64 {
        if let Some(i) = self.free.iter().position(|(_, room)| *room == bytes) {
            return self.free.swap_remove(i).0;
        }
        let at = self.end;
        self.end += bytes;
        at
    }

    /// `parts` over what their textures are held by now.
    fn again(&self, device: &wgpu::Device, parts: &Parts) -> Arc<wgpu::BindGroup> {
        let mut parts = parts.clone();
        for view in parts.maps_mut() {
            let held = (self.known.get(view.texture())).and_then(|id| self.textures.get(id));
            if let Some(held) = held.filter(|held| held.from < held.least) {
                *view = (held.now).create_view(&wgpu::TextureViewDescriptor::default());
            }
        }
        parts.bind(device)
    }

    /// The materials over texture `id` bound again: it is another now.
    fn rebind(&mut self, device: &wgpu::Device, id: u32) {
        let Some(small) = self.textures.get(&id).map(|held| held.small.clone()) else {
            return;
        };
        let over: Vec<(usize, Arc<wgpu::BindGroup>)> = (self.materials.iter())
            .filter(|(_, m)| m.parts.maps().iter().any(|v| *v.texture() == small))
            .map(|(at, m)| (*at, self.again(device, &m.parts)))
            .collect();
        for (at, now) in over {
            if let Some(material) = self.materials.get_mut(&at) {
                material.now = now;
            }
        }
    }

    /// What the file's thread has read, sent to the GPU, [`A_FRAME`] bytes of it.
    fn receive(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        while let Ok(arrival) = self.arrivals.try_recv() {
            let Some(held) = self.textures.get_mut(&arrival.id) else {
                continue;
            };
            let Some(blocks) = arrival.blocks else {
                // (Asked for again in a later round.)
                held.asked = None;
                continue;
            };
            self.arriving.push_back(Arriving {
                id: arrival.id,
                from: arrival.from,
                texture: texture(device, &held.label, held.format, &held.levels, arrival.from),
                blocks,
                level: arrival.from,
                row: 0,
            });
        }
        let mut left = A_FRAME;
        while let Some(next) = self.arriving.front_mut() {
            let Some(held) = self.textures.get_mut(&next.id) else {
                self.arriving.pop_front();
                continue;
            };
            while let Some(level) = held.levels.get(next.level as usize) {
                if left == 0 {
                    return;
                }
                let row = (level.row * BLOCK) as usize;
                let count = ((left / row).max(1) as u32).min(level.blocks[1] - next.row);
                let part = (next.level, next.row, count);
                send(
                    queue,
                    &next.texture,
                    &held.levels,
                    next.from,
                    &next.blocks,
                    part,
                );
                left = left.saturating_sub(count as usize * row);
                next.row += count;
                if next.row == level.blocks[1] {
                    (next.level, next.row) = (next.level + 1, 0);
                }
            }
            let Some(done) = self.arriving.pop_front() else {
                return;
            };
            (held.from, held.now, held.asked, held.idle) = (done.from, done.texture, None, 0);
            self.rebind(device, done.id);
        }
    }

    /// The first level of texture `id` that was seen in the last round.
    fn wanted(&self, id: u32, held: &Held) -> u32 {
        let [width, height] = held.levels[0].size;
        let side = (width as f32 * height as f32).sqrt();
        let covers = (self.materials.values())
            .filter(|m| {
                let mut maps = m.parts.maps().into_iter();
                maps.any(|v| self.known.get(v.texture()) == Some(&id))
            })
            .fold(f32::INFINITY, |least, m| least.min(m.seen));
        level_seen(covers * side, self.bias, held.least, (width, height))
    }

    /// A round's end: what was seen in it becomes what is asked for.
    fn round(&mut self, device: &wgpu::Device, memory: Option<crate::gpu_memory::GpuMemory>) {
        self.materials.retain(|_, m| m.of.strong_count() > 0);
        for material in self.materials.values_mut() {
            let gathered = std::mem::replace(&mut material.gathered, f32::INFINITY);
            let drawn = std::mem::replace(&mut material.drawn, false);
            material.unsaid = match gathered.is_infinite() && drawn {
                true => material.unsaid + 1,
                false => 0,
            };
            // Drawn by something that does not say how near: all of it. Not at once: what came in the middle of this
            // round has not had its turn.
            material.seen = match material.unsaid {
                0 => gathered,
                1 => material.seen,
                _ => 0.0,
            };
        }
        // A texture drawn for one material goes with it.
        let used: rustc_hash::FxHashSet<u32> = (self.materials.values())
            .flat_map(|m| m.parts.maps().map(|v| self.known.get(v.texture()).copied()))
            .flatten()
            .collect();
        let gone: Vec<u32> = (self.textures.iter())
            .filter(|(id, h)| h.packed && !used.contains(id) && h.written.load(Ordering::Acquire))
            .map(|(id, _)| *id)
            .collect();
        for id in gone {
            if let Some(held) = self.textures.remove(&id) {
                self.known.remove(&held.small);
                self.free.push((held.at, held.bytes));
            }
        }
        // Where the GPU's memory is filling, a level less of everything; and back again once there is room.
        self.since = self.since.saturating_add(1);
        if let Some(memory) = memory.filter(|_| self.since >= PATIENCE) {
            let share = memory.used as f64 / memory.budget.max(1) as f64;
            let bias = match share {
                s if s > 0.85 => (self.bias + 1).min(3),
                s if s < 0.6 => self.bias.saturating_sub(1),
                _ => self.bias,
            };
            if bias != self.bias {
                tracing::info!(
                    ?memory,
                    bias,
                    "the textures' levels: how many fewer than are seen"
                );
                (self.bias, self.since) = (bias, 0);
            }
        }

        // The least of a texture any material over it has been seen by, in one walk over the materials.
        let mut covered: FxHashMap<u32, f32> = FxHashMap::default();
        for material in self.materials.values() {
            for view in material.parts.maps() {
                if let Some(id) = self.known.get(view.texture()) {
                    let least = covered.entry(*id).or_insert(f32::INFINITY);
                    *least = least.min(material.seen);
                }
            }
        }
        let mut ask: Vec<(u32, u32, u32)> = Vec::new();
        let (mut asked, mut dropped) = (0, Vec::new());
        for (id, held) in &mut self.textures {
            if held.asked.is_some() {
                asked += 1;
                continue;
            }
            let [width, height] = held.levels[0].size;
            let side = (width as f32 * height as f32).sqrt();
            let covers = covered.get(id).copied().unwrap_or(f32::INFINITY);
            let want = level_seen(covers * side, self.bias, held.least, (width, height));
            held.idle = match want > held.from {
                true => held.idle + 1,
                false => 0,
            };
            if want == held.from || (want > held.from && held.idle < PATIENCE) {
                continue;
            }
            if want == held.least {
                (held.from, held.now, held.idle) = (held.least, held.small.clone(), 0);
                dropped.push(*id);
            } else if held.written.load(Ordering::Acquire) {
                // (The furthest from what it should be comes first; what is let go, last.)
                ask.push((held.from.saturating_sub(want), *id, want));
            }
        }
        for id in dropped {
            self.rebind(device, id);
        }
        ask.sort_unstable_by(|a, b| b.cmp(a));
        for (_, id, want) in ask.into_iter().take(AT_ONCE.saturating_sub(asked)) {
            let to = self.to.clone();
            if let Some(held) = self.textures.get_mut(&id) {
                if self.jobs.send(held.bring(id, want, to)).is_ok() {
                    held.asked = Some(want);
                }
            }
        }
    }
}

impl Held {
    fn bring(&self, id: u32, from: u32, to: Sender<Arrival>) -> Job {
        let before = self.levels[from as usize].first;
        let skipped = u64::from(before) * u64::from(BLOCK);
        Job::Bring {
            id,
            from,
            at: self.at + skipped,
            bytes: (self.bytes - skipped) as usize,
            to,
        }
    }
}

/// The level a pixel that covers `texels` of a side of the largest reads, `bias` coarser, and none coarser than
/// `least` nor one a texture of blocks cannot start at.
fn level_seen(texels: f32, bias: u32, least: u32, (width, height): (u32, u32)) -> u32 {
    let level = match texels {
        t if t.is_nan() || t <= 1.0 => 0,
        // (Blended with the one before it, so the one before it is there.)
        t => t.log2().floor().min(31.0) as u32,
    };
    let level = (level + bias).min(least);
    (0..=level)
        .rev()
        .find(|level| starts(width, height, *level))
        .unwrap_or(0)
}

/// Whether a texture of blocks can have level `k` of a `width` × `height` one as its largest.
fn starts(width: u32, height: u32, k: u32) -> bool {
    let (w, h) = (width >> k, height >> k);
    (w << k, h << k) == (width, height) && w > 0 && h > 0 && w % 4 == 0 && h % 4 == 0
}

/// An empty texture of `levels` from level `from` on.
fn texture(
    device: &wgpu::Device,
    label: &str,
    format: wgpu::TextureFormat,
    levels: &[Level],
    from: u32,
) -> wgpu::Texture {
    let [width, height] = levels[from as usize].size;
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: levels.len() as u32 - from,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

fn rows(level: &Level, offset: u64) -> wgpu::TexelCopyBufferLayout {
    wgpu::TexelCopyBufferLayout {
        offset,
        bytes_per_row: Some(level.row * BLOCK),
        rows_per_image: None,
    }
}

fn extent(level: &Level, rows: u32) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width: level.blocks[0] * 4,
        height: rows * 4,
        depth_or_array_layers: 1,
    }
}

/// Sends `count` rows of blocks of a level, from row `row`, to `texture`, whose largest level is `from` and whose
/// `blocks` start there.
fn send(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    levels: &[Level],
    from: u32,
    blocks: &[u8],
    (mip, row, count): (u32, u32, u32),
) {
    let level = &levels[mip as usize];
    let first = u64::from(level.first - levels[from as usize].first) + u64::from(level.row * row);
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            mip_level: mip - from,
            origin: wgpu::Origin3d {
                x: 0,
                y: row * 4,
                z: 0,
            },
            ..texture.as_image_copy()
        },
        blocks,
        rows(level, first * u64::from(BLOCK)),
        extent(level, count),
    );
}

/// The file's thread: it writes what is to be kept and reads what is asked for, one after another.
fn keep(mut file: std::fs::File, work: &Receiver<Job>) {
    // What the disk had no room for.
    let mut kept: FxHashMap<u64, Vec<u8>> = FxHashMap::default();
    let mut said = false;
    while let Ok(job) = work.recv() {
        match job {
            Job::Keep {
                at,
                buffer,
                written,
            } => {
                kept.remove(&at);
                {
                    let Ok(blocks) = buffer.slice(..).get_mapped_range() else {
                        // (Not written: it stays small.)
                        continue;
                    };
                    let put = file
                        .seek(SeekFrom::Start(at))
                        .and_then(|_| file.write_all(&blocks));
                    if let Err(error) = put {
                        if !std::mem::replace(&mut said, true) {
                            tracing::warn!(%error, "the textures' levels do not go to the disk: kept in memory");
                        }
                        kept.insert(at, blocks.to_vec());
                    }
                }
                buffer.unmap();
                written.store(true, Ordering::Release);
            }
            Job::Bring {
                id,
                from,
                at,
                bytes,
                to,
            } => {
                let in_memory = kept.iter().find_map(|(start, blocks)| {
                    let skip = usize::try_from(at.checked_sub(*start)?).ok()?;
                    blocks.get(skip..skip + bytes).map(<[u8]>::to_vec)
                });
                let blocks = in_memory.or_else(|| {
                    let mut blocks = vec![0; bytes];
                    let got = file
                        .seek(SeekFrom::Start(at))
                        .and_then(|_| file.read_exact(&mut blocks));
                    got.map_err(
                        |error| tracing::warn!(%error, "a texture's levels could not be read"),
                    )
                    .ok()
                    .map(|()| blocks)
                });
                let _ = to.send(Arrival { id, from, blocks });
            }
        }
    }
}

/// A file of this process's own that is gone when it is closed, on a disk: the system's temporary folder is often
/// memory.
fn scratch() -> std::io::Result<std::fs::File> {
    static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let var = |name| std::env::var_os(name).map(std::path::PathBuf::from);
    let folder = if cfg!(windows) {
        var("LOCALAPPDATA")
    } else {
        var("XDG_CACHE_HOME").or_else(|| Some(var("HOME")?.join(".cache")))
    };
    let folder = folder.unwrap_or_else(std::env::temp_dir).join("gizmo");
    std::fs::create_dir_all(&folder)?;
    let name = format!(
        "texture-levels-{}-{}",
        std::process::id(),
        COUNT.fetch_add(1, Ordering::Relaxed)
    );
    let path = folder.join(name);
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
        options.custom_flags(FILE_FLAG_DELETE_ON_CLOSE);
    }
    let file = options.open(&path)?;
    #[cfg(unix)]
    std::fs::remove_file(&path)?;
    Ok(file)
}

#[cfg(all(test, not(gizmo_forward_only)))]
mod tests {
    use super::*;
    use crate::asset::AssetManager;
    use crate::block_compress::tests::seen;

    #[test]
    fn a_level_is_read_from_where_a_pixel_covers_it() {
        let of = |texels, bias| level_seen(texels, bias, 4, (4096, 4096));
        assert_eq!([of(0.0, 0), of(1.0, 0), of(1.9, 0)], [0, 0, 0]);
        assert_eq!([of(2.0, 0), of(3.9, 0), of(4.0, 0)], [1, 1, 2]);
        assert_eq!([of(1e9, 0), of(f32::INFINITY, 0)], [4, 4]);
        assert_eq!([of(1.0, 2), of(8.0, 2)], [2, 4]);
        // 1000 halves to 500, and 250 is no whole number of blocks.
        assert_eq!(level_seen(64.0, 0, 3, (1000, 1000)), 1);
    }

    /// A texture is held small; seen near, its largest level comes, every texel of it the one it would have had; and
    /// it is let go once nothing is near. What the material holds is the same bind group all along.
    #[test]
    fn a_texture_has_its_levels_while_they_are_seen() {
        let _gpu = crate::test_gpu::gpu_lock();
        let Some((device, queue)) = pollster::block_on(crate::test_gpu::headless_native_device())
        else {
            eprintln!("skipping: no usable GPU adapter");
            return;
        };
        let side = 1024u32;
        let rgba: Vec<u8> = (0..side * side)
            .flat_map(|i| {
                let (x, y) = (i % side, i / side);
                [(x / 4) as u8, (y / 4) as u8, ((x ^ y) / 8) as u8, 255]
            })
            .collect();
        let layout = crate::pipeline::layouts::build_layouts(&device).texture;
        let (mut plain, mut assets) = (AssetManager::new(), AssetManager::new());
        let levels = TextureLevels::new().expect("a file");
        if !assets.hold_texture_levels(&device, &queue, Some(levels.clone())) {
            eprintln!("skipping: no BC");
            return;
        }
        let load = |assets: &mut AssetManager| {
            assets
                .install_decoded_material_texture(
                    &device, &queue, &layout, "picture", &rgba, side, side,
                )
                .expect("loads")
        };
        let whole = load(&mut plain);
        let whole = plain.base_colour_view_of(&whole).expect("its texture");
        let held = load(&mut assets);
        let at = Arc::as_ptr(&held) as usize;
        let small = assets.base_colour_view_of(&held).expect("its texture");
        assert_eq!(small.texture().size().width, ALWAYS);

        // Frames in which it is seen with a pixel covering `covers` of it, until `done`.
        let frames = |covers: f32, done: &dyn Fn() -> bool| {
            for _ in 0..2000 {
                levels.note([(at, covers)]);
                let _ = levels.current(&held);
                levels.advance(&device, &queue);
                queue.submit(None);
                if done() {
                    return true;
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            false
        };
        let now = || levels.state().textures[&0].now.clone();
        assert!(frames(1.0 / side as f32, &|| now().size().width == side));
        assert!(!Arc::ptr_eq(&levels.current(&held), &held));
        for mip in 0..now().mip_level_count() {
            assert!(
                seen(&device, &queue, &now(), mip) == seen(&device, &queue, whole.texture(), mip),
                "level {mip} came back another"
            );
        }
        // Half as near: the next level, and not at once.
        assert!(frames(2.5 / side as f32, &|| now().size().width == side / 2));
        assert!(levels.state().frame > ROUND * PATIENCE);
        for mip in 0..now().mip_level_count() {
            let same = seen(&device, &queue, &now(), mip);
            assert!(same == seen(&device, &queue, whole.texture(), mip + 1));
        }
        // Gone from sight: the small one again.
        for _ in 0..ROUND * (PATIENCE + 3) {
            levels.advance(&device, &queue);
        }
        assert_eq!(now().size().width, ALWAYS);
        // Drawn by something that does not say how near: all of it.
        assert!(frames(f32::INFINITY, &|| now().size().width == side));
        let usage = levels.usage();
        assert_eq!(usage.textures, 1);

        // What another is drawn from is all of it.
        let made = levels.whole(&device, &queue, &small).expect("one of these");
        assert!(
            seen(&device, &queue, made.texture(), 0) == seen(&device, &queue, whole.texture(), 0)
        );
    }

    /// A disk with no room, or one that is read-only, costs memory and not the picture.
    #[test]
    fn what_the_disk_does_not_take_is_kept_in_memory() {
        let _gpu = crate::test_gpu::gpu_lock();
        let Some((device, _)) = pollster::block_on(crate::test_gpu::headless_native_device())
        else {
            eprintln!("skipping: no usable GPU adapter");
            return;
        };
        let blocks: Vec<u8> = (0..=255).collect();
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: blocks.len() as u64,
            usage: wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: true,
        });
        buffer
            .slice(..)
            .get_mapped_range_mut()
            .expect("mapped")
            .copy_from_slice(&blocks);
        let (jobs, work) = channel();
        let (to, answers) = channel();
        let written = Arc::new(AtomicBool::new(false));
        let keeps = Job::Keep {
            at: 4096,
            buffer,
            written: written.clone(),
        };
        let bring = |at| Job::Bring {
            id: 7,
            from: 1,
            at,
            bytes: 64,
            to: to.clone(),
        };
        for job in [keeps, bring(4096 + 128), bring(0)] {
            jobs.send(job).expect("the other end is here");
        }
        drop(jobs);
        // (Open to be read: nothing can be written to it.)
        let manifest = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
        keep(std::fs::File::open(manifest).expect("opens"), &work);
        assert!(written.load(Ordering::Acquire));
        let kept = answers.recv().expect("an answer");
        assert_eq!((kept.id, kept.from), (7, 1));
        assert_eq!(kept.blocks.as_deref(), Some(&blocks[128..192]));
        let of_the_file = answers.recv().expect("an answer");
        assert_eq!(of_the_file.blocks.map(|b| b.len()), Some(64));
    }
}
