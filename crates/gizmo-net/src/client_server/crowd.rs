//! Many characters over the network, small: who stands where, facing which way and doing what, in ten
//! bytes each.
//!
//! [`ServerMessage::WorldStateUpdate`] is one map with a full position and quaternion an entity: 36 bytes
//! each, all in one message. For a handful of players that is nothing. A crowd of 240 is 8.6 KB a tick,
//! which crosses in eight datagrams, and a message in pieces is lost when any one of them is: on a link
//! that loses one datagram in twenty, one update in three never came, and the whole crowd froze at once.
//!
//! Here a tick's crowd is as many messages as it takes ([`crowd_updates`]), each smaller than a datagram
//! and each whole in itself ([`CrowdUpdate`]): a lost one costs the characters in it one update, and
//! nobody else anything. A position is kept to a centimetre, a heading to 1.4 degrees.
//!
//! The client keeps them in a [`CrowdView`], which draws everyone a little in the past, between two
//! updates, as [`SnapshotInterpolator`](super::interpolation::SnapshotInterpolator) does one player.
//!
//! ```
//! use gizmo_net::client_server::crowd::{crowd_updates, CrowdMember, CrowdView};
//! use gizmo_net::client_server::protocol::ServerMessage;
//!
//! // The server, twenty times a second: broadcast each of these on `ServerChannel::Unreliable`.
//! let guests = [CrowdMember { id: 12, position: [3.0, 0.0, -8.5], yaw: 1.2, state: 1 }];
//! let messages = crowd_updates(400, &guests);
//!
//! // The client: `now` is `ServerClock::now`, and the updates' times the server's own.
//! let mut view = CrowdView::new(100.0);
//! for message in &messages {
//!     if let ServerMessage::Crowd(update) = message {
//!         view.receive(f64::from(update.server_tick) / 60.0, update);
//!     }
//! }
//! let now = 6.8;
//! for guest in view.members(now) {
//!     assert!((guest.position[2] + 8.5).abs() < 0.01);
//! }
//! ```
//!
//! **Who is gone** the updates do not say, since one that is missing may only be lost: the server says so
//! reliably, in a message of the game's, and the client calls [`CrowdView::forget`].

use super::protocol::ServerMessage;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};

/// The steps a position is kept in, metres.
const STEP: f64 = 0.01;
/// The steps across one cell: what a `u16` counts, rounded down to a whole 512 metres.
const CELL: i64 = 51_200;
/// Characters in one update: with the headers just over a kilobyte, inside one datagram (renet cuts a
/// message at 1200 bytes).
const PER_UPDATE: usize = 100;

/// One character of a crowd, as the server has it or as a client is to draw it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CrowdMember {
    /// Which one: the game's number for it.
    pub id: u16,
    /// Where it stands, world space, metres.
    pub position: [f32; 3],
    /// Which way it faces about the vertical, radians. A [`CrowdView`] gives it in `-π..=π`.
    pub yaw: f32,
    /// What it is doing: the game's own number, a clip to play or a bit each for what can be seen of it.
    pub state: u8,
}

/// A character as it crosses: steps from its cell's corner, a 256th of a turn, and what it is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Packed {
    id: u16,
    at: [u16; 3],
    yaw: u8,
    state: u8,
}

/// Some of a crowd at one tick, in one datagram — see the [module docs](self). Made by [`crowd_updates`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrowdUpdate {
    /// The tick the server had them there at.
    pub server_tick: u32,
    /// The 512 m cell of the world these stand in.
    cell: [i16; 3],
    members: Vec<Packed>,
}

impl CrowdUpdate {
    /// The characters in it, their positions back in the world.
    pub fn members(&self) -> impl Iterator<Item = CrowdMember> + '_ {
        self.members.iter().map(|m| CrowdMember {
            id: m.id,
            position: std::array::from_fn(|i| {
                ((i64::from(self.cell[i]) * CELL + i64::from(m.at[i])) as f64 * STEP) as f32
            }),
            yaw: wrapped(f32::from(m.yaw) / 256.0 * std::f32::consts::TAU),
            state: m.state,
        })
    }
}

/// `angle` in `-π..=π`.
fn wrapped(angle: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    (angle + PI).rem_euclid(TAU) - PI
}

