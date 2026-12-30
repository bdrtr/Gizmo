//! Rooms the sky does not light.
//!
//! The lighting pass gives every surface the sky's light, whatever stands between them: a cabin with
//! a shut door was as bright as the deck outside it. An [`Interior`] is a box in which the room's own
//! ambient stands in for the sky — for the diffuse light and for what glossy surfaces reflect. Lamps,
//! and the sun through a window (its shadow maps already know the walls), light it as they do
//! anywhere; what is seen out of the window is untouched, as only surfaces inside the box change.
//!
//! The box turns with whatever carries it — a ship's cabin — so it is a pose, not a world-aligned
//! box, and is handed over each frame: [`Renderer::set_interiors`](crate::Renderer::set_interiors).
//! A [`ReflectionProbe`](crate::components::ReflectionProbe) in the room still wins for reflections.
//!
//! Every lit surface, on either path. On the forward-only one (a browser's, a phone's) the lit pipelines
//! are built for rooms when the first one comes, so it is some frames before that one darkens; in a
//! browser, at once.

use gizmo_math::{Quat, Vec3};

/// The most rooms a frame has; the rest are ignored.
pub const MAX_INTERIORS: usize = 4;

/// Floats in the uniform's rooms: a header `[count, 0, 0, 0]`, then five vec4s per room.
pub(crate) const INTERIOR_FLOATS: usize = 4 + 20 * MAX_INTERIORS;

/// A box the sky's light does not reach. See the [module](self).
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Interior {
    /// The box's centre, in world space.
    pub position: Vec3,
    /// How the box is turned.
    pub rotation: Quat,
    /// Half its size along each of its own axes, in metres.
    pub half_extents: Vec3,
    /// The light that stands in for the sky's: a radiance from every direction, so a white matte
    /// surface takes it as it is. Zero is a room lit by its lamps alone.
    pub ambient: Vec3,
    /// How far inside its walls the room takes over from the sky, in metres. 0.1 by default.
    pub blend: f32,
}

impl Interior {
    /// A room of `half_extents` around `position`, turned by `rotation`, lit by `ambient`.
    #[must_use]
    pub fn new(position: Vec3, rotation: Quat, half_extents: Vec3, ambient: Vec3) -> Self {
        Self {
            position,
            rotation,
            half_extents: half_extents.abs(),
            ambient: ambient.max(Vec3::ZERO),
            blend: 0.1,
        }
    }

    /// The same room, taking over from the sky over `metres` inside its walls.
    #[must_use]
    pub fn with_blend(mut self, metres: f32) -> Self {
        self.blend = metres;
        self
    }
}

/// The rooms as `reflection_probes.wgsl` reads them: per room its three axes, each with the centre's
/// distance along it, then `[half extents, blend]` and `[ambient, 0]`.
pub(crate) fn pack(rooms: &[Interior]) -> [f32; INTERIOR_FLOATS] {
    let rooms = &rooms[..rooms.len().min(MAX_INTERIORS)];
    let mut data = [0.0; INTERIOR_FLOATS];
    data[0] = rooms.len() as f32;
    for (room, out) in rooms.iter().zip(data[4..].as_chunks_mut::<20>().0) {
        for (axis, row) in [Vec3::X, Vec3::Y, Vec3::Z]
            .into_iter()
            .zip(out.as_chunks_mut::<4>().0)
        {
            let axis = room.rotation * axis;
            row.copy_from_slice(&[axis.x, axis.y, axis.z, axis.dot(room.position)]);
        }
        let (half, ambient) = (room.half_extents, room.ambient);
        out[12..16].copy_from_slice(&[half.x, half.y, half.z, room.blend.max(1e-3)]);
        out[16..19].copy_from_slice(&[ambient.x, ambient.y, ambient.z]);
    }
    data
}

/// Puts the rooms in the reflection uniform, behind the probes.
pub(crate) fn write(queue: &wgpu::Queue, uniform: &wgpu::Buffer, rooms: &[Interior]) {
    let at = std::mem::size_of::<[f32; crate::irradiance::PROBE_SLOT_FLOATS]>() as u64;
    queue.write_buffer(uniform, at, bytemuck::cast_slice(&pack(rooms)));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A point's place in the room is its dot with each axis less the centre's: checked against the
    /// pose's own inverse, for a room that is moved and turned.
    #[test]
    fn a_room_s_rows_take_a_point_into_it() {
        let turn = Quat::from_rotation_y(0.7) * Quat::from_rotation_x(0.2);
        let at = Vec3::new(3.0, -2.0, 11.0);
        let room = Interior::new(at, turn, Vec3::new(4.0, 1.5, 2.0), Vec3::splat(0.1));
        let data = pack(&[room]);
        assert_eq!(data[0], 1.0);
        let inside = Vec3::new(1.0, -0.5, 1.5);
        let world = at + turn * inside;
        for axis in 0..3 {
            let r = &data[4 + 4 * axis..8 + 4 * axis];
            let local = Vec3::new(r[0], r[1], r[2]).dot(world) - r[3];
            assert!((local - inside[axis]).abs() < 1e-4, "axis {axis}: {local}");
        }
        assert_eq!(&data[16..20], &[4.0, 1.5, 2.0, 0.1]);
    }

    /// More rooms than the uniform holds are left out, and none is a count of 0.
    #[test]
    fn the_rooms_past_the_last_are_ignored() {
        let room = Interior::new(Vec3::ZERO, Quat::IDENTITY, Vec3::ONE, Vec3::ZERO);
        assert_eq!(pack(&[room; MAX_INTERIORS + 2])[0], MAX_INTERIORS as f32);
        assert_eq!(pack(&[]), [0.0; INTERIOR_FLOATS]);
    }
}
