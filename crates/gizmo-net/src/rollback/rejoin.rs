//! A match whose other player's game was closed, and who comes back to it.
//!
//! What the one who stayed sends is not the state but every input so far, a dozen bytes a tick: the
//! simulation is deterministic, so the one who comes back plays them from the start and arrives at the
//! same state — the game's own with it, which the session could not put on a wire. The check that runs
//! during a match ([`RollbackSession::desync`](super::RollbackSession::desync)) covers it too.

use super::input_buffer::PlayerInput;
use std::collections::BTreeMap;

/// One player's input of a tick that is known by its place: the buttons and the stick.
pub(super) type Brief = (u32, i8, i8);

/// Ticks in one packet: a datagram of about a kilobyte.
pub(super) const CHUNK: u64 = 80;
/// Packets asked for at once, and how far ahead of the replay.
const ASK: usize = 2;
const WINDOW: u64 = 32;
/// Ticks played again in one call: a second of the match a tick.
pub(super) const AT_ONCE: u64 = 60;

pub(super) fn brief(i: PlayerInput) -> Brief {
    (i.buttons, i.joystick_x, i.joystick_y)
}

pub(super) fn whole(tick: u64, (buttons, joystick_x, joystick_y): Brief) -> PlayerInput {
    PlayerInput {
        tick,
        buttons,
        joystick_x,
        joystick_y,
    }
}

/// The run a returning peer goes on under, once it knows that it is returning: what it sent before
/// that, as if to a new match, is told from what it sends after.
pub(super) fn goes_on_as(run: u64) -> u64 {
    run.wrapping_add(1)
}

/// The side that stayed.
#[derive(Debug, Default)]
pub(super) struct Kept {
    /// Every settled tick's inputs, this side's and the peer's.
    pub(super) past: Vec<[Brief; 2]>,
    /// The runs of games that are over: what is still on its way from them is not heard.
    pub(super) gone: Vec<u64>,
    /// The run a peer that has come back started with, until it has caught up.
    pub(super) returning: Option<u64>,
}

impl Kept {
    /// The ticks from `first` on, for the peer.
    pub(super) fn chunk(&self, first: u64) -> Vec<[Brief; 2]> {
        let first = usize::try_from(first).unwrap_or(usize::MAX);
        let end = first.saturating_add(CHUNK as usize).min(self.past.len());
        self.past.get(first..end).unwrap_or_default().to_vec()
    }
}

/// The side that has come back.
#[derive(Debug)]
pub(super) struct Return {
    /// The tick the match goes on from.
    pub(super) to: u64,
    /// What has come and has not been played: chunks by their first tick, the peer's input first.
    pub(super) arrived: BTreeMap<u64, Vec<[Brief; 2]>>,
    turn: usize,
}

impl Return {
    pub(super) fn new(to: u64) -> Self {
        Self {
            to,
            arrived: BTreeMap::new(),
            turn: 0,
        }
    }

    /// The chunks to ask for now, `at` being the tick the replay stands at. In turn, so that one that
    /// is lost is asked for again only when an answer has had time to come.
    pub(super) fn wanted(&mut self, at: u64) -> Vec<u64> {
        let from = at / CHUNK;
        let missing: Vec<u64> = (from..from + WINDOW)
            .map(|c| c * CHUNK)
            .filter(|first| *first < self.to && !self.arrived.contains_key(first))
            .collect();
        let n = missing.len();
        let wanted = (0..ASK.min(n)).map(|i| missing[(self.turn + i) % n]);
        let wanted = wanted.collect();
        self.turn = self.turn.wrapping_add(ASK);
        wanted
    }

    /// A chunk that has come, if it is whole and one of those asked for.
    pub(super) fn take(&mut self, first: u64, inputs: Vec<[Brief; 2]>, at: u64) {
        let whole = CHUNK.min(self.to.saturating_sub(first));
        let near = (at / CHUNK..at / CHUNK + WINDOW).contains(&(first / CHUNK));
        if first.is_multiple_of(CHUNK) && near && whole > 0 && inputs.len() as u64 == whole {
            self.arrived.insert(first, inputs);
        }
    }

    /// The inputs of tick `at`, the peer's first; `None` while they have not come.
    pub(super) fn inputs(&mut self, at: u64) -> Option<[Brief; 2]> {
        let first = at / CHUNK * CHUNK;
        let got = *self.arrived.get(&first)?.get((at - first) as usize)?;
        if at + 1 == first + CHUNK {
            self.arrived.remove(&first);
        }
        Some(got)
    }
}