/// `crowd` at `server_tick` as messages to broadcast on
/// [`ServerChannel::Unreliable`](super::protocol::ServerChannel::Unreliable), each a datagram of its own
/// and of use without the others.
///
/// All of a crowd need not go every tick: one far from every player can be left out of most, and is drawn
/// between the updates it is in. A character whose position is not a number is left out. (A position past
/// 16 000 km is held there.)
#[must_use]
pub fn crowd_updates(server_tick: u32, crowd: &[CrowdMember]) -> Vec<ServerMessage> {
    let mut packed: Vec<([i16; 3], Packed)> = crowd
        .iter()
        .filter(|m| m.position.iter().chain([&m.yaw]).all(|n| n.is_finite()))
        .map(|m| {
            let steps = m.position.map(|n| (f64::from(n) / STEP).round() as i64);
            let least = i64::from(i16::MIN) * CELL;
            let most = (i64::from(i16::MAX) + 1) * CELL - 1;
            let steps = steps.map(|n| n.clamp(least, most));
            // (Both in range: clamped to what the cells reach.)
            let cell = steps.map(|n| n.div_euclid(CELL) as i16);
            let turn = m.yaw.rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU;
            let member = Packed {
                id: m.id,
                at: steps.map(|n| n.rem_euclid(CELL) as u16),
                yaw: ((turn * 256.0).round() as u32 % 256) as u8,
                state: m.state,
            };
            (cell, member)
        })
        .collect();
    packed.sort_by_key(|(cell, m)| (*cell, m.id));
    packed
        .chunk_by(|a, b| a.0 == b.0)
        .flat_map(|cell| cell.chunks(PER_UPDATE))
        .map(|some| {
            ServerMessage::Crowd(CrowdUpdate {
                server_tick,
                cell: some[0].0,
                members: some.iter().map(|(_, m)| *m).collect(),
            })
        })
        .collect()
}

/// A crowd as a client draws it: every character between two of its updates — see the
/// [module docs](self).
#[derive(Debug, Clone)]
pub struct CrowdView {
    /// Each one's updates, oldest first, with the server time they are of.
    tracks: HashMap<u16, VecDeque<(f64, CrowdMember)>>,
    /// How far in the past the crowd is drawn, seconds. More than the time between two updates, and more
    /// than two of them if a lost one is not to be seen.
    pub delay: f64,
    /// A character that moved further than this between two updates was put there, not walked: it is drawn
    /// at one place and then the other, metres. 3 by default.
    pub leap: f32,
}

impl CrowdView {
    /// Updates kept of one character: over a second at 60 a second.
    const KEPT: usize = 64;

    /// A view with nobody in it, drawn `delay_ms` milliseconds in the past.
    #[must_use]
    pub fn new(delay_ms: f64) -> Self {
        Self {
            tracks: HashMap::new(),
            delay: delay_ms / 1000.0,
            leap: 3.0,
        }
    }

    /// An update arrived, of the server's time `server_time` (its tick, in seconds). In any order: one
    /// that was overtaken goes in where it belongs, one that came twice counts once.
    pub fn receive(&mut self, server_time: f64, update: &CrowdUpdate) {
        for member in update.members() {
            let track = self.tracks.entry(member.id).or_default();
            let at = track
                .iter()
                .rposition(|(t, _)| *t <= server_time)
                .map_or(0, |i| i + 1);
            if at > 0 && track[at - 1].0 == server_time {
                continue;
            }
            track.insert(at, (server_time, member));
            if track.len() > Self::KEPT {
                track.pop_front();
            }
        }
    }

    /// `id` as it is to be drawn when the server's time is `now`
    /// ([`ServerClock::now`](super::clock::ServerClock::now)); `None` for one never heard of. Past its
    /// newest update it stands where that had it, and what it does changes when the update that says so is
    /// reached.
    #[must_use]
    pub fn member(&self, id: u16, now: f64) -> Option<CrowdMember> {
        let track = self.tracks.get(&id)?;
        let time = now - self.delay;
        let next = track.partition_point(|(t, _)| *t <= time);
        let Some(before) = next.checked_sub(1) else {
            return track.front().map(|(_, m)| *m);
        };
        let (from, a) = track[before];
        let Some(&(to, b)) = track.get(next) else {
            return Some(a);
        };
        let way: [f32; 3] = std::array::from_fn(|i| b.position[i] - a.position[i]);
        if way.iter().map(|n| n * n).sum::<f32>() > self.leap * self.leap {
            return Some(a);
        }
        let t = ((time - from) / (to - from)) as f32;
        Some(CrowdMember {
            position: std::array::from_fn(|i| a.position[i] + way[i] * t),
            yaw: wrapped(a.yaw + wrapped(b.yaw - a.yaw) * t),
            ..a
        })
    }

