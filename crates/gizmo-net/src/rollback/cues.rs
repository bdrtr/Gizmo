//! What a rolled-back game says happened, for ears and eyes that cannot be rolled back.

/// The moments a simulation wants heard or seen — a blow, a bottle breaking — kept in the game's own
/// state ([`RollbackSession::state`](super::RollbackSession::state)), so they are rolled back and
/// decided again with it. A [`CueListener`] outside the state turns them into sounds played once.
///
/// **Why it exists.** A tick is simulated again whenever a late input corrects it. A sound started
/// from the rule callback plays every time; one started by comparing the state with last frame's is
/// missed when it happened inside the ticks a correction ran through, and one that a correction
/// undid is never taken back.
#[derive(Clone, Debug, PartialEq)]
pub struct Cues<E> {
    list: Vec<(u64, E)>,
    tick: u64,
    keep: u64,
}

impl<E> Cues<E> {
    /// None yet. `keep` is how many ticks a cue is remembered: at least the session's `max_rollback`,
    /// as a cue can be decided again for that long.
    #[must_use]
    pub fn new(keep: u64) -> Self {
        Self {
            list: Vec::new(),
            tick: 0,
            keep,
        }
    }

    /// The tick the cues pushed from now on belong to, called once as each tick begins. Forgets the
    /// ones too old to be decided again.
    pub fn begin(&mut self, tick: u64) {
        self.tick = tick;
        let keep = self.keep;
        self.list.retain(|(t, _)| t + keep > tick);
    }

    /// Something happened this tick.
    pub fn push(&mut self, cue: E) {
        self.list.push((self.tick, cue));
    }

    /// The cues remembered, each with its tick, in the order they were pushed.
    pub fn iter(&self) -> impl Iterator<Item = &(u64, E)> {
        self.list.iter()
    }
}

/// What changed since a [`CueListener`] last listened.
#[derive(Clone, Debug, PartialEq)]
pub struct Heard<E> {
    /// Cues not told before, each with the tick it happened on — a few ticks ago, when a correction
    /// brought it.
    pub started: Vec<(u64, E)>,
    /// Cues told before that a correction undid: a sound to cut, sparks to put out.
    pub withdrawn: Vec<(u64, E)>,
}

/// Tells each of a rolled-back game's [`Cues`] once. Lives with the sound and the picture, outside
/// the state that is rolled back.
#[derive(Clone, Debug)]
pub struct CueListener<E> {
    told: Vec<(u64, E)>,
}

impl<E> Default for CueListener<E> {
    fn default() -> Self {
        Self { told: Vec::new() }
    }
}

impl<E: Clone> CueListener<E> {
    /// Has told nothing.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The cues that are new and those undone since the last call; call it after the session has
    /// advanced.
    ///
    /// A correction often moves a cue rather than undoing it: the blow lands two ticks later. A cue
    /// within `slack` ticks of one already told, and the `same` thing by the game's word (who and
    /// what, not where), is that one, and is not told again. Each told cue stands for one cue, the
    /// nearest, so two quick blows are two sounds.
    pub fn listen(
        &mut self,
        cues: &Cues<E>,
        slack: u64,
        same: impl Fn(&E, &E) -> bool,
    ) -> Heard<E> {
        let mut told = std::mem::take(&mut self.told);
        let mut started = Vec::new();
        // An exact match first: a cue that did not move must not lose its place to one that did.
        let mut open: Vec<&(u64, E)> = Vec::new();
        for cue in &cues.list {
            match told.iter().position(|t| t.0 == cue.0 && same(&t.1, &cue.1)) {
                Some(i) => {
                    told.swap_remove(i);
                    self.told.push(cue.clone());
                }
                None => open.push(cue),
            }
        }
        for cue in open {
            let nearest = (told.iter().enumerate())
                .filter(|(_, t)| t.0.abs_diff(cue.0) <= slack && same(&t.1, &cue.1))
                .min_by_key(|(_, t)| t.0.abs_diff(cue.0))
                .map(|(i, _)| i);
            match nearest {
                Some(i) => {
                    told.swap_remove(i);
                }
                None => started.push(cue.clone()),
            }
            self.told.push(cue.clone());
        }
        // Past remembering is not undone.
        told.retain(|(t, _)| t + cues.keep > cues.tick);
        told.sort_by_key(|(t, _)| *t);
        Heard {
            started,
            withdrawn: told,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cues(now: u64, list: &[(u64, &'static str)]) -> Cues<&'static str> {
        let mut c = Cues::new(20);
        for &(t, e) in list {
            c.begin(t);
            c.push(e);
        }
        c.begin(now);
        c
    }

    fn hear(
        l: &mut CueListener<&'static str>,
        now: u64,
        list: &[(u64, &'static str)],
    ) -> Heard<&'static str> {
        l.listen(&cues(now, list), 3, |a, b| a == b)
    }

    fn heard(
        started: &[(u64, &'static str)],
        withdrawn: &[(u64, &'static str)],
    ) -> Heard<&'static str> {
        Heard {
            started: started.to_vec(),
            withdrawn: withdrawn.to_vec(),
        }
    }

    /// Told once however often it is simulated, and again as old as it is.
    #[test]
    fn a_cue_is_told_once() {
        let mut l = CueListener::new();
        assert_eq!(hear(&mut l, 5, &[(5, "hit")]), heard(&[(5, "hit")], &[]));
        for now in 6..60 {
            assert_eq!(hear(&mut l, now, &[(5, "hit")]), heard(&[], &[]), "{now}");
        }
    }

    /// A correction moves a blow two ticks: the same blow. Undone: withdrawn, once. Found later in a
    /// correction: told, with the tick it was.
    #[test]
    fn a_cue_moved_is_the_same_and_one_undone_is_withdrawn() {
        let mut l = CueListener::new();
        hear(&mut l, 5, &[(5, "hit")]);
        assert_eq!(hear(&mut l, 8, &[(7, "hit")]), heard(&[], &[]));
        assert_eq!(hear(&mut l, 9, &[]), heard(&[], &[(7, "hit")]));
        assert_eq!(hear(&mut l, 10, &[]), heard(&[], &[]));
        assert_eq!(hear(&mut l, 14, &[(9, "hit")]), heard(&[(9, "hit")], &[]));
    }

    /// Two quick blows are two, and moving the one does not swallow the other.
    #[test]
    fn two_quick_cues_are_two() {
        let mut l = CueListener::new();
        hear(&mut l, 5, &[(5, "hit")]);
        assert_eq!(
            hear(&mut l, 7, &[(5, "hit"), (7, "hit")]),
            heard(&[(7, "hit")], &[])
        );
        assert_eq!(hear(&mut l, 8, &[(5, "hit"), (8, "hit")]), heard(&[], &[]));
        assert_eq!(
            hear(&mut l, 9, &[(4, "break"), (5, "hit"), (8, "hit")]),
            heard(&[(4, "break")], &[])
        );
    }
}