    /// Everyone, as [`member`](Self::member) has them, in no order.
    pub fn members(&self, now: f64) -> impl Iterator<Item = CrowdMember> + '_ {
        (self.tracks.keys()).filter_map(move |&id| self.member(id, now))
    }

    /// The server's time of the newest update `id` was in: how long nothing has been heard of it.
    #[must_use]
    pub fn last_heard(&self, id: u16) -> Option<f64> {
        self.tracks.get(&id)?.back().map(|(t, _)| *t)
    }

    /// `id` is gone; whether it was here. (An update still on its way brings it back: forget it when the
    /// clock is past the time it left at.)
    pub fn forget(&mut self, id: u16) -> bool {
        self.tracks.remove(&id).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guest(id: u16, x: f32, z: f32) -> CrowdMember {
        CrowdMember {
            id,
            position: [x, 0.0, z],
            yaw: 0.0,
            state: 0,
        }
    }

    fn updates(tick: u32, crowd: &[CrowdMember]) -> Vec<CrowdUpdate> {
        crowd_updates(tick, crowd)
            .into_iter()
            .map(|m| match m {
                ServerMessage::Crowd(u) => u,
                other => panic!("not a crowd: {other:?}"),
            })
            .collect()
    }

    /// Everyone crosses, once, to a centimetre and a degree and a half — on either side of a cell's edge,
    /// far from the origin, whichever way they face — and no message is more than a datagram.
    #[test]
    fn a_crowd_crosses_the_wire_whole_and_small() {
        let crowd: Vec<CrowdMember> = (0..1000u16)
            .map(|i| CrowdMember {
                id: i,
                position: [
                    (f32::from(i) - 500.0) * 1.37,
                    f32::from(i % 7) * 3.0 - 6.0,
                    f32::from(i % 41) * 0.77 - 512.0,
                ],
                yaw: f32::from(i) * 0.1 - 40.0,
                state: (i % 256) as u8,
            })
            .collect();
        let messages = crowd_updates(9, &crowd);
        let mut seen = vec![0; crowd.len()];
        for message in &messages {
            let bytes = message.encode().unwrap();
            assert!(bytes.len() <= 1100, "{} bytes", bytes.len());
            let Some(ServerMessage::Crowd(update)) = ServerMessage::decode(&bytes) else {
                panic!("came back as another message")
            };
            assert_eq!(update.server_tick, 9);
            for m in update.members() {
                let was = &crowd[usize::from(m.id)];
                seen[usize::from(m.id)] += 1;
                for i in 0..3 {
                    let off = (m.position[i] - was.position[i]).abs();
                    assert!(off <= 0.0051, "{m:?} was {was:?}");
                }
                assert!(wrapped(m.yaw - was.yaw).abs() < 0.0125, "{m:?} was {was:?}");
                assert_eq!(m.state, was.state);
            }
        }
        assert!(seen.iter().all(|&n| n == 1));
        // A ship's worth: ten bytes each and three headers.
        let ship: Vec<CrowdMember> = (0..240).map(|i| guest(i, f32::from(i), 4.0)).collect();
        let bytes: usize = crowd_updates(1, &ship)
            .iter()
            .map(|m| m.encode().unwrap().len())
            .sum();
        assert_eq!(bytes, 240 * 10 + 3 * 22);
    }

    #[test]
    fn a_place_that_is_no_number_is_left_out_and_one_past_the_world_is_held() {
        let crowd = [
            guest(1, f32::NAN, 0.0),
            guest(2, f32::INFINITY, 0.0),
            guest(3, 1.0e30, 0.0),
            guest(4, -1.0e30, 0.0),
        ];
        let ids: Vec<u16> = updates(1, &crowd)
            .iter()
            .flat_map(|u| u.members().map(|m| m.id).collect::<Vec<_>>())
            .collect();
        assert_eq!(ids, [4, 3]);
    }

    /// Between two updates a character is between their places, turns the short way round, and does what
    /// the earlier one says until the later is reached. Order and repeats do not matter.
    #[test]
    fn a_character_is_drawn_between_its_updates() {
        let (mut a, mut b) = (guest(5, 0.0, 0.0), guest(5, 1.0, 0.0));
        (a.yaw, b.yaw) = (3.0, -3.0);
        (a.state, b.state) = (1, 2);
        let mut view = CrowdView::new(100.0);
        for (time, m) in [(1.2, b), (1.0, a), (1.2, b)] {
            view.receive(time, &updates(0, &[m])[0]);
        }
        let mid = view.member(5, 1.2).unwrap();
        assert!((mid.position[0] - 0.5).abs() < 0.01, "{mid:?}");
        assert!(mid.yaw.abs() > 3.1, "the short way is through π: {mid:?}");
        assert_eq!(mid.state, 1);
        assert_eq!(view.member(5, 1.31).unwrap().state, 2);
        // Before the first and past the last: held.
        assert!(view.member(5, 0.0).unwrap().position[0] < 0.01);
        assert!(view.member(5, 9.0).unwrap().position[0] > 0.99);
        assert_eq!(view.last_heard(5), Some(1.2));
        assert!(view.member(6, 1.0).is_none());
        assert!(view.forget(5) && !view.forget(5));
    }

    /// One put somewhere else is not drawn flying there.
    #[test]
    fn a_leap_is_not_walked() {
        let mut view = CrowdView::new(0.0);
        view.receive(1.0, &updates(0, &[guest(1, 0.0, 0.0)])[0]);
        view.receive(1.1, &updates(0, &[guest(1, 40.0, 0.0)])[0]);
        assert_eq!(view.member(1, 1.09).unwrap().position[0], 0.0);
        assert!((view.member(1, 1.1).unwrap().position[0] - 40.0).abs() < 0.01);
    }
}
